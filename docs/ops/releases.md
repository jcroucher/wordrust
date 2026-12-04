# Releases

How a change becomes live, how it is rolled back, and how core is upgraded. Source: PLAN §14 "Releases" and "Core upgrades", §6.3, §10.1, §11, ADR-009 ([ADR-009](../adr/0009-releases.md), [index](../adr/README.md)), ADR-012.

Related: [diagram d](../architecture/diagrams.md#d-ai-change-lifecycle) (lifecycle), [diagram e](../architecture/diagrams.md#e-deployer-and-release-state-machine) (state machine), [`persistence.md`](persistence.md).

Evidence tags: **[V]** verified, **[S]** secondary source, **[I]** inference or added detail.

## 1. Model

- **A release is an immutable artifact plus a DB pointer** (ADR-009).
- **Activation is an in-process registry swap.** There is no restart. In-flight requests finish on the old release.
- **Migrations are expand-only**, so code rollback never requires DB rollback, and the UI says so.
- **What needs a release:** schema changes, templates, sections, tokens and module behaviour (PLAN §5, ADR-001 table).
- **What doesn't:** content, menus, media and users are DB writes. Core upgrades are a different path (§8).

## 2. Artifact layout

```
data/releases/<sha>/
├── modules/*.wasm       # components built in the sandbox (never .cwasm)
├── theme/               # minijinja templates, JSON templates, tokens, built assets
├── registry.json        # contracts, providers, subscribers (from .cms/registry.json)
├── migrations.lock      # ordered migrations this release expects to be applied
└── manifest.sig         # signature over the manifest of file hashes
```

- **`<sha>`** is the merge commit of the approved change request [I: or the artifact content hash; the plan says "artifact hash bound to the approved commit"].
- **Immutability:** artifacts are never modified after they are written. A fix is a new release.
- **`manifest.sig`** covers hashes of every file [I]. Who signs it (builder key vs a deployer-held key) isn't specified in the plan. The proposal [I] is that the deployer trusts the **approval token** (minted by `cms`) for the commit and artifact hash binding, and treats `manifest.sig` as an integrity check.
- **`.cwasm`** is never part of the artifact. The deployer compiles `.wasm` itself and caches the result HMAC'd in `data/cache/cwasm/`, a directory only the host can write (C14, §11).
- **Rebuildability:** if a release directory is lost, it can be rebuilt from the repo at that commit (state table). This assumes reproducible builds, which is [I] and not yet verified.

## 3. Approval tokens

- Minted **only** by a human admin session after **step-up** re-auth (C11, §11).
- MCP can create change requests but can never approve them. A compromised builder can't self-approve.
- **Bound to the approved commit and the artifact hash** (§11).
- **Contents [I]:**
  - change-request id
  - commit sha
  - artifact hash
  - approver user id
  - issued-at and expiry (short, e.g. 15 min)
  - one-time nonce
  - MAC or signature with a key held only by `cms`
- **Checks:** the deployer verifies the token and the artifact hash in step 1 and refuses on any mismatch.
- **Audit:** tokens are single-use and recorded in the audit log (auth, approvals, releases, migrations).
- **External commits** (human developer path, ADR-011) need the same checks gate and the same approval token before release.

## 4. Deployer steps

The deployer runs inside `cms`:

| # | Step | On failure |
|---|---|---|
| 1 | Verify the approval token and the artifact hash | reject; nothing changes |
| 2 | Run **expand** migrations (journalled in `migration_runs`; `CREATE INDEX CONCURRENTLY` outside the tx; backfills as resumable jobs) | stop; the release is never activated; applied expand steps are harmless to the current release |
| 3 | Compile components with Cranelift and build `InstancePre` (capability linker: only declared imports) | stop; nothing activated |
| 4 | Run smoke and health checks in **shadow mode** | stop; nothing activated |
| 5 | Swap the pointer in a DB transaction (`releases` table) | tx rolls back; old pointer stays |
| 6 | `ArcSwap` the release registry on every node (NOTIFY) | a node that misses NOTIFY re-reads the pointer on reconnect [I] |
| 7 | Jobs and events record their release id and run against it (**N and N-1 kept loaded**) | — |
| 8 | **Auto-rollback** on a health or error-rate regression | pointer back to the previous release |

**Monitoring:** after activation, the release is watched for **10 minutes** (§10.1). Auto-rollback moves the **code pointer** only.

**Thresholds [I]:** we propose rolling back on any of:

- the 5xx rate exceeding 2× the previous release's 10-minute baseline and 1% absolute
- module traps per minute above the baseline
- health-check failure

These get tuned in M0.5.

## 5. Multi-release jobs (N and N-1)

- Every job and event records the release id it was created under, and runs against that release.
- The deployer keeps the **current (N) and previous (N-1)** release registries loaded, so jobs queued just before a swap still run against the code that enqueued them.
- **Older jobs [I]:** a job whose release is older than N-1 is retried against N if its contract major is unchanged. Otherwise it is dead-lettered and shown in `jobs.inspect`.
- N-1 can be unloaded once no queued job references it [I].
- **Notation:** "N" in "N and N-1 kept loaded" means the current release. "Last N releases" in the rollback window is a different N (a count). See §6.
- **As built (E10-09, M2, 2026-10-17):**
  - `jobs.release_id` and `event_outbox.release_id` record the release. A guest's job gets the release its module was loaded from; everything else gets the release active in the database when the row is written (`cms_active_release()`, migration 0031).
  - The worker runs a module job or event delivery on the loaded set of its release (`AppState::loaded_set`: N, or N-1 kept in `previous`). The dispatcher takes an event's subscribers from its release's registry and pins each delivery to that release.
  - A job from a release that's no longer loaded runs on N when N still declares the same job in the same module, or still subscribes the module to the same `name@major` event. Job names carry no major, so "unchanged" means "still declared" [I]. Otherwise it's dead-lettered at once with the reason, without retries.
  - Core jobs always run on N. N-1 is replaced at the next activation; it isn't unloaded early.
  - **A rolled-back release never runs again.** After a rollback its set is still in memory as `previous`, but the worker and the dispatcher only use N-1 while its release is `superseded` in the database (`AppState::runnable_set`). Work pinned to a rolled-back release is handled as if it came from an unloaded release. Queued jobs aren't re-pinned at rollback time: the per-job check covers every rollback path (manual, window, automatic, startup) in every process.
  - Test: `crates/cms-core/tests/release_jobs.rs`.

## 6. Rollback window

- **The rollback window is the last N releases** (PLAN §14). The plan doesn't set N. Proposed default [I]: **10 releases**, configurable.
- **Manual rollback:** "[Roll back release]" in the releases timeline repoints to an earlier release in the window. It goes through steps 3–6, with no migrations and no approval token. It does need step-up [I].
- **Revert** is different. It creates a new change request that undoes the commit, which then goes through the normal lifecycle.
- **Data is not rolled back.** A banner explains this and links to backups (PLAN §13).
- **Physical cleanup interaction.** Dropping a deprecated column is allowed only when **no release in the rollback window** references the field, and it takes a snapshot first (§6.3). The window size therefore limits schema cleanup.
- **As built (E10-06, M1, 2026-10-16):**
  - **The window** is the last `CMS_ROLLBACK_WINDOW` (default **10**) releases that were live, newest activation first (`cms_core::releases::window`). A release rolled back to is live again, so it moves to the front.
  - **API:** `POST /api/v1/releases/{id}/reactivate {reason?}` (admins, step-up) makes any release in the window live; the live one becomes `rolled_back` with the reason, releases in between stay `superseded`. `GET /releases` adds `in_window` per release and `rollback_window`. The existing `POST /releases/{id}/rollback` still goes back one step.
  - **Prerequisite check:** each object type in the target's `migrations.lock` must be applied at that version or newer. Expand-only makes newer schemas safe for older code; a missing or older type (only possible after restoring an older database) refuses with `schema_missing`.
  - **Refusals:** `already_active`, `outside_window`, `schema_missing`, `rollback_unavailable` (the artifact doesn't verify).
  - **Timeline (E07-07):** "Roll back to this release" on every earlier release in the window, with the same password step-up form; releases outside it show the button disabled and greyed, with "Outside the rollback window".
  - **Tests:** `crates/cms-core/tests/releases.rs` `rollback_to_any_release_in_the_window` (three back, forward again, outside the window, schema check, editors refused); `admin/tests/releases.test.ts`.
  - **[Revert]** (a new change request undoing the commit) is still not built: it needs the builder to create a revert commit (E12).

## 7. Crash recovery

At startup, before serving traffic [I], the deployer:

1. Reads `migration_runs` for any release with unfinished steps.
2. **Resumes or rolls back** half-applied releases. Resumable steps (idempotent backfills, journalled DDL) continue. Steps that can't be resumed are abandoned and the release is marked failed.
3. **Never activates an incomplete release.** The pointer is only ever moved in step 5, in a transaction, after steps 1–4 have completed.
4. Loads the release that the pointer names. If the `.cwasm` cache entry is missing or fails its HMAC check, it recompiles from `.wasm`.
5. Reloads N-1 for pending jobs.

**As built (E10-08, M2, 2026-10-17).** A release interrupted while `migrating` whose journal has an unfinished backfill is the one resumable case: `recover` (`releases::recover_with`) resumes the deploy in the background with `releases::resume`, which finishes the journalled backfills from their checkpoints, applies any remaining migrations and runs steps 3–6; the previous release serves until then. Every other interrupted release is failed as before. Mechanics: [data-model §12.3](../data-model.md#123-mechanics) and [E10-08](../backlog/E10-releases-migrations.md#e10-08-backfill-jobs-resumable-idempotent).

**Tested by:** the M2 definition of done (a killed backfill resumes), and the rebuild-survival e2e, which recreates containers with a change request in flight.

## 8. Core upgrades

Core is immutable in installs (C4). It ships as a signed image or binary, and needs a restart.

`cms upgrade`:

1. Run the **site's tests against the new core** in the sandbox.
2. `pg_dump` (+ repo bundle, as in the pre-flight in [`persistence.md`](persistence.md#42-pre-flight-backups)).
3. Pull the **signed** image (cosign + SBOM post-MVP).
4. Run core migrations (expand-only per minor).
5. Rolling restart with health checks.
6. Revert automatically on failure.

**Compatibility:**

- Wasmtime and wit-bindgen are pinned per core release. The host supports the **current and previous** WIT major (`cms:host@N.x`, Zed-style `since_vN`).
- Modules declare `contract = "cms@1"`. A core that drops a major the site still uses must block the upgrade [I].
- First-party native modules are versioned with core. `cms eject <module>` turns one into a site-owned WASM module.

**Time [I]:** 1–3 minutes (ADR-001 table).

**Notification:** updates are surfaced in the admin's "updates UI (notify)" from M1. **As built (E07-11):** the dashboard asks `GET /api/v1/updates` (admins only); the server reads a GitHub-style releases feed (`CMS_UPDATE_FEED`, default the project's GitHub releases [I]) at most every 12 hours, lists newer stable releases with their notes, and shows the `cms upgrade` instructions. There's no background polling and no in-admin upgrade. `CMS_UPDATE_CHECK=off` means no outbound request at all.

## 9. Timing reference

From the ADR-001 table, all [I]:

| Change | Restart? | Time |
|---|---|---|
| Schema-only feature | no | seconds |
| Template, section or token change | no | < 5 s |
| Module behaviour | no | 10–60 s + test time |
| Core upgrade | yes (rolling) | 1–3 min |

**M0.5 definition of done:** release swap in ≤ 60 s plus test time, with **no core restart**, and a failing release auto-rolls back.

## 10. As built (M0.5, 2026-10-14)

Code: `crates/cms-release` (artifacts), `cms_core::releases` (approvals, deployer, monitor, recovery), `crates/cms-deploy` (the loader that compiles modules and loads the theme), `cms approve` / `cms release`. This resolves the open questions above as follows.

- **Layout.** `modules/<id>/{module.toml,<id>.wasm,schemas/}`, optional `schemas/` (site types) and `theme/`, `registry.json` (optional, from the builder), `migrations.lock` (JSON: type id, version, schema file and its SHA-256), `manifest.json` (every file's SHA-256 and size, canonical JSON) and `manifest.sig`.
- **Who signs.** The builder assembles an unsigned artifact. `cms` copies it into `data/releases/<commit>/` and signs `manifest.json` with `data/secrets/release.key` (`cms_release::install`). The builder never sees the key. The artifact hash is the SHA-256 of `manifest.json`; reproducibility holds for the assembly step (same inputs → same bytes), not yet for the cargo build.
- **Approval token.** `wra1.<base64url claims>.<base64url HMAC-SHA256>` with `data/secrets/approval.key`; claims are change request, commit, artifact hash, approver, issued/expiry (15 min) and a nonce recorded in `approvals` (single use).
- **States.** `pending → migrating → compiling → verifying → active`, then `superseded` (replaced by a newer release), `rolled_back` or `failed`. A unique index allows one `active` row.
- **Locks.** Deploys take a per-schema advisory lock, so recovery can tell a crashed deploy from a running one.
- **Monitor.** `CMS_RELEASE_WATCH_SECS` (600), `CMS_RELEASE_CHECK_SECS` (5), `CMS_RELEASE_MIN_SAMPLES` (20). A process that loads a release through `NOTIFY` (e.g. after `cms release activate`) watches it for the rest of its window.
- **Health query.** If a module provides `<id>.health@1`, it is called in shadow mode before the swap; an error or trap fails the release.
- **CLI.** `cms release activate <dir> [--token T | --email E --password P]`, `cms release list`, `cms approve --cr <id> --email E --password P`.
- **Not yet.** Preview-DB dry runs of migrations (jobs pinned to their release came with E10-09, §5), health checks as a monitor input, and the [Revert] action. Manual rollback to any release in the window came in M1 (§6).
