# E09d Persistence and safety

- **Goal.** Rebuilds, recreates and upgrades never lose content, uploads, AI changes or in-flight work (ADR-013, PLAN §14 "State and persistence", R15).
- **Milestones.**
  - M0.5: data-root layout, read-only containers, install-ID interlock, builder resume, rebuild-survival e2e (PLAN: "skeleton: the layout, interlock and e2e").
  - M1: atomic uploads + integrity job, pre-flight backups, Postgres major path, `cms reset`.
- **Dependencies.** E01-07 (compose), E10 (release pointer), E11/E12 (change-request state).
- **Effort.** 1–2 wk (PLAN §16). Task sum 10.5–11 d (≈ 2.1–2.2 wk). The task sum is at the top of the PLAN range.

---

### E09d-01 Data-root layout and path policy [SK]
**Description:** A single bind-mounted data root (`./data/`, configurable). Subdirectories per the PLAN §14 state table: `postgres/`, `uploads/{originals,variants,.incoming}`, `site/` (+ `.worktrees/`), `releases/`, `cache/{cwasm,crates,target}`, `secrets/` (0600), `backups/`. One `DataRoot` type in code. No other writable path.
**Acceptance criteria:**
- `cms` refuses to start if the data root isn't a mount (overridable only in dev [I]).
- The directory tree is created with the expected modes.
**Test plan:** Integration test + a compose check.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** No named volumes.
**Status:** done 2026-10-13 (`crates/cms-core/src/data_root.rs`). The mount check is enforced when `CMS_REQUIRE_MOUNT=1` (set in the image); native dev runs skip it.

### E09d-02 Read-only containers and fixed UIDs [SK]
**Description:** `read_only: true` + tmpfs `/tmp` for every service. Fixed UID/GID per image. Dev mode bind-mounts source separately from `./data/`.
**Acceptance criteria:**
- A write outside the data root fails loudly (test endpoint/job in dev [I]).
- File ownership is unchanged after an image rebuild.
**Test plan:** A CI script asserting `docker inspect` ReadonlyRootfs plus a stat on the data root after rebuild.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —
**Status:** written 2026-10-13: `read_only` + tmpfs for every service, `cms` as 10001:10001, no-new-privileges. Checked by the CI `image` job; the after-rebuild ownership stat belongs to E09d-09.

