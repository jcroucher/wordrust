# E10 Releases and migrations

- **Goal.** Releases are immutable artifacts plus a DB pointer, activated by an in-process registry swap with no restart. Migrations are expand-only, journalled and crash-safe. Health regressions auto-roll back. Backups (ADR-009, PLAN §6.3, §14).
- **Milestones.**
  - M0.5: artifacts, approval tokens, deployer, swap, auto-rollback, additive migrations.
  - M1: backups.
  - M2: backfill jobs, journal + crash recovery, N/N-1 jobs, physical cleanup.
- **Dependencies.**
  - E03-04 (classifier)
  - E09-11 (compile)
  - E08 (registry, jobs)
  - E02-04 (step-up)
  - E11 (release build in the sandbox)
- **Effort.** 3–4 wk (PLAN §16). Task sum 16.5–18 d (≈ 3.3–3.6 wk).

---

### E10-01 Release artifact format and builder [SK]
**Description:** `releases/<sha>/{modules/*.wasm, theme/, registry.json, migrations.lock, manifest.sig}` is built from a commit in the sandbox and copied by the builder to `data/releases/<sha>/`. The manifest lists file hashes. `manifest.sig` is an HMAC/signature by the deployer key [I].
**Acceptance criteria:**
- Building the same commit twice gives an identical manifest (reproducible hashes [I]).
- A tampered file fails verification.
**Test plan:** Integration test.
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** Release artifacts are local for MVP. S3-compatible shared storage is for scale-out.

**Status:** done 2026-10-14. `crates/cms-release`: `assemble` (builder), `install`/`seal` (deployer key, `data/secrets/release.key`) and `verify`. Same inputs give a byte-identical `manifest.json`; a changed, added or removed file, or an edited manifest, fails verification. Artifacts also carry `schemas/` (site types) and `migrations.lock`.

### E10-02 Approval tokens [SK]
**Description:** Approval tokens are minted only by a human admin session after step-up (E02-04). The token binds change-request id, commit sha and artifact hash, and expires. The deployer verifies it. The builder and MCP can't mint one.
**Acceptance criteria:**
- A token for commit A can't deploy commit B.
- Builder-originated mint attempts fail.
- MCP has no mint tool.
- Expiry is enforced.
**Test plan:** Unit + integration tests, including a "compromised builder" test that calls the deployer without a token.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** Signed with a key held only by `cms` [I].

**Status:** done 2026-10-14. Tokens are `wra1.<claims>.<HMAC>` with `data/secrets/approval.key`, minted by an admin session with a fresh step-up (or `cms approve` with the password), bound to change request + commit + artifact hash, single-use (`approvals` nonce) and valid 15 min. Tests: wrong commit, forged key, no token, replay, expiry, rebuilt change request.

### E10-03 Deployer pipeline [SK]
**Description:** Per PLAN §14:
1. Verify token + hash.
2. Run expand migrations.
3. Compile + `InstancePre`.
4. Smoke/health in shadow mode.
5. Swap the pointer in a DB tx.
6. `ArcSwap` the registry on every node via NOTIFY.

The state machine is persisted.
**Acceptance criteria:**
- A valid release activates with no process restart (PID unchanged).
- In-flight requests finish on the old release.
- Command invocations retry on serialization failure (E09-06); retries are counted in the release health metrics.
- Activation for the Event fixture takes ≤ 60 s plus test time.
**Test plan:** e2e `releases/activate.spec` with a long-running request in flight.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —

**Status:** done 2026-10-14 (`cms_core::releases`, `cms-deploy`). The state machine is persisted in `releases`; one release is `active` (unique index). Activation swaps modules, registry, object types and theme in one `ArcSwap`; the previous set (N-1) stays loaded for instant rollback. Other processes follow `NOTIFY cms_release`. Tested with the example modules: activation in well under 60 s, 200 in-flight calls on the old set and 40 concurrent requests during the swap all succeed, same PID. Jobs pinned to the release that enqueued them came with E10-09 (2026-10-17); the host still resolves object types from the active release.

