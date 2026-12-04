# E11 Builder and sandbox

- **Goal.** The `builder` service owns the site repo and orchestrates and never executes repo code. The `sandbox` runs all unvalidated code (C14, PLAN §10.2). Includes:
  - worktrees
  - a sandbox job API
  - a crate mirror with allow-list and cooldown
  - the checks gate
  - gitleaks
  - commit trailers
- **Milestones.**
  - M0.5: worktrees, sandbox jobs, preview DB, basic checks gate, merge with trailers.
  - M2: crate mirror, egress proxy, full checks gate incl. perf budget, masked preview.
- **Dependencies.** E01-07 (compose), E09-10 (`test-host`), E03-04 (migrations), E15-01 (perf harness, for the M2 gate).
- **Effort.** 3–4 wk (PLAN §16). Task sum 18–19 d (≈ 3.6–3.8 wk).

---

### E11-01 Builder service and site repo ownership [SK]
**Description:** The `builder` binary is the only writer of `data/site/`. `cms` talks to it via the job queue (no repo write access, no Docker socket in `cms`). Built on git2.
**Acceptance criteria:**
- The `cms` container mounts `data/site` read-only [I] or not at all.
- Builder jobs are consumed from the queue.
- The compose check verifies `cms` has no Docker socket.
**Test plan:** Compose inspection test + integration test.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** `cms` reads release artifacts, not the repo.
**Status:** done 2026-10-13 (`crates/builder`, `builder serve`). Consumes `builder.*` jobs (`cms_core::jobs::BuilderJobQueue`; the cms worker never claims them) and records results in `builder_worktrees` / `builder_checks` (migration 0006). Compose: `cms` mounts `data/site` read-only, the builder owns it, and nothing mounts a Docker socket — checked by `crates/builder/tests/compose.rs`. Compose itself is unrun here (no Docker).

### E11-02 Worktrees per change request [SK]
**Description:** Create `cr/<id>` branch + worktree under `data/site/.worktrees/`. Edit operations are confined to the allow-listed globs (`modules/**`, `themes/**`, `schemas/**`, `site.toml`, `docs/**`). Discard and cleanup.
**Acceptance criteria:**
- Edits outside the allow-list are refused.
- Path traversal (`../`) and symlink escapes are refused.
- Discarding removes the worktree and branch.
**Test plan:** Unit tests including traversal/symlink fixtures.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** done 2026-10-13 (`builder::worktree`, `builder::policy`). Besides the allow-list, `Cargo.toml`, `Cargo.lock`, `module.toml`, toolchain files and `.cargo/` are never editable; `.git`, `.worktrees` and `target` are never readable. `update_from_main` brings an overtaken change request up to date.

### E11-03 Sandbox job API [SK]
**Description:** The builder dispatches jobs (`check`, `build`, `test`, `preview.build`, `perf`) to the sandbox container: a read-only mount of the worktree snapshot, a writable `target/` cache, CPU/mem/time caps, no secrets, network only to `pg-preview` (egress denied in M0.5). The result is structured JSON plus logs.
**Acceptance criteria:**
- `cargo check` on the Event module returns diagnostics as JSON.
- A job exceeding its time cap is killed and reported.
- The sandbox env contains no secret variables (assertion).
- An outbound network attempt fails.
- Each module is built with its own `cargo build -p <id> --target wasm32-wasip2`. One workspace-wide build unifies `cms-sdk` features across modules, so a module would import capabilities it never declared and fail to load (found in group C).
- The worktree is always mounted at the fixed path `/work`: cargo fingerprints include absolute paths, so a varying mount path makes every build cold ([S3](../research/spikes/s3-agent.md)).
**Test plan:** Integration tests with hostile fixtures (`build.rs` that tries the network or reads env).
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** Hardening per PLAN §11 (no caps, read-only rootfs, seccomp). gVisor is optional.
**Status:** done 2026-10-13 with three backends (`builder::sandbox`). Production: the `sandbox` container runs `builder sandbox-agent`, and the builder sends jobs to it over the internal sandbox network — no Docker socket anywhere (TB3), so isolation comes from the container's compose settings. `docker` (one container per job) is for a builder running outside compose; its argv is unit-tested, never run here. `local-unsafe-dev` is opt-in and not a sandbox: it scrubs the environment, works on a disposable copy and enforces the time cap on the process group, but gives no network or filesystem isolation (tests document which protections are container-only). Each change request builds in its own target directory (`data/cache/target/<cr>`), so one change request's build scripts can't poison another's outputs; this makes the first build of every change request cold (relevant to E11-04). Checked components are copied to a builder-owned store (`data/cache/artifacts/<cr>/<sha>/`) and re-hashed against the green report before the preview, the merge and the release artifact use them.

