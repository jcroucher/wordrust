# Backups

Source: PLAN §14 "Backups", "Portability" and the state table, §11 "Data", §6.3, §10.7, ADR-011, ADR-013 ([index](../adr/README.md)).

Related: [`persistence.md`](persistence.md) (state table and restore runbook), [`ci.md`](ci.md).

Evidence tags: **[V]** verified, **[S]** secondary source, **[I]** inference or added detail.

**As built (M1, 2026-10-16):** E09c-01/02, E09d-06/07/08 and E10-11 are implemented in `cms_core::ops` and the `cms` CLI. §7 describes the format and the trust boundaries; the sections before it say where each plan item landed.

## 1. What gets backed up, when, and where

| What | How (as built) | When | Where |
|---|---|---|---|
| Postgres (content, users, settings, change requests, audit, release pointer) | each table's rows as `COPY` text, one REPEATABLE READ transaction (§7.1) | **nightly** (02:47 UTC); **before `deploy/wordrust upgrade` / `rebuild`**; before `cms reset`; before `cms upgrade --postgres`; on demand | `data/backups/<id>/db/` |
| Uploads (originals, and kept unmodified sources) | copied into a shared content-addressed store; each night copies only new files | with every backup | `data/backups/store/uploads/` |
| Site Git repo (every ref: `main`, `drafts/*`, `cr/*`, tags) | a bare mirror (git2 local fetch) | with every backup | `data/backups/<id>/site.git/` |
| Releases in the rollback window | copied into the store, unsigned (re-sealed on restore) | with every backup | `data/backups/store/releases/` |
| Off-host | **restic**, of the backup and the store, when `CMS_BACKUP_RESTIC_REPOSITORY` is set | after each nightly backup | S3/SFTP/any restic repository |
| Host keys (`data/secrets/*.key`) | **not backed up**: per-host HMAC keys, regenerated on demand (§5) | — | — |

**Not backed up** (regenerable): image variants, the `.cwasm` cache, the crate mirror and `target/`, sandbox and preview DBs.

**Snapshot before physical cleanup.** Dropping a deprecated column (§6.3) always takes a snapshot first (E10-10, M2).

## 2. Off-host targets

- **As built:** `CMS_BACKUP_RESTIC_REPOSITORY` (any restic repository: `s3:…`, `sftp:…`, a path) turns it on. The password file is `CMS_BACKUP_RESTIC_PASSWORD_FILE`, default `data/secrets/restic.password`; keep a copy with the key backup, or an off-host backup can't be opened after a total host loss. The binary is `restic` on `PATH` (in the `cms` image) or `CMS_RESTIC_BIN`.
- After each nightly backup: `restic cat config` (and `restic init` the first time), `restic backup --tag wordrust --tag nightly <backup> <store>`, then `restic forget --tag wordrust --prune --keep-daily 7 --keep-weekly 4 --keep-monthly 6`. A failure fails the nightly job (it retries, then dead-letters).
- **Verified:** the call sequence, with a stand-in binary (`tests/ops.rs`) [V]. **Not verified:** against a real restic and a real S3/SFTP target [I].
- **Network:** traffic to the target goes through `egress` with the target allow-listed once `egress` exists (M2) [I].
- **Recommendation:** local backups alone don't survive disk or host loss. The admin's Health page should warn when no off-host target is configured [I] (not built).
- **Optional Git auto-push** gives a second, independent copy of the AI and visual changes (ADR-011, E09c-03, M2): `main` is pushed after each release ([git-remote.md](git-remote.md)). Local remotes only until the HTTPS/SSH transport decision on E09c-03.

## 3. Schedule, retention and verification