### E10-04 Additive migration apply [SK]
**Description:** Apply additive migrations from `migrations.lock` in a transaction. `CREATE INDEX CONCURRENTLY` runs outside it. Record a step in `migration_runs`. Dry-run against the preview DB first.
**Acceptance criteria:**
- A follow-up release that adds a field keeps existing events (M0.5 DoD).
- A destructive migration in a release is refused by the deployer.
**Test plan:** Integration tests.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —

**Status:** done 2026-10-14. Plans are computed for all types first, so one destructive change refuses the whole release before any DDL runs; applied steps are journalled per type in `migration_runs`. No preview-DB dry run yet (needs E11-05).

### E10-05 Health monitor and auto-rollback [SK]
**Description:** After activation, monitor for 10 min: error rate, health checks, guest trap rate vs a baseline. On regression, repoint the code pointer to the previous release and record the reason. Data isn't rolled back.
**Acceptance criteria:**
- A fixture release whose command traps on every call auto-rolls back within ≤ 2 min [I].
- History shows the reason.
- Data written meanwhile remains.
**Test plan:** e2e `releases/auto-rollback.spec` (M0.5 DoD).
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** Thresholds: error rate > 2× baseline and > 1% [I].

**Status:** done 2026-10-14. Rates are compared with the previous set's (`> 2×` and `> 1%`, at least 20 samples; `CMS_RELEASE_WATCH_SECS`, `CMS_RELEASE_CHECK_SECS`, `CMS_RELEASE_MIN_SAMPLES`). A release whose command traps on every call rolls back within seconds in the tests; data written meanwhile stays. Health-check failures aren't an input yet.

### E10-06 Manual rollback and rollback window [M1]
**Description:** Repoint to any of the last N releases [I: N=10], with prerequisite checks (no newer migration a release depends on is missing; expand-only makes this safe).
**Acceptance criteria:**
- Rolling back 3 releases works.
- A release outside the window is greyed out.
**Test plan:** Integration test.
**Priority:** P0 · **Effort:** 1 d · **Milestone:** M1
**Deferred from the skeleton** (PLAN open decision 6, resolved 2026-10-13): the skeleton DoD needs auto-rollback (E10-05) only; N and N-1 stay loaded.
**Assumptions:** —
**Status:** done 2026-10-16 (`cms_core::releases::{window, rollback_to}`, `POST /api/v1/releases/{id}/reactivate`). The window is the last 10 releases that were live (`CMS_ROLLBACK_WINDOW`); admins with step-up can make any of them live, with a check that the database has every object type the release's `migrations.lock` expects. The timeline (E07-07) has "Roll back to this release" per release in the window; ones outside it are disabled and greyed. Tests: `crates/cms-core/tests/releases.rs` (three back, forward again, outside the window, missing schema, editors) and `admin/tests/releases.test.ts`. [Revert] (a new change request) is still not built: it needs the builder (E12). [releases §6](../ops/releases.md#6-rollback-window).

### E10-07 Startup recovery of half-applied releases [SK: basic]
**Description:** At startup, resume or roll back a release whose deployer state isn't terminal, and never activate an incomplete one.
**Acceptance criteria:** Killing `cms` at each deployer step, then restarting, always ends in a consistent active release.
**Test plan:** A fault-injection test per step.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M0.5 basic / M2 full journal
**Assumptions:** —

**Status:** basic done 2026-10-14. A fault-injection test stops the deployer before each step and after the pointer commit; `recover` fails interrupted releases (never activating them) and loads the active one. An active release whose artifact no longer verifies is rolled back to its predecessor at startup.

### E10-08 Backfill jobs (resumable, idempotent)
**Description:** Backfill-class migrations run as chunked jobs with checkpoints in `migration_runs`. Progress is shown in the admin. Renames use add + backfill + registry alias.
**Acceptance criteria:**
- Killing a backfill at 50% resumes from the checkpoint and completes with correct data (M2 DoD).
**Test plan:** e2e `migrations/backfill-resume.spec`.
**Priority:** P0 · **Effort:** 2 d · **Milestone:** M2
**Assumptions:** —