### E11-04 Warm build cache [M2]
**Description:** A per-site `target/` under `data/cache/target/`, plus sccache [I]. Keeps the warm incremental build within the S3 gate.
**Acceptance criteria:** A warm incremental rebuild of the Event module after a one-line change takes ≤ 10 s on the reference box. (S3 on macOS: 0.8–1.9 s warm; a new worktree on a warm shared cache 6–8 s; cold 26 s check / 43 s build.)
**Test plan:** A scripted perf check in CI (nightly [I]).
**Priority:** P0 · **Effort:** 1 d · **Milestone:** M2
**Deferred from the skeleton** (PLAN open decision 6, resolved 2026-10-13): the skeleton relies on Cargo's default incremental `target/` under `data/cache/target/`; sccache and tuning come later.
**Assumptions:** —
**Status:** done 2026-10-19 (`builder::sandbox::cache`, builder job `builder.cache.warm`). [V] After each merge (and at builder start) the builder checks out `main` as `_main` and runs the gate's own clippy, test (`--no-run`) and wasm builds in the sandbox into `data/cache/target/_main`. A change request's first job starts its target directory as a copy of that base (mtimes kept, symlinks dropped, hard links copied), so only the site's crates compile. Measured on the dev box (`crates/builder/tests/flow.rs` `a_new_change_request_starts_from_mains_warm_build`, local backend): first build in a new change request 1.4 s, a one-line change 0.7 s, against the 10 s budget; the test runs on every PR, not nightly. [V] Security: the `sandbox` agent mounts the whole target root into every job, so it now seals each target directory after its jobs and wipes one that changed before its next (also closing a cross-change-request poisoning path that predates the base); the base is copied only while its seal holds ([threat model §3.4](../security/threat-model.md#34-boundary-4-builder--sandbox)). Seals are in memory, so an agent restart costs one cold build per directory. [I] sccache isn't used: a compile cache shared by all change requests is the channel the copies avoid. Not done: removing target directories of closed change requests (the builder mounts the cache read-only).

### E11-05 Preview DB provisioning with synthetic seed [SK]
**Description:** A per-change-request preview DB on `pg-preview` with the schema + a synthetic seed generated from the schemas. Torn down on merge or discard.
**Acceptance criteria:**
- The preview DB has the migrated schema plus ≥ 20 synthetic rows per type [I].
- It contains no production rows (assertion by ID-set disjointness [I]).
**Test plan:** Integration test.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** The masked subset is E11-10.
**Status:** done 2026-10-13 (`builder::preview::provision`). One schema per change request (`preview_<id>`) in the preview database (`pg-preview` in compose; a separate database from production), ≥ 20 synthetic rows per content type from the schemas; no rows are ever copied from production (tested by id disjointness).

### E11-06 Preview URL [SK]
**Description:** Serve the change request's candidate release from the preview DB at a per-change-request preview URL (auth-gated, `noindex`).
**Acceptance criteria:**
- The preview shows the new Event type and page.
- Anonymous access is denied.
- Production data isn't visible.
**Test plan:** e2e in the skeleton demo.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** The preview runs a `cms` instance (role `preview`) inside the sandbox network [I].
**Status:** done 2026-10-13 (`cms_core::preview`, served by `cms serve`). `POST /preview/<cr>` (editor/admin + CSRF) mints a 15-minute HMAC token; `GET /preview/<cr>/…?t=` swaps it for a path-scoped cookie. Every request also needs an editor session; responses are `noindex`, `no-store` and `Content-Security-Policy: sandbox allow-scripts allow-forms allow-popups` (an opaque origin, so preview scripts can't use the editor's session; a separate preview origin is a later hardening); root-relative links are rewritten to stay inside the preview.

