# ADR-013: Stateless images and one bind-mounted data root

- **Status:** Accepted, 2026-10-13
- **Related:** [PLAN §14 "State and persistence"](../PLAN.md), risk R15 in [PLAN §17](../PLAN.md), [ADR-009](0009-releases.md), [ADR-011](0011-human-developer-path-remote-git.md)

## Context

Rebuilds must never lose changes or uploads; this is a hard requirement. Self-hosted Docker installs commonly lose data in four ways:

- state written into a container filesystem
- named volumes removed by `docker compose down -v`
- a fresh DB volume created next to an existing repo, so the wizard runs a "fresh install" over real data
- a Postgres major-version image swap

All of these are rated Critical (R15). Losing in-flight change requests or visual-editor drafts is equally unacceptable.

## Decision

- **No state lives in images or container filesystems.** All state is under a single **data root**, a **bind mount** at `./data/` by default (the path is configurable). Named volumes aren't used. Bind mounts survive `down -v`.
- **Containers run read-only** (`read_only: true`, `tmpfs` for `/tmp`). Stray writes fail loudly in dev and CI.
- **State layout** follows [PLAN §14](../PLAN.md): `postgres/`, `uploads/{originals,variants,.incoming}`, `site/` (including `.worktrees/`), `releases/<sha>/`, `cache/{cwasm,crates,target}`, `secrets/` (0600), `backups/`.
- **Install-ID interlock.** `data/postgres`, `data/site` and `data/uploads` each carry an `install_id` marker that matches the DB. `cms` refuses to initialise if one store is empty while another is populated, if the IDs don't match, or if the data root isn't a mount.
- **Upgrades and rebuilds take a backup first.** `cms upgrade` and `cms rebuild` take a `pg_dump` and a repo bundle before pulling or recreating. Postgres majors are pinned and changed only through `cms upgrade --postgres` (dump → new major → restore → verify).
- **Supporting rules:**
  - fixed UIDs/GIDs in every image
  - atomic uploads (temp file → fsync → rename → DB row) plus a nightly integrity job
  - drafts are stored in the DB and as draft commits, never only in browser storage
  - the builder resumes interrupted change requests on start
  - `cms reset` requires typing the site name and takes a final backup
- **The rebuild-survival e2e is a release gate** on every core PR.

## Options considered

| Option | Verdict |
|---|---|
| **Single bind-mounted data root, read-only containers** | **Chosen** |
| Docker named volumes | Rejected: removed by `down -v`; hard to see and back up |
| State scattered across several mounts | Rejected: no single backup or interlock target [I] |

## Consequences

**Positive**

- Rebuild, recreate, pull and upgrade are safe by construction. Only deleting `./data/` destroys data.
- One directory to back up. The interlock prevents the "fresh install over my data" accident.

**Negative**

- Bind mounts need correct host permissions, and the path must exist before startup.
- Read-only containers make some third-party images harder to adopt [I].
- Losing the secrets master key is unrecoverable by design.

**Mitigations**

- Fixed UIDs/GIDs.
- The install wizard forces a separate key backup. Losing the key loses only the secrets, which can be re-entered.
- Nightly `pg_dump` plus restic, with an optional off-host target. `cms backup verify` and a CI restore drill.

## Verification / revisit triggers

- **Rebuild-survival e2e:**
  1. Install the site, create content, upload media, deploy an AI change, leave a second change mid-flight, and save a draft.
  2. Run `build --no-cache` + `up --force-recreate`, then `down`/`up`, then `down -v`/`up`.
  3. Assert that content, byte-identical files, Git history, the release pointer, the draft and the resumable change request are all intact.
  4. Separately, assert that an empty DB next to a populated repo **refuses** to initialise.
- M0.5 definition of done includes this e2e.
- Revisit if multi-node deployment moves uploads and releases to S3-compatible storage [I].

## References

- [PLAN §14](../PLAN.md): state table, interlocks, backups
- [research/competitors.md](../research/competitors.md): sandboxing and infrastructure (rootless Docker/Podman baseline)
