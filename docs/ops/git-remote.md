# Git remote and external commits

How the site repo (`data/site`, owned by the builder) is pushed to and pulled from a remote, and how commits the builder didn't make get into a release. Cards: [E09c-03](../backlog/E09c-portability.md#e09c-03-remote-git-pushpull), [E09c-04](../backlog/E09c-portability.md#e09c-04-external-commit-gate). Decision: [ADR-011](../PLAN.md#adr-011-human-developer-path-and-remote-git).

Tags as in PLAN: **[V]** verified by a test, **[I]** a detail this doc adds.

## 1. Configuring the remote

`PUT /api/v1/site/remote` (admins, fresh step-up), body:

```json
{ "url": "git@github.com:owner/site.git",
  "branch": "main",
  "push_on_release": true,
  "credential": { "kind": "ssh_key", "private_key": "-----BEGIN OPENSSH PRIVATE KEY-----…" } }
```

- `url`: `https://host/…`, `ssh://[user@]host/…`, `user@host:path`, or a local path. Credentials in the URL are refused; other schemes (`http`, `git`, `ext::`) are refused. Local paths are refused unless `CMS_GIT_LOCAL_REMOTES` names a directory that holds them (for a remote on a mounted disk, and for tests); a local remote must be inside it, so it can't point into the data root. The builder checks the URL again before every run. [V: `cms_core::remote` unit tests]
- `credential`: `{kind: "token", token, username?}` (HTTPS; username defaults to `x-access-token`) or `{kind: "ssh_key", private_key, username?, passphrase?}`. Absent keeps the stored one; `null` removes it.
- `GET /api/v1/site/remote` shows the remote, whether a credential is set and of which kind (never the credential), and the last 20 runs. `DELETE` forgets both (step-up).
- Every change is audited (`git.remote.configure`, `git.remote.remove`) without the secret.

## 2. Where the credential lives

- `git.remote.credential` setting: sealed with the master key (`data/secrets/master.key`), like every write-only secret (E07-08). Backups and export bundles carry only the sealed value.
- The builder never mounts `data/secrets/`, so it can't open that seal. For each run, `cms` opens the credential and seals it again with the **handoff key** `data/site/.git/wordrust/handoff.key` (created by `builder serve` at startup; `cms` mounts the repo read-only). It lives with the repo, outside any ref, so it's never committed, pushed, or mirrored into a backup or bundle. The job row holds only that seal. [I] Neither the database nor the repo alone gives the credential away.
- The builder opens the seal only to answer libgit2's credential callback; a second request from the remote means the credential was refused, and the run stops instead of retrying. [V] `crates/builder/tests/remote.rs` checks that the token appears in no setting, job payload, audit row or run detail.

## 3. Push

- `POST /api/v1/site/remote/push` (admins), or automatically after each release goes live when `push_on_release` is set (`cms_core::remote::after_release`, called by the deployer after the pointer moves; a failure never fails the release).
- The builder pushes `refs/heads/main` to the remote branch **without force**. Change-request branches, `refs/wordrust/*` and the handoff key never leave. If the remote has commits the site doesn't, the push is refused: pull first.
- The run (`builder_remote_runs`, migration 0040) records the commit pushed or the reason it failed.

## 4. Pull

- `POST /api/v1/site/remote/pull` (admins). The builder fetches the remote branch into `refs/wordrust/remote/<branch>`. A pull **never touches `main` and never deploys.**
- If `main` already contains the fetched commit: nothing to do. If an open external change request already holds it: the run says so.
- Otherwise the commits become an **external change request** (source `external`, status `open`, branch `cr/<id>` at the fetched commit; title from its summary; `agent` = `external (<author>)`). When the remote and `main` have diverged, `main` is merged into the branch first, so what is checked is what would merge; a conflict fails the run and leaves nothing behind.
- An `open` external change request can't be approved: only manual change requests (`cms release activate`) are approved straight from `open`. It goes through the checks gate first (§5).

## 5. External commits (E09c-04)

Commits the builder didn't make get exactly the agent's path to production: the checks gate, a review, a step-up approval, a merge with trailers, the deployer.

- **Where they come from.** A pull (§4), or someone committing to `data/site` directly. The builder records the last `main` it made or accepted in `refs/wordrust/main` (updated after every merge and theme commit; the first look at a repo trusts it as it is). Before it opens, merges, pushes, pulls or records a theme switch, and at startup, it compares: commits on `main` beyond that ref are moved onto a new external change request's branch, and `main` goes back to the trusted commit. So nothing unreviewed rides along with the next merge or push. [I] Someone with write access to the data root can also move that ref; the check catches mistakes and bypasses of the builder, not a hostile host.
- **The gate.** Opening the change request queues `builder.external.review`: `open → checks`, then the full checks gate in the sandbox (the builder never runs the commits' code itself). Red: `failed`, with the report on the card and a message to push a fix and pull again. Green: preview, artifact and review, then `ready`.
- **The review** shows the changed files, the diff, the checks, the preview and the **capability diff**: per module, capabilities added (each explained, highlighted as "New capability" on the card), removed, new or removed modules, and a `module.toml` that doesn't parse (`builder::review`). Agent reviews get the same diff.
- **Approval.** `ready` only, admin with a fresh step-up ([Approve & deploy]); an `open` external change request is refused even with an artifact recorded (`checks_required`). The agent never reworks external commits: [Request changes] is hidden and refused (`external_change`).
- **Merge and release.** The merge commit's trailers name the author: `Agent: external (Name <email>)`, `Model: none`. With `push_on_release`, the remote then gets it.
- **Tests:** `crates/builder/tests/external_commit.rs` (DoD 2.2), `crates/builder/tests/remote.rs`, `builder::review` unit tests, `admin/tests/changes.test.ts`.

## 6. Transports (open decision)

This build of libgit2 has **no HTTPS or SSH transport**: `git2` is compiled without its `https`/`ssh` features, which need a TLS backend (OpenSSL on Linux) and libssh2. Only local remotes work today, and an HTTPS or SSH remote fails with "this build of wordrust has no HTTPS or SSH Git transport yet" (no network is touched). Enabling them is the owner decision recorded on E09c-03: vendored OpenSSL + libssh2 through `git2`'s features (C code, cargo-deny and image changes), or a different Git implementation. The credential handling above doesn't change either way.