### E11-07 Checks gate, skeleton set [SK]
**Description:** Gate = fmt, clippy `-D warnings`, native tests, WASM build, `test-host` integration tests, contract tests, migration dry-run, gitleaks. Results attach to the change request. Any failure blocks approval.
**Acceptance criteria:**
- A seeded clippy warning blocks.
- A seeded secret blocks.
- A failing migration dry-run blocks.
- Results render in the change-request card.
- A perf report for the changed routes (S6 scripts) is attached and shown. It is informational at M0.5 and becomes gating in E11-11 [I]. This is needed because the M0.5 DoD says "Diff, tests and perf are shown".
**Test plan:** A fixture change request per failure type.
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** —
**Status:** skeleton set done 2026-10-13 (`builder::checks`): fmt, clippy, native tests, per-module wasm build, test-host scenarios, migration dry-run (main's schemas, then the change request's), cargo-deny (when the site has `deny.toml`), gitleaks. Clippy warnings, a leaked token and a destructive schema change each turn it red with diagnostics. Not yet: contract tests and the perf report (informational at M0.5).

### E11-08 Merge commit with trailers [SK]
**Description:** On approval, the builder creates a merge commit with trailers `Change-Request:`, `Agent:`, `Model:`, `Tests:`. The approved sha is bound to the approval token.
**Acceptance criteria:**
- The trailers are present and parseable.
- A merge that doesn't match the approved sha is refused.
**Test plan:** Unit test.
**Priority:** P0 · **Effort:** 0.5–1 d
**Assumptions:** —
**Status:** done 2026-10-13 (`builder::merge`). Always a merge commit with `Change-Request`, `Agent`, `Model`, `Tests` trailers; refused unless the branch is at the approved commit, a green report exists for exactly that commit, and the merge result is the checked tree (otherwise `update_from_main` and re-check). The merge assembles the unsigned release artifact (`data/releases/unsigned/<commit>/`, `cms-release`).

