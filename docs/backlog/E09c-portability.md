# E09c Portability

- **Goal.** No lock-in (ADR-011):
  - `cms export` / `cms import` portable bundles (repo + DB dump + uploads)
  - optional remote Git push/pull
  - an external-commit gate so human commits pass the same checks and approval
- **Milestones.**
  - M1: export/import.
  - M2: remote Git, external-commit gate.
- **Dependencies.**
  - E09d (data root)
  - E10 (releases)
  - E11 (checks gate)
- **Effort.** 1–2 wk (PLAN §16). Task sum 6–7 d (≈ 1.2–1.4 wk).

---

### E09c-01 `cms export` bundle
**Description:** Produce one archive containing a repo bundle (`git bundle` with all refs), a `pg_dump`, uploads originals, and a manifest (core version, install_id, release pointer, checksums). Secrets are excluded unless `--with-secrets` (still encrypted) [I].
**Acceptance criteria:**
- The archive verifies against its manifest checksums.
- No plaintext secrets are in the archive (grep test).
**Test plan:** Integration test.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** Format: tar + zstd [I].
**Status:** done 2026-10-16 (`cms export`, `cms_core::ops::{snapshot,bundle,data}`). One zip with a manifest (core version and migration, Postgres version, install ID, release pointer, row counts, every file's SHA-256), each table's rows as `COPY` text (no SQL), a mirror of every site ref instead of a `git bundle` (the `cms` image has no `git`; libgit2 can't write bundles), upload originals and kept sources, and the release artifacts in the rollback window. Zip, stored entries, instead of tar + zstd (no new dependencies). Sessions, reset/invite tokens, PATs, approval nonces, the email delivery log and `data/secrets/` are left out; a test greps the bundle for each of them (`crates/cms-core/tests/ops.rs`). `--with-secrets` isn't implemented: `data/secrets/` holds only per-host keys today ([backups §5](../ops/backups.md#5-keys-and-secrets)). Format and trust boundaries: [backups §7](../ops/backups.md#7-format-and-trust-boundaries).

### E09c-02 `cms import` restore
**Description:** Restore a bundle into an empty data root. Assign a new install_id (or keep it with `--same-site` [I]). Verify core version compatibility. Rebuild the release from the repo at the pointer commit.
**Acceptance criteria:**
- Export → import on a fresh host reproduces the site: content, URLs, media bytes, Git history, active release.
- Import into a populated root is refused (the E09d-03 interlock).
**Test plan:** e2e `ops/export-import.spec` (part of the M1 DoD).
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-16 (`cms import <bundle> [--same-site]`, `cms_core::ops::restore`). Refuses unless the database, uploads, site directory and releases are empty; checks every entry and path against the manifest; builds the schema with our own migrations and the validated type schemas and loads the rows by `COPY` (unknown tables or columns refuse; no SQL from the bundle runs); recreates the site repo; re-seals release artifacts whose hash the restored database approved (instead of rebuilding the release, which would need the sandbox); writes a new install ID (or keeps it with `--same-site`); runs this core's migrations; undoes everything on failure. Tests: `crates/cms-core/tests/ops.rs` (round trip of every table, uploads, refs, the active release and the same URLs; a populated root, a tampered bundle, unknown tables/columns, a derived table, an invalid type schema, a bad sequence, rows that don't load). `e2e/tests/ops/export-import.spec.ts` (`ops/export-import.spec`) exports from one `cms serve` and imports into a second.

### E09c-03 Remote Git push/pull
**Description:** Configure a remote (HTTPS token or SSH deploy key stored as a secret). Auto-push after each release (optional). Pull fetches into a branch only and never auto-deploys.
**Acceptance criteria:**
- After a release the remote has the merge commit with trailers.
- A pulled commit appears as an external change request, not a release.
**Test plan:** Integration test against a local bare repo.
**Priority:** P1 · **Effort:** 1–1.5 d · **Milestone:** M2
**Assumptions:** git2 supports both auth modes.

**Status:** done 2026-10-17 for local remotes; HTTPS and SSH transports wait on an owner decision ([git-remote.md](../ops/git-remote.md)). [V] `PUT/GET/DELETE /api/v1/site/remote` (admins; changes need a fresh step-up, audited without the secret) and `POST …/push`, `POST …/pull` (`cms_core::remote`, `api::remote`, migration `0040_remote.sql` for `builder_remote_runs`). URLs are checked on both sides: https, ssh and scp-like only, no credentials in the URL, local paths only inside `CMS_GIT_LOCAL_REMOTES`. [V] The credential (HTTPS token or SSH deploy key) is sealed with the master key in `git.remote.credential`; for each run `cms` re-seals it with the handoff key in the site repo's `.git/wordrust/` (the builder never mounts `data/secrets/`), and the builder opens it only inside libgit2's credential callback (one attempt). [V] After a release goes live with `push_on_release`, the deployer queues a push; the builder pushes `main` without force (a diverged remote is refused: pull first), and only `main` leaves. [V] A pull fetches into `refs/wordrust/remote/<branch>`; new commits open an external change request (source `external`, status `open`, branch `cr/<id>`, author in `agent`), `main` and the live release don't move, and approving it from `open` is refused (`checks_required`); pulling the same commit again reports the open change request. [V] Tests: `crates/builder/tests/remote.rs` (`a_release_is_pushed_with_its_trailers_and_a_pull_opens_an_external_change_request`: the remote's `main` is the merge commit with `Change-Request`/`Tests` trailers and its only ref; `credentials_are_sealed_at_rest_and_in_jobs_and_unsupported_transports_say_so`: the token is in no setting, job, audit row or run detail); `cms_core::remote` unit tests (URLs, branches, redacted `Debug`, the handoff round trip and another site's key failing). **Owner decision:** `git2` is built without `https`/`ssh` (they need vendored OpenSSL and libssh2: C code, new crates through cargo-deny and the future crate mirror, image build changes), so an HTTPS or SSH remote fails with a clear message and no network access. Choose: enable `git2`'s `https` + `ssh` + `vendored-openssl` features, or another Git implementation. [I] No admin screen yet: the API is the interface.

### E09c-04 External-commit gate
**Description:** Commits not created by the builder (pulled or pushed from outside) become change requests. They run the full checks gate and need step-up approval before release. The capability diff is shown.
**Acceptance criteria:**
- An external commit that adds a capability shows it highlighted.
- It can't be released without passing checks and approval.
**Test plan:** e2e `git/external-commit.spec` (part of the M2 DoD).
**Priority:** P0 · **Effort:** 1.5–2 d · **Milestone:** M2
**Assumptions:** —

**Status:** done 2026-10-17 ([git-remote.md §5](../ops/git-remote.md#5-external-commits-e09c-04)). [V] Pulled commits and commits made on `main` behind the builder's back become external change requests: the builder keeps `refs/wordrust/main` (the last `main` it made or accepted) and, before opening, merging, pushing, pulling or a theme commit and at startup, moves anything beyond it onto a new change request's branch and resets `main` (`Builder::adopt_external_main`). [V] `builder.external.review` runs the full checks gate (`open → checks`); red → `failed` with the report; green → preview, artifact and review → `ready`. The review's **capability diff** (`builder::review::capability_diff`, also on agent reviews) lists capabilities each module gains (explained) or loses, new and removed modules, and unparsable manifests; the card highlights each added one as "New capability" (badge and background, not colour alone). [V] It can't be released without passing checks and approval: approval needs `ready` and an admin with a fresh step-up; `open` external change requests are refused even with an artifact (`checks_required`); [Request changes] is hidden and refused (`external_change`), so the agent never reworks them. [V] Merged with `Agent: external (<author>)` and `Model: none` trailers and released by the normal deployer; pushed afterwards with `push_on_release`. [V] Tests: `crates/builder/tests/external_commit.rs` (`an_external_commit_passes_the_same_checks_and_approval_before_release`: a pulled commit adding `objects:core.page:r` to the events module passes fmt, clippy, native tests, the wasm build, test-host and the migration dry-run, shows the capability, is refused without step-up and for editors, then merges, releases and is pushed; a follow-up with a clippy warning ends `failed` and can't be approved; `commits_made_directly_on_main_become_an_external_change_request`), `builder::review` unit tests, `admin/tests/changes.test.ts` (capabilities highlighted, no request-changes form, axe clean). [I] Deviation: DoD 2.2 runs as a Rust integration test with `cms` and the builder in one process, not a Playwright `git/external-commit.spec` (the e2e harness has no builder), as for DoD 0.5.1. Not yet: `site.toml [egress]` changes aren't in the capability diff (they show in the diff and file list).