- **Nightly:** the core job `core.backup.nightly` runs at 02:47 UTC (before the media integrity job at 03:17 and the trash purge at 03:30). Off with `CMS_BACKUP_NIGHTLY=off` or the setting `backups.nightly = false`. It backs up, applies retention, copies off-host, and records `backup.created` in the audit log.
- **Retention** (`cms backup prune`, and after every nightly run): nightly backups keep 7 daily, 4 weekly (ISO weeks) and 6 monthly; the last 5 pre-flight backups; manual and reset backups are never pruned. Store blobs no remaining backup references are deleted.
- **`cms backup verify [<id>|latest|<dir>|<bundle.zip>]`** checks without touching the site:
  - the manifest, and the SHA-256 of every file and blob (a bundle is unpacked and checked entry by entry);
  - the site mirror: its refs match the manifest and every commit (and tree) reads;
  - the install ID (this install or another);
  - a load into a **scratch database** (`<db>_verify_<random>` on the same server, created and owned by the configured user, dropped afterwards; or `--scratch-url` with an empty database): the schema is built by our code and the rows loaded (§7.1); every table's row count must match. Needs `CREATEDB` for the default scratch database.
  - It fails (exit 1, `FAIL` lines) on a corrupted blob, a changed or missing table file, unknown tables or columns, or rows that don't load.
- **CI restore drill (DoD 1.11):** `crates/cms/tests/ops_cli.rs` `restore_drill`, part of the `rust` job: seed a site (`cms init`, an admin, the WordPress fixture with media), `cms backup create`, `cms backup verify`, copy the backup and the store "off-host", show that a corrupted copy fails verification, delete the data root and the database, `cms backup restore` the off-host copy into the empty root, then check every table (count and checksum), every original's SHA-256, the site's refs and the install ID, and that `cms migrate` passes the interlock [V locally].
- **User-side drill [I]:** an admin "test restore" button that runs verify on the latest backup (not built).

## 4. Restoring

