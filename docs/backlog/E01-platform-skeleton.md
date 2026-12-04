# E01 Platform skeleton

- **Goal.** Repository and build skeleton every other epic lands in: the cargo workspace, the Vue admin package, the default theme directory, CI and compose.
- **Milestone.** M0.5 (all tasks [SK]).
- **Dependencies.** E00 verdicts: guest language, codec, Wasmtime 48.x LTS pin confirmed.
- **Effort.** 1–2 wk (PLAN §16). Task sum 8–10.5 d (≈ 1.6–2.1 wk).

---

### E01-01 Cargo workspace and crate layout [SK]
**Description:** Create the workspace with crates `cms-core`, `cms-host`, `cms-sdk`, `cms-llm`, `cms-richtext`, `cms-migrate`, `cms-cli`, `builder`, `test-host` (PLAN §16). Pin Wasmtime 48.x LTS (PLAN §21) and wit-bindgen 0.62 in `[workspace.dependencies]`.
**Acceptance criteria:**
- `cargo build --workspace` and `cargo test --workspace` pass on an empty skeleton.
- Each crate has a README with a one-line purpose.
- The `cms` binary prints its version.
**Test plan:** CI build job. A `cms --version` smoke test.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** Rust stable ≥ 1.82 (wasm32-wasip2 tier 2).

### E01-02 `cms` binary with axum, config and tracing [SK]
**Description:** An axum 0.8 + tokio server in `cms-core` with layered config (file + env), structured tracing logs, `/healthz` and `/readyz`, and graceful shutdown. Add the `--role web|jobs` flag stub.
**Acceptance criteria:**
- `/healthz` returns 200.
- `/readyz` returns 503 until Postgres connects.
- SIGTERM drains in-flight requests within 10 s [I].
**Test plan:** Integration test with a test server. A shutdown test.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** Config format is TOML [I].

### E01-03 Postgres connection, core migrations runner [SK]
**Description:** sqlx pool, and a core-migration runner in `cms-migrate` for shared system tables (§6.2). Versioning is expand-only per minor.
**Acceptance criteria:**
- Fresh DB → all core tables are created.
- Re-run is a no-op.
- The migration version is recorded.
**Test plan:** Integration test against Postgres 17 in CI (service container).
**Priority:** P0 · **Effort:** 1–1.5 d
**Assumptions:** Shared tables are created incrementally by owning epics. This task creates the runner plus `settings` and `audit_log` [I].

### E01-04 `admin/` Vue 3 + Vite package with OpenAPI client generation [SK]
**Description:** Scaffold the Vue 3 + Vite SPA, served by `cms` at `/admin`. utoipa emits OpenAPI. openapi-typescript generates the typed client in the build.
**Acceptance criteria:**
- `/admin` serves the built SPA.
- A change to a Rust route signature breaks the TS type-check.
**Test plan:** CI step `npm run typecheck` after regenerating the client. Playwright smoke: the admin loads.
**Priority:** P0 · **Effort:** 1–1.5 d
**Assumptions:** Vue is the default (open decision 4 is unresolved; Vue is assumed).

### E01-05 `themes/default` stub and site repo template [SK]
**Description:** Create the site repo template (`site.toml`, `Cargo.toml` workspace, `AGENTS.md`, `schemas/`, `modules/`, `themes/default/{theme.toml, tokens.json, templates/, sections/}`, `.gitignore` per PLAN §9). `cms init` writes it to `data/site/` and makes the first commit.
**Acceptance criteria:**
- `cms init` creates the layout matching PLAN §9.
- `.gitignore` excludes `uploads/`, `.env*`, `*.sql` and `target/`.
- The repo has 1 commit.
**Test plan:** Integration test that runs `cms init` into a temp dir and asserts the tree and git log.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** `cms init` is the M0.5 substitute for the install wizard (C8).
**Status:** done 2026-10-13. `templates/site/`, `cms init` (git2, one commit with an `Origin: init` trailer); tests in `crates/cms-core/src/site_repo.rs` and `crates/cms/tests/init.rs`.

### E01-06 CI pipeline [SK]
**Description:** CI jobs: fmt, clippy `-D warnings`, unit + integration tests (Postgres service), admin typecheck/build, a `wasm32-wasip2` fixture build, `cargo-deny`/`cargo-audit`, gitleaks.
**Acceptance criteria:**
- A PR with a clippy warning fails.
- A committed fake secret fails gitleaks.
- The full pipeline runs in ≤ 15 min [I].
**Test plan:** Seed a deliberate failure per job in a throwaway branch.
**Priority:** P0 · **Effort:** 1–1.5 d
**Assumptions:** GitHub Actions [I].
**Status:** written 2026-10-13 (`.github/workflows/ci.yml`, [ci.md §0](../ops/ci.md#0-as-built-e01-06)); not yet run on GitHub. The deliberate-failure checks (clippy warning, fake secret) are pending its first run.

### E01-07 Compose file and images [SK]
**Description:** Compose with services `cms`, `builder`, `sandbox`, `postgres` (+ optional `proxy`). Each image is read-only with tmpfs `/tmp` and fixed UIDs/GIDs. `./data/` is a bind mount (E09d owns the persistence rules). `egress` is deferred to M2, so the sandbox has no network except `pg-preview` [I].
**Acceptance criteria:**
- `docker compose up` brings the stack to healthy.
- `cms` serves `/healthz`.
- No service has a writable root FS (`docker inspect` check).
**Test plan:** CI job: `compose up --wait` plus a scripted `docker inspect` assertion.
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** The compose file lives at `deploy/compose.yml` [I]. PLAN §18 says `docs/compose.yml`; see inconsistencies in [README](README.md#plan-inconsistencies).
**Status:** written 2026-10-13 at `deploy/compose.yml` + `deploy/Dockerfile` (cms + postgres; group F added `builder`, `sandbox`, `pg-preview` and `site-init`, see [docker.md](../ops/docker.md)). Docker wasn't available locally; the CI `image` job checks `up --wait`, `/healthz` and `ReadonlyRootfs`.

### E01-08 Multi-arch image build
**Description:** Build amd64 + arm64 images in CI.
**Acceptance criteria:** Both architectures build and pass the `/healthz` smoke test.
**Test plan:** CI matrix with QEMU.
**Priority:** P2 · **Effort:** 0.5–1 d
**Assumptions:** Can slip to M1.
