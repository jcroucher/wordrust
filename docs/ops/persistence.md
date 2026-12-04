# State and persistence

**Hard requirement:** rebuilds must never lose changes or uploads. This expands PLAN §14 "State and persistence" ([`../PLAN.md`](../PLAN.md#14-docker-cicd-and-self-hosting)) and ADR-013 ([ADR-013](../adr/0013-stateless-images-data-root.md), [index](../adr/README.md)). It addresses risk R15 (data loss on Docker rebuild, recreate or upgrade), rated Critical.

Related: [`docker.md`](docker.md), [`backups.md`](backups.md), [`releases.md`](releases.md), [`ci.md`](ci.md#4-rebuild-survival-e2e).

Evidence tags: **[V]** verified, **[S]** secondary source, **[I]** inference or added detail.

## 1. Principle

- **Images and containers are disposable and hold no state.** Rebuilding, recreating, pulling or upgrading any image must never touch data.
- **All state lives under a single data root on the host:**
  - a **bind mount** at `./data/` by default, with a configurable path
  - **no named volumes**
- **Why bind mounts:** they survive `docker compose down -v`, and they are visible and easy to back up.
- **Read-only containers:** every service runs `read_only: true` with `tmpfs` for `/tmp`, so writes outside the data root fail loudly in dev and CI.

## 2. State table

From PLAN §14, with the owning service added [I].

| State | Location | Writer [I] | Survives rebuild/recreate | Backed up | If lost |
|---|---|---|---|---|---|
| Content, users, settings, change requests, audit | `data/postgres/` | `postgres` | yes | nightly data snapshot + pre-upgrade backup ([backups §7](backups.md#7-format-and-trust-boundaries)) | restore from backup |
| **User uploads** (originals) | `data/uploads/originals/` (content-addressed, or S3) | `cms` | yes | nightly, into `data/backups/store/` (+ restic off-host) | restore from backup |
| Unmodified uploads (only with `media.keep_unmodified`) | `data/uploads/sources/` (0700, never served) | `cms` | yes | nightly, with uploads | the cleaned original remains; the EXIF-bearing source is lost |
| Files sent with form submissions (personal data, E16c-06) | `data/uploads/forms/<submission>/` (0700; downloaded by editors, never served publicly) | `cms` | yes | nightly, with uploads | the submissions keep their values; the files are gone |
| Image variants | `data/uploads/variants/<sha[0..2]>/<sha>/` | `cms` | yes | no | regenerated on demand ([`media.md`](media.md#2-variants-and-srcset-e05-03)) |
| **AI and visual changes** (site Git repo, incl. committed history) | `data/site/` | `builder` | yes | nightly mirror of every ref (+ restic off-host) + optional auto-push to a remote | restore from backup or remote |
| **In-progress change requests** (worktrees + agent run state) | `data/site/.worktrees/` + `change_requests`/`agent_runs` tables | `builder` | yes; the builder resumes interrupted runs on start | yes (with repo/DB) | the change request is marked interrupted; the user can resume or discard |
| Visual-editor drafts | DB + draft commits on `drafts/<user>` branches (never only in browser storage) | `cms` (DB), `builder` (commits) [I] | yes | yes | — |
| Releases (immutable artifacts) | `data/releases/<sha>/` | `builder` [I] | yes | yes | can be rebuilt from the repo at that commit |
| Compiled `.cwasm` cache | `data/cache/cwasm/` (host-only, HMAC) | `cms` | yes | no | recompiled from `.wasm` |
| Crate mirror, `target/` build cache | `data/cache/{crates,target}/` | `sandbox` / mirror | yes | no | refetched or rebuilt (slower, no data loss) |
| Secrets + master key | `data/secrets/` (0600) | `cms` | yes | **separate** key backup, forced in the install wizard. As built: only per-host HMAC keys live here, regenerated on demand ([backups §5](backups.md#5-keys-and-secrets)) | the master key is unrecoverable by design; re-enter provider/SMTP secrets |
| Backups | `data/backups/` + optional off-host target (S3/SFTP) | `cms` | yes | — | — |
| Sandbox / preview DBs | ephemeral | `sandbox` | not needed | no | recreated |

## 3. Data-root layout

The tree below is [I] where it goes beyond the paths named in PLAN §14 and §9. **As built (E09d-01):** `crates/cms-core/src/data_root.rs` creates `uploads/{originals,variants,sources,.incoming,forms}`, `releases/`, `cache/{cwasm,crates,target}`, `secrets/` (0700), `backups/` (0700) and `imports/` (0700, WordPress import staging) on every start. The env var is `CMS_DATA_DIR`. `postgres/` belongs to the Postgres container. Markers are as described in §4.1: there is no root marker and no marker in `postgres/`.

```
data/                              # bind mount; path configurable (CMS_DATA_ROOT)
├── .install_id                    # [I] root marker, optional
├── postgres/                      # PGDATA - owned 999:999
│   └── .install_id                # [I] placed beside PGDATA content, see note
├── uploads/
│   ├── .install_id
│   ├── .incoming/                 # temp files; fsync + rename into originals/
│   ├── originals/<hash-prefix>/<sha256>.<ext>   # content-addressed, cleaned (EXIF stripped)
│   ├── sources/<hash-prefix>/<sha256>.<ext>     # 0700; as uploaded, only with media.keep_unmodified
│   ├── forms/<submission>/<field>             # 0700; files sent with form submissions
│   └── variants/<hash-prefix>/<sha256>/<w>.<ext> # derived; safe to delete
├── site/                          # the site Git repo (PLAN §9)
│   ├── .install_id                # [I] inside .git/ or .cms/, so it is not committed
│   ├── .git/
│   ├── .worktrees/cr-<id>/        # in-progress change requests
│   ├── site.toml, Cargo.toml, AGENTS.md
│   ├── schemas/ modules/ themes/ crates/site-types/ docs/adr/
│   └── .cms/{registry.json, manifest.json, lock}
├── releases/
│   └── <sha>/{modules/*.wasm, theme/, registry.json, migrations.lock, manifest.sig}
├── cache/
│   ├── cwasm/                     # host-only, HMAC'd; never mounted into sandbox
│   ├── crates/                    # allow-listed crate mirror
│   └── target/                    # warm per-site build cache
├── secrets/                       # 0700 dir, 0600 files
│   └── master.key                 # [I] filename
├── backups/                       # as built (E10-11, docs/ops/backups.md §7)
│   ├── <UTC time>-<kind>/         # manifest.json, db/<table>.copy, site.git/
│   ├── store/                     # shared blobs: uploads/{originals,sources}/, releases/<sha>/
│   └── exports/<time>-export.zip  # `cms export` bundles
└── proxy/                         # [I] Caddy certs, if proxy is used
```

**Notes on markers [I]:**

- The plan puts an `install_id` marker in each of `data/postgres`, `data/site` and `data/uploads`. Postgres refuses to `initdb` into a non-empty directory, so the Postgres marker should be the DB-side row **plus** a file at `data/postgres/.install_id` created *after* `initdb`. Alternatively, mount PGDATA at `data/postgres/pgdata/`.
- The repo marker should live where it won't be committed or pushed to a remote, such as `.git/cms-install-id`.

## 4. Safety interlocks

### 4.1 Install identity check

- **As built (E09d-03, `crates/cms-core/src/install.rs`):**
  - **The ID.** The first `cms` command on an empty data root and an empty database records an `install_id` (UUIDv7). It goes in the `install` settings row, which also lists the marked stores, and in `data/uploads/.install_id`.
  - **The site repo.** `cms init` creates the repo and adds `data/site/.git/cms-install-id`. The marker sits inside `.git/`, so it is never committed or pushed.
  - **No marker in `data/postgres`.** Postgres won't `initdb` into a non-empty directory, so the DB row stands for that store.
  - **Pre-interlock data is adopted.** A populated database with no markers anywhere (a content-slice install) gets a new ID, with a warning. An empty database next to unmarked uploads or a populated repo still refuses.
  - **An empty `site/` is ignored.** Compose creates the directory before `cms init` runs, so an empty `site/` doesn't count as a store. Neither do two things other services put there before the repo exists: the empty `.worktrees/` that Docker creates for the sandbox's bind mount, and builder bookkeeping under `.git/wordrust/` in a `.git` with no `HEAD` (`site_repo::is_blank`; found by the compose rebuild-survival run, 2026-10-17).
  - **Tests.** The decision is a pure function with a full matrix of unit tests. `crates/cms/tests/init.rs` drives the real binary through these cases: empty DB next to data, mismatched IDs, recreated uploads, a clean root, an empty site dir, adoption, and the mount check.
- **On every start**, `cms` **refuses to run the setup wizard or initialise** if any of these is true:
  - one store is empty while another is populated (e.g. a fresh DB volume next to an existing repo)
  - the IDs don't match
  - the data root isn't a mount. Enforced when `CMS_REQUIRE_MOUNT=1`, which the image sets. Native dev runs don't require a mount.
- It exits non-zero with a message naming the mismatched store and pointing to the restore runbook (§7.4) [I].
- This prevents the classic "rebuild created a fresh install on top of my data" accident.
- **The only bypass** is an explicit restore or import (`cms import`, `cms backup restore` [I]), which rewrites the markers consistently.
- **The install wizard (E07-09, as built 2026-10-16, [`crates/cms-core/src/wizard.rs`](../../crates/cms-core/src/wizard.rs)).** The interlock runs before the server answers anything, so the wizard only ever sees one consistent install. On top of that, it runs only when the install is **empty**: no accounts, no routes (content), no media, and no earlier completed wizard (`install.wizard` setting). Otherwise `GET /api/v1/install` reports `populated` (with the counts) or `installed`, the admin shows why, and every wizard endpoint answers 409; nothing is written. A site whose first admin came from `cms user create` is "populated" for the wizard. When `cms serve` starts on a fresh install it writes a one-time **setup code** to `data/secrets/install.token` (0600, deleted when the wizard finishes) and logs it; the wizard asks for it, so a stranger who reaches a freshly started server can't claim it. No request creates the code. It is written atomically (a synced private temp file hard-linked into place, so concurrent writers agree and readers never see a partial file), and the check fails closed: a missing, empty or malformed file or answer never matches (503 `setup_code_unavailable` when the file is bad; delete it and restart). Completing is claimed atomically (one `INSERT … ON CONFLICT DO NOTHING`), so two browsers can't both finish.

### 4.1.1 Master key and the key backup (E07-08, E07-09)

- `data/secrets/master.key` (32 random bytes, 0600, created on first use) seals write-only settings such as module secrets: ChaCha20 with a random nonce, then HMAC-SHA256 over the setting name, nonce and ciphertext (separate derived keys), stored as `{"sealed": "wrs1.…"}` in the `settings` table ([`crates/cms-core/src/secrets.rs`](../../crates/cms-core/src/secrets.rs)). The API only says whether a secret is set; modules don't read secrets through `settings.get`.
- The key exists only on the server. The install wizard's **Key backup** step shows it once as `wrk1-<base64url>` (with a download) and its fingerprint (`xxxx-xxxx-xxxx-xxxx`, not secret). The wizard can't finish until the admin ticks that they saved it, and the server checks the fingerprint the browser sends against the key on disk.
- [I] Restores must bring `data/secrets/` back (or the saved key, written to `data/secrets/master.key` with mode 0600). Without it, sealed settings can't be opened and must be entered again; nothing else depends on it. `release.key` and `approval.key` are regenerated if lost (existing release signatures and unexpired tokens stop verifying).
- **The only bypass** is an explicit restore or import (`cms import`, `cms backup restore`), which rewrites the markers consistently. As built (E09c-02): both refuse unless the database, uploads, site directory and releases are empty, then write one install ID into every store (`install::record_restored`).

### 4.2 Pre-flight backups

- `cms upgrade` and `cms rebuild` take an automatic `pg_dump` and a repo bundle **before** pulling or recreating anything.
- If the dump fails, the command aborts [I].
- **As built (E09d-06):** the `cms` container can't rebuild or upgrade itself, so these are the host script `deploy/wordrust rebuild` and `deploy/wordrust upgrade`. Each first runs `cms backup create --kind preflight --reason <rebuild|upgrade>` in a one-off `cms` container (a timestamped backup `data/backups/<UTC time>-preflight/`: the database's rows, a mirror of every site ref, new uploads into the store) and stops with "nothing was changed" if it fails; only then `build --no-cache` + `up -d --force-recreate`, or `pull` + `up -d`. Tested with a stand-in for `docker compose` (`crates/cms/tests/ops_cli.rs`): the backup comes before any compose action, and a backup that can't be written stops the upgrade before `pull` [V]. The snapshot format is data-only rather than `pg_dump` ([backups §7](backups.md#7-format-and-trust-boundaries)).

### 4.3 Postgres major upgrades

- The Postgres major version is **pinned** in compose.
- A major change goes through `cms upgrade --postgres`: **dump → new major → restore → verify**. It never just swaps the image.
- Swapping the image tag by hand makes Postgres refuse to start on the old data directory. The docs say to roll back the tag and use the command [I].
- **Verify** = row counts per table match the dump, the install ID matches, and `cms backup verify` passes [I].
- **As built (E09d-07):** `cms upgrade --postgres --target <url>`: a pre-flight backup, loaded into the new (empty) database on the new major by our own schema code, then every table's row count and checksum compared with the source (the install ID is part of `settings`). It refuses a populated target, an older major, or the source itself, and never touches the source. Runbook §7.6. Tested from PostgreSQL 16 to 17 with a throwaway 16 cluster (`ops_cli.rs`, when an older PostgreSQL is installed) [V]; the 17 → 18 CI job is `.github/workflows/nightly.yml` [I: not run yet].

### 4.4 Atomic uploads and the integrity job

Uploads are written in this order:

1. Write to a temp file in `data/uploads/.incoming/`.
2. `fsync`.
3. `rename` into `originals/`.
4. Commit the DB row.

- A crash before step 4 leaves an orphan file, never a DB row that points at nothing.
- A **nightly integrity job** reconciles DB rows against files and reports orphans or missing files. It reports only and never deletes [I].
- It also cleans `.incoming/` files older than 24 h [I].
- **As built (E09d-05, M1):** `media::integrity` runs as the core job `core.media.integrity` nightly at 03:17 UTC, or on demand (`POST /api/v1/media/integrity`, admins). Reports go to `media_integrity_reports` and the log. A fault-injection test (a DB trigger fails the row insert after the file write) shows no row pointing at a missing file, the orphan in the report, and a retry adopting the file. Details: [`media.md` §6](media.md#6-integrity-job-e09d-05).

### 4.5 Builder resume

- On start, the builder scans `change_requests` and `agent_runs` for runs that were in progress, and checks that each one's worktree in `data/site/.worktrees/` still exists.
- A run with an intact worktree is marked **interrupted**. The user can **resume** or **discard** it.
- The rebuild-survival e2e asserts that this works (§8).

### 4.6 Drafts

- Visual-editor drafts are stored in the DB and as draft commits on `drafts/<user>` branches. They are **never only in browser storage**.

### 4.7 Fixed UIDs/GIDs

- All images use fixed UIDs/GIDs, so file ownership stays valid across rebuilds ([`docker.md`](docker.md#fixed-uids-and-gids)).

### 4.8 Dev mode

- Dev mode follows the same rules. Source is bind-mounted separately from `./data/`.

## 5. Destructive-commands policy

- **The only thing that destroys data is deleting `./data/`.** Docs and `cms` both say so.
- `docker compose down -v`, `build --no-cache`, `--force-recreate`, `pull` and image upgrades are all safe by construction, and the rebuild-survival e2e proves it.
- **`cms reset`** requires typing the site name and takes a final backup first.
  - **As built (E09d-08):** `cms reset` (or `deploy/wordrust reset`) explains what it deletes, then asks for the site's name (its title; `--confirm <name>` for scripts). A wrong name changes nothing. Then a `reset` backup is taken, and if that fails nothing is touched. It then empties the database, uploads (originals, sources, variants), the site repo, release artifacts and the `.cwasm` cache, and keeps `data/backups/` and the host keys. `cms backup restore <that backup>` undoes it. Tested through the binary (`ops_cli.rs`) [V].
- **Physical column cleanup** (the destructive half of expand-only migrations) is an admin action:
  - allowed only when no release in the rollback window references the field
  - takes a snapshot first
  - needs a human with step-up (§10.7)
- **Backup restore** is "always human + step-up" (§10.7). The agent and MCP can never trigger it.

## 6. What the agent and MCP can touch

- The agent writes only inside its worktree.
- MCP writes go through commands into the DB.
- Neither can run `cms reset`, a restore, physical cleanup or a Postgres upgrade (§10.7, C11).

## 7. Runbooks

The commands are those named in the plan (`cms upgrade`, `cms rebuild`, `cms upgrade --postgres`, `cms backup verify`, `cms export`, `cms import`, `cms reset`). Flags and sub-commands beyond those are [I].

### 7.1 Rebuild (same host, same version)

**Use when:** rebuilding images after a local change, recovering from a broken container, or doing a routine `--force-recreate`.

1. `deploy/wordrust rebuild` (on the host). It:
   1. takes the pre-flight backup into `data/backups/` and stops if that fails
   2. runs `docker compose build --no-cache` for local images
   3. runs `docker compose up -d --force-recreate`
2. On start, `cms` runs the **install-ID check**. If it refuses, **stop**. Don't delete anything. Go to §7.4.
3. The deployer runs **crash recovery**: it resumes or rolls back any half-applied release, then loads the release pointer.
4. The builder resumes or flags interrupted change requests.
5. Verify:
   - `cms health` [I] is green
   - the active release id is unchanged
   - the Developer → Changes page shows interrupted change requests as resumable

Doing it by hand (`docker compose down && docker compose up -d`) is also safe. You just don't get the pre-flight backup.

### 7.2 Upgrade (core version)

1. `cms upgrade --check` [I]: shows the target version and its release notes. (Not built; the admin's update notice, E07-11, shows it.)
2. `deploy/wordrust upgrade` (on the host). As built it takes the pre-flight backup (stopping if it fails), then `pull` + `up -d`; the steps below marked as plan aren't built yet. The plan:
   1. runs the **site's tests against the new core in the sandbox**
   2. takes a `pg_dump` (+ repo bundle)
   3. pulls the **signed** image
   4. runs core migrations (expand-only per minor)
   5. does a rolling restart with health checks
   6. **reverts automatically** on failure
3. If the new core drops the previous WIT major, modules on the old contract must be rebuilt first. `cms upgrade` should block with a list [I] (ADR-012 supports current + previous major).
4. **Postgres major:** a separate step, `cms upgrade --postgres` (§7.6). Never combine it with a core upgrade [I].

### 7.3 Move to a new host

1. On the old host: `deploy/wordrust export` (`cms export`) → `data/backups/exports/<time>-export.zip`: the database's rows, the site repo with every ref, uploads and the release artifacts in the rollback window ([backups §6](backups.md#6-export-and-import-portability)).
2. Copy the bundle and the deployment's `.env` (provider and SMTP credentials live there, not in the bundle) to the new host.
3. On the new host: install Docker, put the compose file in place, and leave the data root **empty** (don't run `site-init`). `docker compose up -d postgres` is enough; a `cms` that already started and migrated an empty database is fine too.
4. Put the bundle under `data/imports/`, then `deploy/wordrust import /data/imports/<bundle>.zip --same-site` (the `ops` service, as root, so it can hand the restored files to the fixed UIDs). It refuses a populated root, checks every file against the manifest, loads the database into a schema our code builds, places uploads, recreates the site repo, re-seals the release artifacts with the new host's key, and writes consistent install-ID markers. Without `--same-site` the copy gets a new install ID (staging).
5. Start the stack. The active release loads from the re-sealed artifact; `.cwasm` is recompiled and variants regenerate on demand. Everyone signs in again; re-issue MCP tokens.
6. Verify (§7.5), then switch DNS. Keep the old host read-only until the new one is verified [I].

**Alternative:** stop the stack, `rsync -aHAX` the whole `data/` directory, start on the new host. The install IDs match, so the interlock passes. Postgres versions must be identical.

### 7.4 Restore from backup

**Use when:** data is corrupted or deleted, or the install-ID interlock refused to start.

1. **Stop writing.** `docker compose stop cms builder`.
2. Identify the restore point: `cms backup list` [I] shows local and off-host snapshots (pg dumps, restic snapshots, repo bundles).
3. Check it: `cms backup verify <snapshot>`.
4. Restore. This is human + step-up only (an operator command). The stores must be empty: after data loss they are; otherwise move the damaged data root aside first (or `cms reset`, which keeps `data/backups/`). Then `deploy/wordrust restore <id>` (`cms backup restore <id|dir>`). It restores:
   - the database (rows loaded into a schema our code builds)
   - uploads and release artifacts from the store, the site repo from the backup's mirror (or from restic first, after a host loss: restore the backup directory and `store/` side by side, then point the command at the directory)
   - consistent install-ID markers, keeping the backup's install ID
5. Secrets: if `data/secrets/` was lost, restore the master key from its separate backup. If the key is gone too, the secrets are unrecoverable by design. Re-enter provider and SMTP credentials. Nothing else is lost.
6. Start. The deployer loads the release pointer from the restored DB. If that release's artifact is missing, it is rebuilt from the repo at that commit [I].
7. Verify (§7.5). Run the integrity job manually to reconcile uploads against rows.

### 7.5 Verification checklist (after any runbook)

- [ ] `cms` starts with no interlock refusal.
- [ ] The active release id matches the expected one.
- [ ] Spot-check content counts per type against the pre-change numbers.
- [ ] The upload integrity job reports 0 missing files.
- [ ] `git log` in `data/site` shows the expected head.
- [ ] Drafts are present.
- [ ] Change requests that were in flight show as resumable.

### 7.6 Postgres major upgrade

1. Stop writers: `docker compose stop cms builder`.
2. Start the new major next to the old one, with its own **empty** data directory, e.g. a service `postgres-next` with `image: postgres:18-bookworm` and `${DATA_ROOT}/postgres-18:/var/lib/postgresql/data`, and create the database (`POSTGRES_DB=wordrust`).
3. `docker compose run --rm cms upgrade --postgres --target postgres://cms:…@postgres-next:5432/wordrust`. It takes a pre-flight backup, loads it into the target, and verifies every table's count and checksum. Any mismatch (e.g. something wrote to the source meanwhile) fails it; drop and recreate the target and run it again.
4. Switch: stop both, move `data/postgres` to `data/postgres-17.old` and `data/postgres-18` to `data/postgres`, change the pinned image in `compose.yml` to the new major, remove `postgres-next`, start the stack. The install ID moved with the data, so the interlock passes.
5. Verify (§7.5). Keep `postgres-17.old` until the site checks out; going back is the reverse move.

## 8. Rebuild-survival e2e (release gate)

**Required. It runs on every core PR** (PLAN §14 "Our CI"). It is part of the M0.5 definition of done. ADR-013 makes it a release gate.

1. Install the site.
2. Create content and upload media.
3. Deploy an AI change (recorded LLM).
4. Start a second AI change and leave it mid-flight.
5. Save a visual-editor draft.
6. Run `docker compose build --no-cache` + `up -d --force-recreate`, then `down` + `up`, then `down -v` + `up`.
7. After **each** cycle [I], assert that everything is intact:
   - content
   - files byte-identical (sha256 of every original)
   - Git history (same HEAD and same commit list)
   - the release pointer
   - the draft
   - the in-flight change request is resumable
8. **Separately**, assert that starting with an empty DB next to a populated repo **refuses** to initialise.

**Additional negative cases** proposed for the same suite [I]:

- mismatched IDs between `uploads` and `site`
- a data root that isn't a mount
- a write outside the data root, which must fail because of the read-only rootfs

CI detail: [`ci.md`](ci.md#4-rebuild-survival-e2e).

### 8.1 How to run it

**As built (E09d-09)**, the e2e has two layers. Both print a `PASS [phase] …` or `FAIL [phase] …` line per assertion and use a throwaway data root, never `./data`.

| | Docker layer | Process layer |
|---|---|---|
| What | `scripts/rebuild-survival.sh` | `crates/cms/tests/rebuild_survival.rs` |
| Runs | the real compose file, lite + AI profiles | the real `cms serve` and `builder serve` binaries |
| Restarts | `build --no-cache` + `up -d --force-recreate`, `down` + `up`, `down -v` + `up` | SIGKILL of both processes, then SIGTERM, each followed by a fresh start |
| Sandbox | the `sandbox` container | `local-unsafe-dev` (no isolation) |
| Lost DB | moves `data/postgres` away, starts an empty Postgres | drops and recreates the database |
| CI | job `rebuild-survival (compose)` | job `rust` (`cargo test --workspace`) |

**Shared steps:**

1. Install: `cms init`, then the example events module committed to `main` as the owner would. These are the same files as `crates/builder/tests/common::site_with_events`, so the recorded LLM sees the same repository.
2. Content (a post, a page) and media (a PNG and a 200 KB PDF) over HTTP.
3. An AI change from the recorded LLM (`fixtures/llm/event-change.jsonl`, `CMS_LLM_PROVIDER=fixture`; no provider is ever called). The plan is approved, then the change request is approved over HTTP with step-up and deployed. An event is then created in the new module's type.
4. Step 5 of §8, a draft: a draft post in the database, and a visual-editor draft saved through `PUT /api/v1/editor/draft`, which the builder commits to `drafts/<user id>` in the site repo (E16a-08). The step waits for that commit.
5. Step 4 of §8, a second change request. The builder is killed while its checks gate runs (status `checks`), so the run is left mid-flight.
6. After each restart, these must hold:
   - Content rows are identical (count and md5 of every `obj_*` table and of `theme_drafts`, `media`, `revisions`, `routes`, `taxonomies`, `terms` and `term_assignments`).
   - Every upload original has the same sha256, on disk and served over HTTP.
   - The site's refs, `main` HEAD and full commit list are unchanged.
   - The active release in the DB is unchanged, the new `cms` has loaded it, and its module gives the same answer to `events.attendees@1`.
   - The draft post, the editor draft (`GET /api/v1/editor`) and its `drafts/<user id>` commit are present.
   - The in-flight change request is `interrupted`, with `interrupted_from` set, and its worktree is kept.
   - Docker layer only: owner, group and mode of the data root's top two levels are unchanged (E09d-02).
7. `POST /change-requests/{id}/resume` takes the interrupted change request to `ready` in the same worktree, and `main` doesn't move.
8. With an empty database next to the populated data root, `cms serve` and `cms init` both exit non-zero with "refusing to start", and no `install` row is written. The Docker layer then puts the original database back and checks that it serves the same release.

**Process layer:** needs Postgres and the Rust toolchain. The database comes from `CMS_TEST_DATABASE_URL`, else the local socket as `$USER`. It creates and drops `wordrust_cms_test_rebuild_survival` and `…_preview`. It builds `builder` and `test-host` first (a no-op after `cargo test --workspace`), and the gate compiles the events module several times, so it takes a few minutes. The crates for those offline builds must already be in the cargo cache (`cargo fetch --manifest-path examples/Cargo.toml`).

```sh
cargo test -p cms --test rebuild_survival -- --nocapture
```

**Docker layer:** needs Linux with Docker and Compose v2, `curl`, `jq`, `git`, and root or passwordless sudo (the data root holds files owned by the containers' fixed UIDs). It builds all three images twice, once with `--no-cache`, so it is slow. It runs as its own compose project (`wordrust-rs-<pid>`) on port `RS_PORT` (default 18080), with a temp `DATA_ROOT`. A generated override file mounts the fixture into the builder and sets `CMS_LLM_FIXTURE`; `compose.yml` itself is unchanged. Set `RS_KEEP=1` to keep the stack and data root after a failure.

```sh
scripts/rebuild-survival.sh
```

**Status:** the process layer passes locally [V]. The Docker layer is written but has not run yet: Docker wasn't available where it was written [I]. It runs in CI on every PR. Making the CI job a required check is a repository setting.
