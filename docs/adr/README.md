# Architecture Decision Records

Each ADR records one decision from [`../PLAN.md` §5](../PLAN.md). The evidence behind them is in [`../research/`](../research/).

**Tags:** [V] verified against a primary source. [S] secondary source. [I] inference, or detail added beyond the plan.

| # | Title | Status | Summary |
|---|---|---|---|
| [0001](0001-rust-core-wasm-modules.md) | Rust core with Rust-authored WASM component modules | Accepted, conditional on S1/S3 gates (2026-10-13) | Rust/axum core hosting Wasmtime components written in Rust. Chosen over the first-draft TypeScript-only stack on evidence; TypeScript guests on the same WIT are the fallback. |
| [0002](0002-postgres-only-mvp.md) | Postgres only for the MVP | Accepted (2026-10-13) | PostgreSQL 17/18 via sqlx, for transactional DDL, JSONB, FTS, `SKIP LOCKED`, NOTIFY and replicas. SQLite is post-MVP. |
| [0003](0003-hybrid-per-type-tables.md) | Hybrid data model with generated per-type tables | Accepted (2026-10-13) | TOML schemas generate one table per type plus a jsonb tail and shared system tables. Migrations are expand-only. |
| [0004](0004-typed-extension-contract.md) | Typed extension contract with five primitives | Accepted (2026-10-13) | Events, interceptors, filters, commands and queries: typed, versioned and capability-checked over WIT. They replace WordPress hooks. |
| [0005](0005-one-composition-model.md) | One composition model | Accepted (2026-10-13) | minijinja + JSON section lists + tokens. Tiptap AST only inside settings and fields. The visual editor edits declared data only. |
| [0006](0006-no-production-php.md) | No production PHP | Accepted (2026-10-13) | PHP runs only as a sandboxed Playground/Docker oracle for conversion, plus a reverse-proxy strangler during cutover. |
| [0007](0007-licence.md) | Licence | Accepted (2026-10-13); Apache-2.0 confirmed, AGPL-3.0 rejected | Apache-2.0 core and SDKs. Converted WordPress modules are GPL-2.0-or-later and stay in the user's repo. |
| [0008](0008-agent-architecture.md) | Agent architecture | Accepted (2026-10-13) | Our own Rust agent loop with constrained tools and no shell. The builder never executes repo code; the sandbox does. |
| [0009](0009-releases.md) | Releases | Accepted (2026-10-13) | Immutable artifact + DB pointer, activated by an in-process `ArcSwap` registry swap. Expand-only migrations; auto-rollback. |
| [0010](0010-mcp.md) | MCP | Accepted (2026-10-13) | rmcp on axum, supporting the 2026-07-28 and 2025-11-25 specs. PATs first; an OAuth 2.1 AS (oauth-as or Hydra) later. MCP never deploys. |
| [0011](0011-human-developer-path-remote-git.md) | Human developer path and remote Git | Accepted (2026-10-13) | Optional Git remote. External commits pass the same gate and approval. `cms export`/`import` portable bundle. |
| [0012](0012-wit-versioning.md) | WIT host-interface versioning | Accepted (2026-10-13) | `cms:host@N.x`, current and previous major supported. Wasmtime LTS and wit-bindgen pinned per core release; cross-version CI. |
| [0013](0013-stateless-images-data-root.md) | Stateless images and one bind-mounted data root | Accepted (2026-10-13) | Read-only containers, all state under `./data/`, an install-ID interlock, pre-flight backups, and the rebuild-survival e2e as a release gate. |

## Template

Each ADR has these sections: Title, Status, Context, Decision, Options considered, Consequences (positive, negative, mitigations), Verification / revisit triggers, References.