**Status:** done 2026-10-17 (`cms_core::backfill`, migration `0030_backfills.sql`, `releases::{resume, recover_with}`; [releases §7](../ops/releases.md#7-crash-recovery), [data-model §12.3](../data-model.md#123-mechanics)). [V] A migration's backfill steps are journalled in `migration_runs.backfill` in the same transaction that records the new schema, so they can't be lost. Batched steps (`id > $1 … LIMIT $2 RETURNING id`) run one batch per transaction, and that transaction moves the checkpoint (`migration_runs.progress`: step, `last_id`, rows, batches); a killed run loses only the batch in flight. Other steps (validate a constraint, verify a rename) run once. Each batch locks the run row, so two runners take turns. Batch size `CMS_BACKFILL_BATCH` (default 1000). [V] At startup a release interrupted while `migrating` with an unfinished journalled backfill isn't failed: recovery resumes it in the background (the backfill from its checkpoint, then the remaining migrations and steps 3–6), and it goes live only when that passes; the previous release serves meanwhile. Backfills outside any release (startup schema apply) are finished by `db::apply_types`. [V] Renames: add + backfill + alias. The rename migration now adds a sync trigger (`cms_rename_<table>_<new>`): on insert the column that was given fills the other, on update the changed one wins, so writes by the old release during the backfill, and by the new release after it (for rollback), keep both columns equal; a final step fails the migration if any row still differs. Inputs that use the old field name are written to the new one (`objects::values::prepare`; both at once is a 422). [V] Progress in the admin: `GET /api/v1/releases` and `/releases/{id}` include `migrations` (type, class, status, rows copied, step of steps), shown in the Releases timeline. [V] Tests: `crates/cms-core/tests/releases.rs` `a_killed_backfill_resumes_from_its_checkpoint_and_completes` (2,400 rows, killed after 12 batches of 100 at 50%, old-code writes meanwhile, a fresh process resumes from the checkpoint: 1,200 + 1,200 rows, every row equal, release active, journal `done`) and `backfill_batches_are_idempotent`; `objects::values` `a_renamed_fields_old_name_is_an_alias`; `cms-schema/tests/classify.rs` (rename applied with `$2`); `admin/tests/releases.test.ts`. [I] Deviations: the DoD's Playwright `migrations/backfill-resume.spec` is this Rust integration test (the kill is the `stop_after_batches` hook at a batch boundary; a kill mid-batch is a rolled-back transaction); backfills run in the deployer, not on the E08 job queue, because the deployer must wait for them before activating and holds the deploy lock. Not yet: alias reads (a query or filter naming `mood`), revision restore through `aliases`, SDK `#[deprecated]`.

### E10-09 Multi-release jobs and events (N and N-1)
**Description:** Jobs and events record the release id they were created under and run against it. N and N-1 stay loaded. Older ones are drained or rebased [I].
**Acceptance criteria:** A job enqueued under N-1 runs with the N-1 module after N activates.
**Test plan:** Integration test.
**Priority:** P1 · **Effort:** 1.5 d · **Milestone:** M2
**Assumptions:** —

**Status:** done 2026-10-17 (migration `0031_release_pinning.sql`, `AppState::loaded_set`, `jobs::worker::pick_set`, [releases §5](../ops/releases.md#5-multi-release-jobs-n-and-n-1)). [V] Every job and outbox event records its release: a guest's job is pinned to the release its module was loaded from (`HostState.release_id`); anything else gets the release active in the database when it's written (`cms_active_release()`, a column default and the `enqueue` fallback). [V] The worker runs a module job or event delivery on that release's set, N or N-1 (both loaded), and the dispatcher takes an event's subscribers from its own release's registry and pins the deliveries to it. [V] Older releases (not loaded any more): the job runs on N if N still declares the same job in the same module, or still subscribes the module to the same event (`name@major`); otherwise it's dead-lettered at once with the reason (no retries), so it shows in Developer → Jobs. Core jobs always run on N. [V] A rolled-back (or failed) release never runs again, although its set stays loaded as N-1 for the swap: N-1 only runs work while its release is still `superseded` (`AppState::runnable_set`, checked per job), so work pinned to a rolled-back release falls back to the rules above (run on N if N declares it, else dead-lettered). Security review fix 2026-10-17; `work_pinned_to_a_rolled_back_release_never_runs_its_code`. [V] Test: `crates/cms-core/tests/release_jobs.rs` `jobs_and_events_run_on_the_release_that_created_them` (a job, a job only A declares and an event, all created under A, run on A after B activates; B's job on B; after C activates, A's still-declared job runs on C and the other is dead-lettered with no retries). [I] Not done: unloading N-1 early once no queued job references it (it's replaced at the next activation anyway), and module host calls (object types) still resolve against the active release, which expand-only migrations make safe for N-1 code.

### E10-10 Physical cleanup action
**Description:** An admin-only, step-up action to drop a deprecated column. Allowed only when no release in the rollback window references the field. Takes a snapshot first.
**Acceptance criteria:**
- Blocked while a referencing release is in the window.
- The snapshot exists before the drop.
**Test plan:** Integration test.
**Priority:** P2 · **Effort:** 1 d · **Milestone:** M2
**Assumptions:** —

**Status:** done 2026-10-17 (`releases::cleanup`, `GET/POST /api/v1/schema/cleanup`; [data-model §13.3](../data-model.md#133-drop--deprecate-and-hide)). [V] Candidates are columns of applied object tables that our migrations marked `cms:deprecated` and that the applied schema no longer maps to a field: today, a renamed field's old column. Each lists what blocks it: the live schema, or any release in the rollback window whose schemas map a field to it (a release whose artifact can't be read blocks too). [V] `POST {type_id, column}` is for admins with a fresh step-up, never the agent or a PAT. Under the deploy lock it re-checks, takes a `preflight` backup and verifies it (a failed check is `backup_failed`, nothing dropped), then in one transaction with `lock_timeout = 2s` drops the rename's sync trigger and the column and writes an audit row (`schema.cleanup`, with the backup's name). Blocked: 409 `still_referenced`, and no backup is taken. [V] Found by the verify step and fixed: a backup taken after a rename couldn't be restored (the old column isn't in any schema). The restore now recreates it from our catalog with its marker and sync trigger (`ops::data::restore_renamed_column`), and sets sequences in the current schema instead of `public`. [V] Test: `crates/cms-core/tests/releases.rs` `physical_cleanup_waits_for_the_window_and_backs_up_first` (blocked by the pre-rename release, needs step-up, editors refused; after 10 more releases it drops `mood`; the verified backup holds the column; trigger gone, data kept, the old name still works as an alias on writes). [I] Deprecated fields still in the schema (§13.3 "deprecate and hide") and `ext` keys aren't candidates yet; there's no admin screen (API only).

### E10-11 Nightly backups and `cms backup verify`
**Description:** Nightly `pg_dump` + restic (uploads + repo) to local and/or S3/SFTP. Retention policy. `cms backup verify` restores into a scratch DB and checks counts. A CI restore drill.
**Acceptance criteria:**
- The backup runs on schedule.
- The verify command passes on a fresh backup and fails on a corrupted one.
**Test plan:** CI restore drill.
**Priority:** P0 · **Effort:** 1.5–2 d · **Milestone:** M1
**Assumptions:** restic is bundled in the `cms` image or a sidecar [I].
**Status:** done 2026-10-16. Nightly job `core.backup.nightly` (02:47 UTC; `CMS_BACKUP_NIGHTLY=off` or setting `backups.nightly`) backs up into `data/backups/` with uploads and release artifacts in a shared content-addressed store, applies retention (7 daily, 4 weekly, 6 monthly; 5 pre-flight; manual and reset kept) and copies off-host with restic when `CMS_BACKUP_RESTIC_REPOSITORY` is set (restic is in the image). `cms backup create|list|verify|prune|restore`; verify checks every checksum and the site mirror and loads the data into a scratch database whose row counts must match, and fails on a corrupted backup. The CI restore drill is `crates/cms/tests/ops_cli.rs` `restore_drill` in the `rust` job. Not verified: restic against a real off-host target (a stand-in binary is tested). [backups](../ops/backups.md).