- **Restore is "always human + step-up"** (§10.7). It's an operator command (`cms backup restore`, `cms import`); the agent and MCP have no route to it.
- **Step by step:** [`persistence.md` §7.4](persistence.md#74-restore-from-backup).
- **Code vs data.** Rolling back a release never restores data (PLAN §13 banner). A restore is the only way to roll data back.

## 5. Keys and secrets

- **What's in `data/secrets/` today:** only per-host HMAC keys, each created on first use: `release.key` (artifact seals), `approval.key` (approval tokens), `cwasm.key` (the `.cwasm` cache), `media.key` (signed private-media URLs), `preview.key` and `content-preview.key` (preview links), `forms.key`. Losing one only invalidates what it signed: outstanding approval tokens, preview links, signed media URLs; the `.cwasm` cache recompiles; release artifacts are re-sealed on restore.
- **Provider and SMTP credentials** are environment variables (`CMS_LLM_API_KEY`, `CMS_SMTP_PASSWORD`, …), not in the data root or the database, so neither backups nor exports carry them. Keep them with the deployment's `.env`.
- **The envelope-encrypted secrets table and master key** described in PLAN §11 don't exist yet. When they do, the master key gets the separate, wizard-forced key backup, and `cms export --with-secrets` (still encrypted) becomes meaningful. Until then the card's `--with-secrets` flag isn't implemented: there is nothing to carry that wouldn't be regenerated.
- **Restic's password** is the one secret to keep off-host (§2).

## 6. Export and import (portability)

- **`cms export [--out file.zip]`** (E09c-01) writes one zip (default `data/backups/exports/<time>-export.zip`): the manifest, `db/<table>.copy` for every table, the site mirror (`site.git/`), upload originals and kept sources, and the release artifacts in the rollback window. Entries are stored uncompressed (media and git packs are compressed already). Every file's SHA-256 is in the manifest; the zip appears complete or not at all.
- **What an export leaves out, and why:**

  | Left out | Why | After import |
  |---|---|---|
  | `sessions` (rows) | sign-in state: hashes of cookie tokens | everyone signs in again |
  | `account_tokens` | password-reset, verification and invitation links | request new ones |
  | `mcp_tokens` | personal access tokens (hashes) | re-issue PATs for AI clients |
  | `oauth_codes`, `oauth_access_tokens`, `oauth_refresh_tokens`, `oauth_barriers` | OAuth grants (hashes) and the barriers that guard them; registered clients (`oauth_clients`) do travel | OAuth clients sign in again |
  | `approvals` | single-use approval nonces, signed with a host key that doesn't travel | approve again |
  | `emails` (the delivery log) | captured mail holds rendered bodies with live links; queued mail would be sent again from the new host | queued `core.email.send` jobs are dropped |
  | `data/secrets/` | per-host keys (§5) | regenerated; release artifacts re-sealed |
  | image variants, `.cwasm`, build caches | regenerable | regenerated on demand |

  Everything else travels: content and every revision, autosaves, routes and redirects (rules too), menus and locations, terms, media rows, settings (including the variants and `keep_unmodified` policy), users with their password hashes and roles, change requests and agent runs, audit log, import maps, releases and migration runs, domain changes. A test exports a seeded site and greps the bundle for the raw PAT, session cookie, reset-link token, their hashes and every key file: none is present [V].
- **`cms import <bundle.zip> [--same-site]`** (E09c-02) restores into an **empty** data root and database: it refuses if the database holds data (a database a fresh `cms` start only migrated counts as empty), or uploads, the site directory or a release artifact exists; nothing is changed. The bundle is unpacked into `data/imports/` and every entry checked against the manifest (paths are validated first: no `..`, absolute paths or symlinks; release commits must be 40 hex characters). The site gets a **new install ID** unless `--same-site` (moving the same site). Then the database is loaded (§7.1), uploads placed, the site repo recreated with every ref, release artifacts checked against the hash the restored database approved and re-sealed with this host's key, install-ID markers written in every store (the sanctioned interlock bypass), and this core's migrations run. On any error everything it wrote is removed again, so a retry isn't refused.
- **Core compatibility:** a bundle from an older core loads (the schema is built at its migration level, then migrated forward); one from a newer core is refused.
- **Uses:** moving hosts ([`persistence.md` §7.3](persistence.md#73-move-to-a-new-host)), cloning to staging, and leaving the platform (the data files are plain `COPY` text, the repo a normal Git repository).
- **M1 definition of done 1.9:** `crates/cms-core/tests/ops.rs` `export_then_import_reproduces_the_site` (every table row for row, uploads byte for byte, refs, the active release loads, the same URLs give the same bytes) [V]; `e2e/tests/ops/export-import.spec.ts` (`ops/export-import.spec`) against two real `cms serve` processes.

## 7. Format and trust boundaries

### 7.1 One snapshot format, data only

Backups, pre-flight backups, export bundles and the Postgres upgrade all use one snapshot format (`cms_core::ops::snapshot`): `manifest.json`, `db/<table>.copy`, `site.git/`, and blobs (inline in a bundle, in the store for backups).

- **Export** reads every table with `COPY "<table>" ("<columns>") TO STDOUT` (text format, UTC, ISO dates) inside one `REPEATABLE READ READ ONLY` transaction, together with the row counts, sequence values and the applied object-type schemas (`object_types`). Generated columns (the search `tsvector`) are left out and recomputed. `core_migrations` and `object_types` aren't exported as rows: they're rebuilt.
- **Restore never runs SQL from a snapshot.** It builds the schema with our own code: the core migrations up to the snapshot's level, and the object types' tables from their schemas after **the same validation as a release's schema files** (`cms_schema::load::load_values`: JSON Schema plus the loader's checks). Then, in one transaction: every table and column the manifest names must exist in our catalog (an unknown table or column, or a derived table, refuses the restore); foreign keys are dropped, each file is streamed into `COPY public."<table>" ("<col>", …) FROM STDIN` with names from our catalog, the loaded row count must match the manifest, the foreign keys are re-added from our own catalog (which re-checks every row), and sequences are set with `setval` from integer values. Rows travel over the COPY protocol, where they are data and can't execute.
- **No `pg_dump`/`pg_restore`.** The format doesn't depend on the client tools' version, which also makes it the Postgres major-upgrade path (§7.3). The `cms` image needs no Postgres client.
- **Why not `pg_dump` (a deviation from the cards' wording, decided 2026-10-16 after a security review):** a custom-format dump is SQL that `pg_restore` executes as the connecting role. Validating that SQL (TOC allowlists, statement scanners, restricted roles) is a parser arms race; reviews kept finding gaps. Loading rows into a schema we build ourselves removes the question.

### 7.2 Trust boundaries

- **Bundles and backups from elsewhere are untrusted input.** What an attacker-controlled snapshot can do: put arbitrary **data** into the tables our schema has (subject to our constraints and foreign keys), including users with password hashes it chose and admin roles, content, settings and release rows; put files into `uploads/` and a Git history into `site/`. It can't run SQL, create functions, triggers, roles or extensions, write outside the data root, or make a release artifact deployable unless the restored data approved exactly that artifact's hash (and a release still runs only as a sandboxed Wasm module). **So importing a bundle means trusting its data like an account with full admin rights on the new site**: import only bundles you made, or check them first.
- **`cms backup verify`** loads the data into a scratch database the configured user creates, owns and drops; nothing is reassigned to any other role.
- **Backups under `data/backups/`** are written by the host and trusted like the data root itself (anyone who can write there can already write the database's data). Restoring a backup copied in from elsewhere is the same as importing a bundle from there.
- **Path safety:** every path in a manifest is checked (`Manifest::validate`) before it is read or written: relative, plain segments only, under `db/`, `site.git/`, `uploads/{originals,sources}/` or `releases/<40-hex commit>/`; bundle entries must be listed in the manifest and can't be symlinks; files are created with `O_EXCL`.
- **Ownership:** run as root (the `ops` compose service), import and backup hand what they wrote to the services' fixed IDs with `lchown`, never following symlinks (`geteuid()` decides; `CMS_FIX_OWNERSHIP=0` turns it off).

### 7.3 Postgres major upgrades

`cms upgrade --postgres --target <url>` takes a pre-flight backup, loads it into the new, empty database on the new major (§7.1), and compares every table's row count and checksum (md5 of its rows as JSON, column-order independent, in UTC) between source and target. Runbook: [`persistence.md` §7.6](persistence.md#76-postgres-major-upgrade).

## 8. Module purges and backups

When a release removes a module whose retention is `purge` ([extension-api §2.6](../extension-api.md#26-lifecycle-phases)), its data is erased from the live database, and then from the copies too:

- **The ledger.** Each purge is appended to `data/backups/purges.jsonl` (id, module, time; no data). It sits with the backups, so it survives `cms reset`, a restore and a container rebuild, and goes off-host with them.
- **Two confirmations.** `cms module retention <id> purge` asks you to type the module id (or `--confirm <id>`). Approving a release that removes such a module asks again: the admin's Approve & deploy shows what will be erased and needs each module id typed, and `cms approve` / `cms release activate` need `--confirm-purge <id>`. Without it the approval is refused (`purge_confirmation_required`).
- **A grace period.** For `purge_grace_days` (`CMS_PURGE_GRACE_DAYS`, default 7) after the purge, backups are left as they are: they're the way back from a mistake. `cms backup purges` lists purges and when each one's backups get rewritten. `cms backup purge-cancel <id>` cancels one: backups not yet rewritten keep the data and a restore no longer erases it, so `cms reset` followed by `cms backup restore` of a backup taken before the purge brings the module's data back. After the grace period that's no longer possible.
- **The scrub.** Once the grace period ends, a job (`core.backup.scrub`, queued by the purge for that time and run again by every nightly backup until it succeeds) rewrites each backup and export bundle in `data/backups/` whose database was read before the purge: the snapshot is loaded into a scratch database (as `cms backup verify` does), the same purge runs there, and its rows are exported again in place of the old ones. The manifest's checksums and row counts are updated and the purge's id is recorded in `purges`, so `cms backup verify` still passes and a snapshot is never scrubbed twice. Uploads, the site repo and release artifacts aren't touched (a purge doesn't remove media). `cms backup scrub [--scratch-url <empty db>]` runs it by hand.
- **Off-host copies.** When restic is configured, the scrubbed backup is uploaded again with its original time and the restic snapshots holding the old copy are forgotten and pruned. Until that succeeds the backup stays listed in `data/backups/.purges-offsite` and every later scrub (the nightly backup included) retries it; a failure is reported, not treated as done.
- **On restore.** `cms backup restore` and `cms import` re-apply every purge in the ledger (grace period or not) that the snapshot predates and doesn't record, unless it was cancelled, and say so. This covers copies the scrub can't reach: a bundle kept outside `data/backups/`, or an off-host copy made by other means.

What isn't covered: a copy restored on a host that doesn't have the ledger (keep `purges.jsonl` with your key backup if that matters), and copies outside wordrust's control (a provider's disk snapshots, a download someone kept). The audit log records the purge with counts, not the data. Purges remove a whole module's data; erasing one person's data across modules is a separate feature ([E16](../backlog/E16-post-mvp.md), privacy export/erase).