### E09d-03 Install-ID interlock [SK]
**Description:** Write an `install_id` marker into `data/postgres`, `data/site` and `data/uploads`, and store the same ID in the DB. On startup, refuse to init or run the setup wizard if any store is empty while another is populated, or if the IDs mismatch.
**Acceptance criteria:**
- An empty DB next to a populated repo refuses with an explanatory error.
- Mismatched IDs refuse.
- A clean empty root initialises.
**Test plan:** An integration matrix (all combinations of empty/populated). This is step 8 of the rebuild-survival e2e.
**Priority:** P0 · **Effort:** 1–1.5 d
**Assumptions:** —
**Status:** done 2026-10-13 (`crates/cms-core/src/install.rs`). Markers: the `install` settings row, `uploads/.install_id` and `site/.git/cms-install-id`, with no marker inside `postgres/` ([persistence §4.1](../ops/persistence.md#41-install-identity-check)). A full unit matrix, plus binary tests in `crates/cms/tests/init.rs`.

### E09d-04 Builder resume of interrupted change requests [SK]
**Description:** On builder start, scan `change_requests`/`agent_runs` in non-terminal states and their worktrees. Mark them `interrupted`. Offer resume or discard. Resume continues from the last persisted step.
**Acceptance criteria:**
- Kill the builder mid-implement: after restart the change request shows `interrupted`, and resume completes it with the same worktree.
**Test plan:** e2e with a recorded LLM and a kill step.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** Agent steps are persisted after each tool call [I].

**Status:** done 2026-10-14 (`builder::agent::recover`, `POST /change-requests/{id}/resume`). Runs are saved after every model turn and tool call; a builder killed after its first edit leaves the change request `implementing`, a restart marks it `interrupted`, and resume finishes it in the same worktree without repeating the edit (`crates/builder/tests/agent.rs`). Tested with an in-process kill hook, not a container kill.

### E09d-05 Atomic uploads and nightly integrity job
**Description:** Write to `uploads/.incoming`, fsync, rename, then commit the DB row. A nightly job reconciles DB rows against files and reports orphans or missing files.
**Acceptance criteria:**
- A crash between write and commit leaves no DB row pointing at a missing file.
- The integrity report lists a deliberately orphaned file.
**Test plan:** Fault-injection integration test.
**Priority:** P0 · **Effort:** 1 d · **Milestone:** M1
**Assumptions:** —
**Status:** done 2026-10-14 (`media::integrity`, job `core.media.integrity`, nightly 03:17 UTC; `GET/POST /api/v1/media/integrity` for admins). The fault-injection test in `crates/cms-core/tests/media.rs` fails the row insert with a DB trigger. Reports orphans in `originals/` and `sources/` and missing files, and removes `.incoming` temp files older than 24 h.

### E09d-06 Pre-flight backups for `cms upgrade` / `cms rebuild`
**Description:** Take an automatic `pg_dump` + repo bundle before pulling or recreating. Abort if the backup fails.
**Acceptance criteria:**
- Both commands produce a timestamped backup in `data/backups/` before acting.
- A failing dump aborts the upgrade.
**Test plan:** Integration test with a simulated dump failure.
**Priority:** P0 · **Effort:** 1 d · **Milestone:** M1
**Assumptions:** —
**Status:** done 2026-10-16. The `cms` container can't rebuild or upgrade itself, so `cms upgrade`/`cms rebuild` are the host script `deploy/wordrust upgrade|rebuild`; each first runs `cms backup create --kind preflight` (a timestamped `data/backups/<UTC time>-preflight/`: the database's rows, a mirror of every site ref, new uploads into the shared store) and stops with nothing changed if it fails. `crates/cms/tests/ops_cli.rs` drives the script with a stand-in for `docker compose`; a dump that fails part-way is tested in `crates/cms-core/tests/ops.rs`. Data snapshot instead of `pg_dump` + `git bundle` ([backups §7](../ops/backups.md#7-format-and-trust-boundaries)). Not built: the plan's sandbox test run against the new core before an upgrade, and automatic revert.

### E09d-07 Postgres major-upgrade path
**Description:** Pin the Postgres major in compose. `cms upgrade --postgres` does dump → new major → restore → verify (row counts + checksums of key tables [I]), and never swaps the image in place.
**Acceptance criteria:** A 17 → 18 upgrade on the fixture site preserves content, verified by the post-restore checks.
**Test plan:** CI job (nightly [I]).
**Priority:** P1 · **Effort:** 1.5 d · **Milestone:** M1
**Assumptions:** —
**Status:** done 2026-10-16, CI job unrun. Compose pins `postgres:17.11`. `cms upgrade --postgres --target <url>`: a pre-flight backup, loaded into the new, empty database by our own schema code, then every table's row count and md5 (rows as JSON, in UTC) compared with the source; it never swaps an image or touches the source. Runbook: [persistence §7.6](../ops/persistence.md#76-postgres-major-upgrade). Tested 16 → 17 locally with a throwaway PostgreSQL 16 cluster (`crates/cms/tests/ops_cli.rs`, skipped when no older PostgreSQL is installed). The 17 → 18 job is `.github/workflows/nightly.yml` and hasn't run.

### E09d-08 `cms reset` safeguards
**Description:** Requires typing the site name and takes a final backup first. Docs and CLI warn that only deleting `./data/` destroys data.
**Acceptance criteria:**
- A wrong name aborts.
- A backup exists before the reset proceeds.
**Test plan:** CLI integration test.
**Priority:** P1 · **Effort:** 0.5 d · **Milestone:** M1
**Assumptions:** —
**Status:** done 2026-10-16 (`cms reset [--confirm <name>]`, `deploy/wordrust reset`). Asks for the site's name (its title); a wrong name changes nothing. Takes a `reset` backup first and stops if it fails; then empties the database, uploads, site repo, releases and `.cwasm` cache, keeping `data/backups/` and the host keys, so `cms backup restore` undoes it. The prompt and the docs say only deleting `./data/` destroys data. Tests: `crates/cms/tests/ops_cli.rs` (through the binary) and `crates/cms-core/tests/ops.rs` (reset, then restore).

### E09d-09 Rebuild-survival e2e (release gate) [SK]
**Description:** Script the PLAN §14 e2e:
1. Install.
2. Content + media.
3. Deploy an AI change (recorded LLM).
4. Leave a second change request mid-flight.
5. Save a visual-editor draft. This step is enabled from M6 [I]. Until then a `drafts/<user>` commit fixture stands in.
6. `docker compose build --no-cache` + `up -d --force-recreate`, then `down` + `up`, then `down -v` + `up`.
7. Assert content, byte-identical files, Git history, release pointer, draft, and a resumable change request.
8. Assert the empty-DB refusal.

Runs on every core PR.
**Acceptance criteria:** The e2e passes in CI, and is required for merging core PRs.
**Test plan:** The test itself, `ops/rebuild-survival.spec`.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** CI runners can run Docker Compose.
**Status:** written 2026-10-14, in two layers ([persistence §8.1](../ops/persistence.md#81-how-to-run-it)):
- **Process layer: passes locally.** `crates/cms/tests/rebuild_survival.rs` runs the real `cms serve` and `builder serve`. The builder is killed mid-gate (SIGKILL), then both processes are stopped with SIGTERM and started again. It also covers resume to `ready` in the same worktree and the empty-DB refusal.
- **Docker layer: not yet run.** `scripts/rebuild-survival.sh` is the CI job `rebuild-survival (compose)`. It has not run because Docker wasn't available. Its first green CI run closes this card. Making the job a required check is a repository setting.
- **The draft** is a draft post plus a `drafts/admin` commit, until M6.
