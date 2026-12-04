# Docker and Compose

How the system runs on one node. Source: PLAN §14 ([`../PLAN.md`](../PLAN.md#14-docker-cicd-and-self-hosting)), C8, ADR-013 ([index](../adr/README.md), [ADR-013](../adr/0013-stateless-images-data-root.md)).

Related: [`persistence.md`](persistence.md) covers state and runbooks, and [diagram b](../architecture/diagrams.md#b-docker-compose-deployment-topology) shows the topology.

Evidence tags: **[V]** verified, **[S]** secondary source, **[I]** inference or added detail.

> **Compose is the substrate, not the UX** (C8). MVP: a documented compose file plus `cms init`. Later: a one-line installer and marketplace images. A single static binary also makes "download and run" possible.

## Services

| Service | Image [I names] | Role | Network reach | Data-root mounts [I unless noted] |
|---|---|---|---|---|
| `proxy` | `caddy:2.11` | TLS, strangler rules. Optional; `cms` can serve TLS itself. | public ports; `cms` | its own cert dir under the data root [I] |
| `cms` | `ghcr.io/jcroucher/wordrust/cms` (signed) | One Rust binary: public render, admin API/SPA, REST, MCP, auth, jobs, deployer, Wasmtime host. `--role web\|jobs` to scale. | `postgres`, `egress` | `uploads/` rw, `releases/` ro [I], `cache/cwasm/` rw (host-only), `secrets/` rw, `backups/` rw |
| `builder` | `ghcr.io/jcroucher/wordrust/builder` | Agent loop, git2, orchestration. **Owns `/data/site` rw** (PLAN). Never executes repo code. | `postgres`, `egress` (LLM), `sandbox` job API | `site/` rw, `releases/` rw [I] |
| `sandbox` | `ghcr.io/jcroucher/wordrust/sandbox` | Rust toolchain + `wasm32-wasip2`, `cms test-host`, Playwright, k6/oha; Playground CLI from M8. **No secrets.** | **only** preview DB + `egress` (PLAN) | `cache/crates/`, `cache/target/`; worktree mounted per job [I] |
| `postgres` | `postgres:17` or `postgres:18`, **major pinned** | Production and preview DBs | internal | `postgres/` |
| `egress` | Smokescreen [I] | Allow-list forward proxy, SSRF protection | internet | none (config baked in or from `site.toml`) [I] |

**Note on preview DBs.** PLAN §14 lists `postgres` as holding "production and preview databases", but limits the sandbox network to `pg-preview` and `egress`. Giving the sandbox network access to the production Postgres server would cross TB4. The sketch below uses a separate ephemeral `pg-preview` service on the sandbox network [I]. This needs a decision.

## Read-only containers

- Every service runs with `read_only: true` and a `tmpfs` at `/tmp` (PLAN §14).
- **Purpose:** code that writes state outside the data root fails loudly in dev and CI, instead of silently losing data on the next rebuild.
- **Postgres** needs a writable `/var/run/postgresql`, so give it a tmpfs too [I].
- **Sandbox** gets per-job writable mounts (worktree, `target/`) and tmpfs scratch only [I].
- **Sandbox hardening** (PLAN §11):
  - `cap_drop: [ALL]`
  - `security_opt: [no-new-privileges:true]` plus a seccomp profile
  - CPU, memory and pids limits
  - optional `runtime: runsc` (gVisor)

## Fixed UIDs and GIDs

- All images run as fixed, numeric, non-root UIDs/GIDs, so ownership in the data root stays valid across rebuilds and image upgrades (PLAN §14).
- **Proposed allocation [I]:**

| Service | UID:GID |
|---|---|
| `cms` | 10001:10001 |
| `builder` | 10002:10001 |
| `sandbox` | 10003:10003 (deliberately **not** in the shared group) |
| `postgres` | 999:999, as in the official image |

- **Shared group.** `cms` and `builder` share GID 10001 so `releases/` can be written by one and read by the other [I].
- **`cms init`** creates the data-root tree with these owners and modes. `secrets/` is `0700` and its files `0600`.

## The shipped files (M0.5)

- **[`deploy/compose.yml`](../../deploy/compose.yml)** and **[`deploy/Dockerfile`](../../deploy/Dockerfile)** are the real files. Copy [`deploy/env.example`](../../deploy/env.example) to `deploy/.env`, then:

  ```sh
  docker compose -f deploy/compose.yml up -d --build
  docker compose -f deploy/compose.yml run --rm site-init
  docker compose -f deploy/compose.yml run --rm cms user create --email you@example.com --role admin
  ```

- **Services today:** `data-root` (one-shot), `cms` and `postgres`; `site-init` (one-shot, profile `init`) runs `cms init` as the builder's user; `ops` (one-shot, profile `ops`) runs `cms import`, `cms backup restore` and `cms reset` as root so it can hand restored files to the fixed UIDs (`deploy/wordrust` wraps these and the pre-flight backups of `rebuild`/`upgrade`, [persistence §7](persistence.md#7-runbooks)); the `ai` profile adds `builder`, `sandbox` and `pg-preview` (group F, E11). `egress` comes in M2; the crate mirror is a directory, not a service (E11-09).
- **Group F (E11) layout:**
  - **No Docker socket anywhere (TB3).** The `sandbox` container runs `builder sandbox-agent`; the builder sends it jobs over the internal `sandbox` network. Isolation is the container's: read-only root, `cap_drop: [ALL]`, no new privileges, pids/memory/CPU limits, UID 10003, no secrets, only the internal network. The worktrees are mounted read-only and mirrored into a tmpfs `/work` per job.
  - **The site repo is the builder's.** `cms` mounts `data/site` read-only (an overlay on the data-root mount); `site-init` creates the repo as UID 10002 so the builder can write it.
  - **Preview DB decision (the note above):** a separate, ephemeral `pg-preview` (tmpfs) on the `sandbox` and `preview` networks. The production `postgres` is on neither. Sandbox jobs connect as an unprivileged `sandbox` role to their own database (`deploy/pg-preview-init.sql`); `cms` and the builder use the `preview` superuser over the `preview`/`sandbox` networks.
  - **Crates in the sandbox (E11-09):** jobs are offline and resolve crates only from the crate mirror, `data/cache/crates`: a Cargo local registry the builder writes (allow-listed crates, versions at least 7 days old, no advisories or yanks) and the sandbox mounts read-only at `/mirror`. Before every job the agent rewrites `/cargo/config.toml` to replace `crates-io` with it, and clears `/cargo/registry/src` when `CARGO_HOME` changed since the last job's seal. Until the builder's first sync the image's seed registry (the SDK's dependency closure) is the fallback, and the gate's `crates` step stays red. `BUILDER_CRATE_MIRROR=0` turns the mirror off; `BUILDER_CRATES_INDEX_URL`, `BUILDER_CRATES_DOWNLOAD_URL`, `BUILDER_CRATES_API_URL` and `BUILDER_OSV_URL` point the sync elsewhere (a corporate proxy, say).
  - **Warm builds (E11-04):** a change request's first job starts its target directory from a copy of `data/cache/target/_main`, `main`'s build, refreshed after every merge and at builder start.
  - `deploy/compose.yml`'s rules are checked by `crates/builder/tests/compose.rs` (no socket, read-only `site` for cms, the sandbox's mounts, networks and environment).
- **How they differ from the sketch below:**
  - `cms` mounts the **whole** data root at `/data`, so `/data` is a mount point and `CMS_REQUIRE_MOUNT=1` can check it. The per-directory mounts in the sketch come back when `builder` takes over `site/` and `releases/`.
  - A one-shot `data-root` service creates the top-level directories and hands them to UID 10001. It is the only thing that runs as root, with only `CHOWN`, `DAC_OVERRIDE` and `FOWNER`. The data root itself can be created by Docker as root, so nothing else needs root.
  - `postgres` keeps the image's entrypoint, which starts as root to fix ownership of its data directory and then drops to UID 999. It has tmpfs at `/tmp` and `/var/run/postgresql`.
  - The image has no curl. The healthcheck is `cms healthcheck`, a minimal HTTP probe of `/healthz`.
- **Verified so far:**
  - Both files parse, and the CI `image` job runs `docker compose config`.
  - That job also builds the image, brings the stack up with `--wait`, checks `/healthz`, checks `ReadonlyRootfs=true` for `cms` and `postgres`, checks that `cms` runs as UID 10001, and runs `cms init`.
  - Docker wasn't available where these files were written, so they have **not yet run end to end outside CI**.

## Example `compose.yml` (illustrative sketch)

> **ILLUSTRATIVE ONLY [I].** This shows the shape: read-only, tmpfs, fixed users, one bind-mounted data root, pinned Postgres major, network split. Image names, ports, env vars and paths are placeholders. The authoritative file is [`deploy/compose.yml`](../../deploy/compose.yml) (see above).

```yaml
# ILLUSTRATIVE SKETCH - not the shipped compose file
name: wordrust

x-hardened: &hardened
  read_only: true
  tmpfs: ["/tmp"]
  security_opt: ["no-new-privileges:true"]
  restart: unless-stopped

services:
  proxy:
    <<: *hardened
    image: caddy:2.11
    profiles: ["proxy"]
    ports: ["80:80", "443:443"]
    volumes:
      - ${DATA_ROOT:-./data}/proxy:/data          # certs [I]
    networks: [public]

  cms:
    <<: *hardened
    image: ghcr.io/jcroucher/wordrust/cms:1.0.0            # signed core image
    user: "10001:10001"
    command: ["serve", "--role", "web,jobs"]
    environment:
      CMS_DATA_ROOT: /data
      DATABASE_URL: postgres://cms@postgres/cms
      HTTPS_PROXY: http://egress:4750
    volumes:
      - ${DATA_ROOT:-./data}/uploads:/data/uploads
      - ${DATA_ROOT:-./data}/releases:/data/releases:ro
      - ${DATA_ROOT:-./data}/cache/cwasm:/data/cache/cwasm
      - ${DATA_ROOT:-./data}/secrets:/data/secrets
      - ${DATA_ROOT:-./data}/backups:/data/backups
      - ${DATA_ROOT:-./data}/site:/data/site:ro   # [I] for install-ID check + repo bundle
    depends_on: [postgres]
    networks: [public, internal]

  postgres:
    <<: *hardened
    image: postgres:17.6                          # MAJOR PINNED - change only via `cms upgrade --postgres`
    user: "999:999"
    tmpfs: ["/tmp", "/var/run/postgresql"]
    volumes:
      - ${DATA_ROOT:-./data}/postgres:/var/lib/postgresql/data
    networks: [internal]

  builder:
    <<: *hardened
    image: ghcr.io/jcroucher/wordrust/builder:1.0.0
    profiles: ["ai"]
    user: "10002:10001"
    environment:
      HTTPS_PROXY: http://egress:4750
    volumes:
      - ${DATA_ROOT:-./data}/site:/data/site      # owns the repo read-write
      - ${DATA_ROOT:-./data}/releases:/data/releases
    networks: [internal, sandbox]

  sandbox:
    <<: *hardened
    image: ghcr.io/jcroucher/wordrust/sandbox:1.0.0
    profiles: ["ai"]
    user: "10003:10003"
    cap_drop: [ALL]
    mem_limit: 2g
    pids_limit: 512
    # runtime: runsc                             # optional gVisor
    environment:
      HTTPS_PROXY: http://egress:4750             # crate mirror only
    volumes:
      - ${DATA_ROOT:-./data}/cache/crates:/cache/crates
      - ${DATA_ROOT:-./data}/cache/target:/cache/target
    networks: [sandbox]                           # NO secrets, NO production DB

  pg-preview:                                     # [I] see note on preview DBs
    <<: *hardened
    image: postgres:17.6
    profiles: ["ai"]
    tmpfs: ["/tmp", "/var/run/postgresql", "/var/lib/postgresql/data"]
    networks: [sandbox]

  egress:
    <<: *hardened
    image: ghcr.io/wordrust/egress:1.0.0          # Smokescreen + allow-list [I]
    networks: [internal, sandbox, outbound]

networks:
  public: {}
  internal: { internal: true }
  sandbox:  { internal: true }
  outbound: {}
```

**Rules the real file must keep** (from PLAN §14):

- bind mounts under one data root only; **no named volumes**
- `read_only: true` on every service
- fixed UIDs
- Postgres major pinned
- no secrets passed to `sandbox`
- no Docker socket mounted anywhere (TB3)

## Profiles: lite vs AI-enabled

| Profile | Services | Use | Memory target [I, measured in S6] |
|---|---|---|---|
| **lite** (default, no AI) | `cms` + `postgres` (+ optional `proxy`) | A normal CMS. The site still runs everything already released: modules, themes, schemas. It still works with AI offline (brief principle). | **1 GB** |
| **AI-enabled** (`--profile ai`) | lite + `builder` + `sandbox` + `egress` (+ preview DB) | AI change requests, imports with the oracle (M8), perf budgets | **4 GB**. Rust builds are memory-hungry, so sandbox jobs are queued (FIFO, one per change request). |

- **Compose profiles.** Mapping the AI services to a Compose `profiles: ["ai"]` is [I]. `egress` is drawn in the AI profile in the sketch, but `cms` modules with `http-egress` capabilities also need it. In practice `egress` should run in lite whenever a released module declares an `http:` capability [I].
- **Footprint targets** (PLAN §14, [I]): lite on 1 GB; AI-enabled on 4 GB; core RSS under load ≤ 200 MB, excluding Postgres ([`../performance.md`](../performance.md)).
- **Install target:** a clean install on a 2 GB VPS in ≤ 15 min is the M1 definition of done.

## Dev mode

- Same rules as production (PLAN §14).
- Source code is bind-mounted **separately** from `./data/`, so rebuilding the dev image never touches site data.
- Read-only rootfs is kept in dev on purpose, so stray writes fail early.

## Scaling beyond one node

See [`../performance.md` §7](../performance.md#7-scale-out):

- add `cms --role web` replicas
- run a separate `--role jobs`
- put releases in S3-compatible storage
- add Valkey for the shared cache and pub/sub
- use sticky sessions for 2025-11-25 MCP clients