### E11-09 Crate mirror with allow-list and 7-day cooldown
**Description:** A private crate mirror in `data/cache/crates/`. Only allow-listed crates, only versions ≥ 7 days old. `deps.add` needs approval. cargo-deny/cargo-audit in the gate.
**Acceptance criteria:**
- A non-allow-listed crate fails the build.
- A version published < 7 days ago is unavailable.
- An advisory-flagged crate fails the gate.
**Test plan:** Integration tests with a fixture registry index.
**Priority:** P0 · **Effort:** 2 d · **Milestone:** M2
**Assumptions:** Mirror tooling TBD (e.g. a sparse-index proxy) [I].
**Status:** done 2026-10-19 (`builder::mirror`, builder job `builder.mirror.sync` and `builder mirror-sync`, migration `0043_crate_allowlist.sql`; [docker.md](../ops/docker.md)). [V] The mirror is a Cargo local registry in `data/cache/crates/`, written only by the builder and mounted read-only into the sandbox, whose Cargo config replaces `crates-io` with it (jobs stay offline: no proxy is needed for crates). A sync takes the allow-list (the SDK's 35-crate closure, kept equal to `examples/Cargo.lock` by a test, plus approved rows of `crate_allowlist`), reads each crate's sparse-index file upstream, and keeps a version only if it was published ≥ 7 days ago (`pubtime` in the index, else the crates.io versions API; unknown = held back), isn't yanked, has no blocking RustSec advisory (OSV; informational ones are shown as warnings), and its archive matches the index SHA-256. `mirror.json` records every version's status; when OSV can't be reached, checked versions stay and new ones wait (`unchecked`). Syncs run at builder start and daily. [V] The gate's first step, `crates`, reads the change request's `Cargo.lock` as data and fails each crates.io package that isn't allow-listed or available, saying why (cooling until a date, advisory ids, yanked, not in the mirror); other registries and git sources fail too. Tests: `crates/builder/tests/mirror.rs` (fixture upstream, real `cargo package` crates, real offline builds against the mirror; the gate step), agent unit tests for the Cargo config and `CARGO_HOME` seal. [I] `cargo-audit` isn't run separately: the advisory check is the sync's and the step's. Not done: removing archives of crates taken off the allow-list (their index files go, so nothing resolves them).

### E11-10 Egress proxy and masked preview subset
**Description:** The `egress` service (Smokescreen [I]) with allow-lists for the sandbox and for `http-egress`. An optional PII-masked prod subset for previews, driven by schema `pii` flags.
**Acceptance criteria:**
- The sandbox can reach only the crate mirror.
- Module `http-egress` reaches only manifest-declared hosts.
- Masked preview rows contain no original PII values.
**Test plan:** Integration tests + a PII assertion.
**Priority:** P0 · **Effort:** 2 d · **Milestone:** M2
**Assumptions:** —
**Status:** done 2026-10-19, without a separate proxy service [I] ([extension-api §4](../extension-api.md#4-capabilities), [threat model §3.5](../security/threat-model.md#35-boundary-5-everything--egress-proxy--internet)). [V] *Sandbox:* its only network is the internal `sandbox` network (builder, `pg-preview`), and crates come from the read-only mirror (E11-09), so it reaches nothing outside; `crates/builder/tests/compose.rs` asserts the network and mounts, and Docker-backend jobs run with `--network none` unless they need the preview database. [V] *Modules:* `http-egress` works now, held to the module's `http:<host>[:<port>]` capabilities by `cms_core::egress` (https only, one DNS resolution with every address public and the connection pinned to it, no redirects, 10 s and 1 MiB caps, header scrubbing, secret injection for `secret:<name>`; none from filters or interceptors). SDK `ctx.http()` behind the `http` feature, `MemSite::respond`/`requests`. Tests: `crates/cms-host/tests/egress.rs`, unit tests in `egress.rs`. [V] *Masked preview subset:* `BUILDER_PREVIEW_MASKED_ROWS=n` copies the newest `n` rows (≤ 100) per content type from production into each preview after the synthetic seed (`builder::masked`): every `pii` field (and `email`/`user` fields, `pii` by default) becomes a made-up value of its type, `user` references become the preview author, media and terms are dropped, references are kept only between copied rows. `crates/builder/tests/masked.rs` seeds canary names, emails, phones and an owner's address and finds none anywhere in the preview schema, while the non-PII notes and the company are there. [V] Masking follows production's definitions, not the change request's (which the agent writes): a field is copied as is only when both agree on its type and neither marks it `pii`, hidden or deprecated (security review 2026-10-19). [I] Free text that isn't flagged `pii` is copied as is: the flags are the schema author's call. Not done: per-module egress rate limits.

### E11-11 Full checks gate: audit, axe, perf budget, Semgrep
**Description:** Add cargo-deny/audit, axe on changed routes, Semgrep rules [I], and a k6/oha profile on changed routes in the sandbox. A > 15% p95 regression blocks unless the user explicitly overrides.
**Acceptance criteria:**
- A fixture change request with a deliberate slow query (> 15% p95 regression) blocks approval.
- The override requires step-up and is audited.
**Test plan:** e2e `checks/perf-budget.spec` (M2 DoD).
**Priority:** P0 · **Effort:** 2 d · **Milestone:** M2
**Assumptions:** —
**Status:** done 2026-10-19 ([performance §6](../performance.md#6-perf-budgets-in-the-checks-gate)). [V] *Perf:* `test-host --perf` builds the site in-process the way `cms` serves it (schemas, theme, the compiled modules, page and fragment caches off), seeds synthetic rows (`cms_core::synthetic`, shared with previews) and times GETs of the home page and three item pages per public type. The gate runs it in the sandbox on an export of `main` (no branch; its modules rebuilt from the warm base) and on the change request, alternating, three rounds; each page's best p95 counts, and a page fails if it's > 15 % **and** ≥ 2 ms slower than on `main`, or answers an error where `main` doesn't. A failed `perf` step makes the report red, so the change can't reach `ready` or be approved. *Override:* `POST /api/v1/agent/change-requests/{id}/accept-perf {reason}` (admin, fresh step-up, only when `perf` is the latest report's only failed step) records `perf_overrides (change_request, sha)` and audits `checks.perf_accepted` with the regressions; the builder's `green_report` then treats that commit's report as green, marked `perf_accepted`; a new commit is timed again. The admin card lists the slow pages and offers [Accept the slowdown] with the reason and password. Test: `crates/builder/tests/perf_budget.rs` (an unchanged change request within budget; a layout that prints a long list on every page, 10–20× slower, red; acceptance refused without a step-up and for a report with no slowdown, then green for that commit only and audited), `admin/tests/changes.test.ts`. [V] *Accessibility:* the same pages get static WCAG checks (`test-host` `a11y.rs`: page language, title, image alt, link names, form labels, duplicate ids, heading order) and the `a11y` step fails on a rule a page breaks more often than on `main`. [I] Not axe-core itself: there's no browser in the sandbox; axe runs on the admin in Vitest and on the e2e pages. [V] *Rules:* the `rules` step stands in for Semgrep [I] (not in the image): unsafe code and `std::fs/net/process/thread/env` in module code, and `|safe` in templates fail it; `unwrap`/`expect`/`panic!` and inline scripts warn; only lines `main` doesn't have count (`builder::rules`). *Audit:* `cargo deny` (bans, licences, sources) as before; advisories come from the crate mirror's `crates` step (E11-09). [I] Routes are every public type's pages rather than only the "changed" ones: cheaper to time than to compute exactly, and a superset. **Open (2026-10-23):** on GitHub's shared 2-vCPU runners the gate failed harmless changes (one page 16 %, 3.6 ms slower, twice in five CI runs), so the CI survival tests run with `BUILDER_PERF_BUDGET=0` and `perf_budget.rs` uses 50 % / 5 ms. Whether a production builder on a busy 2-vCPU host flaps the same way is unmeasured [I]; re-timing only the flagged pages before failing would be the fix.

### E11-12 Production-clone migration dry-run
**Description:** Builder-run `pg_dump`/restore into an ephemeral DB, apply the migration, and return counts, timings and errors only. No rows go to the agent.
**Acceptance criteria:** The report has only aggregates (schema-checked output).
**Test plan:** Integration test.
**Priority:** P1 · **Effort:** 1 d · **Milestone:** M2
**Assumptions:** Size limit for clones [I].

**Status:** done 2026-10-17 (`builder::clone`, `cms_core::ops::clone`, check step `migrations-clone`). [V] When a change request's schemas include a backfill-class change against main's, and the preview dry run passed, the checks gate copies production into a scratch `clone_<cr>_<rand>` schema. It reads production in one REPEATABLE READ READ ONLY transaction with the snapshot machinery: rows as COPY text into builder-private `data/cache/clones/` (deleted after), the schema rebuilt by our own code, and session, token, approval and email rows left out. It then applies the change request's schemas type by type, times each, counts rows and backfilled rows, and drops the schema. [V] Aggregates only: the report (`ops::clone::Report`: status, size, clone row/table counts, per type class, versions, rows, backfilled rows, duration, error) is validated against `crates/cms-core/src/ops/clone-report.schema.json` (closed objects; free text may not contain `=` or `"`) before it leaves the builder; a report that fails is replaced by a bare failure. Database errors become SQLSTATE plus constraint, table and column names (`ops::clone::safe_error`), because Postgres messages can quote values. [V] The clone never goes where the sandbox can connect: `BUILDER_CLONE_DATABASE_URL` defaults to the production database (a `clone_*` schema next to `public`), and a target equal to the preview or sandbox database turns the step off with a warning. `BUILDER_CLONE_DRY_RUN` (default on), `BUILDER_CLONE_MAX_BYTES` (default 2 GiB [I]; larger databases are skipped with the reason). [V] Tests: `crates/builder/tests/clone.rs` (a rename backfills 300 rows on the clone with production untouched and no scratch schema or files left; additive changes get no step; over the size limit it's skipped; a unique constraint that fails on duplicated values reports `database error 23505` and never the planted value). [I] It uses COPY through files instead of `pg_dump`/restore (the images carry no Postgres client tools); the clone shares production's server, so a large clone loads it. [V] The agent sees only the step's status and, on a failure, each failing type with its SQLSTATE (`clone::model_view`, via `agent::tools::step_for_model`); counts, sizes, timings and constraint, table and column names are for the human on the change-request card (fixed 2026-10-17; before, the agent got the full summary and diagnostics).
