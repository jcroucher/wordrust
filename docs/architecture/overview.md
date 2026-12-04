# Architecture overview

This is the component-level view of the system described in [`../PLAN.md`](../PLAN.md). The diagrams are in [`diagrams.md`](diagrams.md), and the decisions are recorded in the ADRs ([index](../adr/README.md)).

Evidence tags: **[V]** verified, **[S]** secondary source, **[I]** inference or detail added here that the plan does not fix.

## 1. Shape of the system

One node runs six Compose services (PLAN §14, [diagram b](diagrams.md#b-docker-compose-deployment-topology)):

| Service | What it is | Trust level |
|---|---|---|
| `proxy` | Caddy 2.11: TLS, strangler rules. Optional, because `cms` can serve TLS itself. | Edge. Handles untrusted traffic and holds no state apart from certificates [I]. |
| `cms` | **One Rust binary.** Public render, admin API and SPA, REST, MCP, auth, jobs, deployer, Wasmtime host. `--role web\|jobs` splits roles for scaling. | **Production, trusted.** Holds the production DB credentials and the secrets master key. Hosts untrusted-but-validated guest code inside Wasmtime. |
| `builder` | Rust. Agent loop, git2, orchestration. Owns `/data/site` read-write. | **Semi-trusted.** Talks to the LLM and handles untrusted model output. Never executes repo code (ADR-008). Can't approve its own work. |
| `sandbox` | Rust toolchain + `wasm32-wasip2`, `cms test-host`, Playwright, k6/oha, Playground CLI (from M8). | **Untrusted execution.** No secrets, no production DB. Network limited to preview DBs and `egress`. |
| `postgres` | Production and preview databases, plus the job queue. | Trusted data store. |
| `egress` | Allow-list forward proxy (Smokescreen [I]). | Enforcement point for every outbound connection. |

The seven trust boundaries (PLAN §11) are drawn in [diagram a](diagrams.md#a-components-and-trust-boundaries):

1. Internet → proxy → `cms`
2. `cms` host ↔ Wasmtime guests (WIT imports only)
3. `cms` ↔ `builder` (job queue only; `cms` has no repo write access and no Docker socket)
4. `builder` → `sandbox` (no secrets; preview DBs; egress proxy)
5. Everything → egress proxy → internet
6. `builder` → LLM provider
7. MCP clients → `/mcp` (PAT, later OAuth)

## 2. Inside the `cms` binary

`cms` is a single tokio/axum process. The subsystems below are logical boundaries inside it, not processes. Crate placement is covered in §5.

### 2.1 Router

- **Does:** axum 0.8 + tower middleware. It resolves public paths through an **in-memory compiled radix trie** built from the `routes` table (`path, locale, target_type, target_id, kind, status_code`), and rebuilds the trie when a `NOTIFY` arrives (PLAN §7).
- **Mounts:**
  - public render
  - `/admin` (Vue SPA + admin API)
  - REST
  - `/mcp` (rmcp `StreamableHttpService` as a Tower service [V])
  - `/.well-known/oauth-protected-resource`
- **Route middleware:** `render.page.before` handles redirects, headers and cache tags. It never echoes output (§8.1).
- **Interfaces:** HTTP in; calls into auth, the render pipeline, REST/MCP handlers.

### 2.2 Auth

- **Passwords and sessions:** argon2id, DB sessions (`sessions` table), SameSite cookies + CSRF tokens, password reset. Step-up re-auth for approvals and other sensitive actions (§10.7).
- **WordPress imports:** verifiers for `$wp$2y$`, `$P$` and `$2y$`, rehashing to argon2id on login (§3, §12.1).
- **Permissions:** roles and permission sets live in `site.toml`, and resource-scoped grants live in the `grants` table. The resulting **permission predicates are injected into every core query** (§6.2).
- **Tokens:** MCP PATs live in `mcp_tokens`. In stage 2, `cms` is an OAuth resource server, and the authorization server sits behind an `AuthorizationServer` trait (ADR-010).
- **Approval tokens** are minted here, only from a human admin session that has passed step-up (C11, §11).
- **Trust:** this is the gate for everything else. It is never extended by guests. An `authenticate`-style auth-provider contract is "partial" in the hook map (§8.4).

### 2.3 Object engine

- **Does:**
  - loads the TOML schemas (validated against a JSON Schema)
  - owns the generated per-type tables (`obj_<module>_<type>`) and the shared system tables
  - runs CRUD with optimistic locking (`version`), revisions and the audit log
  - runs the five extension primitives (events, interceptors, filters, commands, queries) defined in §8.1
- **Events** go to `event_outbox` inside the write transaction, then to the job queue (at-least-once delivery).
- **Interceptors** run synchronously in the transaction, against a host-held `tx` handle, with a 5 ms deadline.
- **Interfaces:**
  - to guests: the WIT `cms:host@1` `objects` interface, where `tx` is a host-owned resource (§8.2)
  - to the admin, REST and MCP: commands and queries from `.cms/registry.json`
- **Schema changes are not applied here at runtime.** They arrive as migrations in a release (§6.3).

### 2.4 Query planner

- **Does:** compiles typed queries to parameterised SQL (via a small builder, `sea-query` [I]), injects permission predicates, uses cursor pagination, and batches per request in dataloader style.
- For page renders, it collects every section's **declared queries** and runs them in **one or two SQL round-trips** (ADR-005, §7). This is the main defence against N+1 queries.
- **Gate:** the CI query-plan gate runs `EXPLAIN` on generated queries against seed data ([`../performance.md`](../performance.md#5-database-strategy-and-the-query-plan-gate)).

### 2.5 Render and caching

- **Templates:** minijinja 3 with fuel, a recursion limit, strict undefined and auto-escape. Templates are compiled once per release and cached.
- **Pages:** JSON templates are section lists. Each section declares its cacheability (`public`, `per-role`, `per-user`, `none`).
- **Rich text:** `cms-richtext` renders Tiptap JSON to HTML, golden-tested against `@tiptap/html`.
- **Cache tiers:** full-page, per-section fragment, rich-text HTML and query result. All are tagged by object and type, and invalidated by `LISTEN/NOTIFY` (or Valkey pub/sub when multi-node). Responses carry `ETag`, `Cache-Control` and `Surrogate-Key` headers.
- **Island JS** is served only after review, under a hashed CSP.
- **Trust:** templates are site-repo code but run sandboxed inside minijinja. They can reach data only through declared queries.

### 2.6 Wasmtime host

- **Does:** wasmtime 48.x, the pinned LTS line (§4, R5). Uses the pooling allocator, `InstancePre`, CoW heap images, **one `Store` per invocation**, epoch deadlines (filters 2 ms, interceptors 5 ms), memory caps and `async_stack_zeroing`.
- **Async:** async host functions use `func_wrap_async`, so guests stay synchronous [V].
- **Capability linker:** the linker provides **only the imports the manifest declares**. An undeclared import isn't linked, so instantiation fails. Within `objects`, type-level read/write grants are checked on every call. `http-egress` checks the host allow-list, and `egress` enforces it a second time.
- **Interfaces:** WIT `cms:host@N.x`, with current and previous major supported (ADR-012). Guests export `cms:guest/handlers@1.0.0`. Payloads are `list<u8>` (CBOR or postcard, decided in S1).
- **Trust:** guests are validated (they passed the checks gate and human review) but still treated as untrusted.

### 2.7 Deployer

- **Does:** the eight-step release activation in PLAN §14: verify the approval token and artifact hash, run expand migrations, compile with Cranelift and build `InstancePre`, run shadow smoke and health checks, swap the pointer in a DB transaction, `ArcSwap` the registry on every node via NOTIFY, keep N and N-1 loaded, and auto-roll back on a regression.
- **Crash recovery:** resumes or rolls back half-applied releases at startup from the `migration_runs` journal.
- **Compiles `.wasm` itself.** It never accepts `.cwasm` from outside (`Module::deserialize` is `unsafe` [V]). Compiled output is cached HMAC'd in the host-only `data/cache/cwasm/`.
- **Detail:** [`../ops/releases.md`](../ops/releases.md), [diagram e](diagrams.md#e-deployer-and-release-state-machine).

### 2.8 Jobs

- **Does:** our own Postgres `SKIP LOCKED` queue (~150 lines) plus a `cron` parser, behind a trait so apalis can replace it later.
- **Uses:** retries with backoff, dead-letter, the event outbox dispatcher, scheduled publish, email, backfills (resumable and idempotent), the nightly upload integrity job, and backups.
- Each job records the release id it was enqueued under, and runs against that release (N or N-1).
- `--role jobs` runs this subsystem on its own.
- The same queue carries `cms` ↔ `builder` traffic (TB3) [I: whether builder jobs share the `jobs` table or use a dedicated one is open].

### 2.9 MCP

- **Does:** rmcp 3.5.1 mounted on axum. Implements spec 2026-07-28 (stateless) and the 2025-11-25 `initialize`/session path for clients such as Cursor.
- **Tools and resources** are generated from the command and query registry, annotated (`readOnlyHint`, `destructiveHint`, …), and filtered by the caller's scopes. Destructive tools need an MRTR confirmation (M4).
- **Limits:** MCP can create change requests but can never approve or deploy them (C11). Rate limits apply, and every call goes to the audit log.
- **Detail:** [diagram f](diagrams.md#f-mcp-auth-and-tool-call-flow).

### 2.10 REST

- **Does:** the same command and query registry exposed as REST. Commands and queries are auto-exposed as REST, admin actions, MCP tools and agent tools (§8.1).
- An OpenAPI document is generated with utoipa 6 and drives the typed TypeScript client for the Vue admin.
- An optional read-only `wp/v2` shim is post-MVP [I].

### 2.11 Other in-process pieces

These are mentioned in the plan; their crate placement is [I]:

- the email subsystem (lettre + minijinja templates, queue, dead-letter, delivery log)
- media (uploads, re-encode, on-demand variants, SVG sanitise)
- first-party native modules (`core.*`, `commerce`, `forms`, `seo`, `email`), versioned with core and ejectable to WASM with `cms eject`
- backups and export/import (`cms backup`, `cms export`, `cms import`)
- the startup install-ID interlock ([`../ops/persistence.md`](../ops/persistence.md))

## 3. Outside the `cms` binary

### 3.1 Builder

- **Does:**
  - the Rust agent loop with constrained tools and no generic shell (§10.4)
  - context building
  - git2 worktrees (`cr/<id>`), commits with trailers, drafts branches
  - LLM calls through `cms-llm`
  - creating preview DBs and dispatching sandbox jobs
- **Resumes** interrupted change requests on start (§14).
- **Never executes repo code.** `build.rs`, proc-macros, tests and tooling all run in `sandbox` (§10.2).
- **Write access:** `repo.edit` is allow-listed to `modules/**`, `themes/**`, `schemas/**`, `site.toml` and `docs/**`.

### 3.2 Sandbox

- **Does:** runs jobs for `cargo check/clippy/test`, `cargo build --target wasm32-wasip2`, integration tests in `cms test-host` against preview DBs, Playwright, axe, k6/oha perf runs, island-JS bundling, and (from M8) the Playground oracle.
- **Hardening:** no Linux capabilities, read-only rootfs, seccomp, resource caps, optional gVisor (§11).
- **Inputs:** crates only from the allow-listed mirror (7-day cooldown). A warm per-site `target/` (sccache [I]).

### 3.3 Postgres

- PostgreSQL 17/18, with the major version pinned in compose.
- **Holds:** content, business records, system tables, the job queue, the event outbox, the release pointer, change requests, the audit log and the envelope-encrypted secrets.
- **Interlocks:** the install-ID interlock and the `cms upgrade --postgres` major-upgrade path ([`../ops/persistence.md`](../ops/persistence.md)).

### 3.4 Egress

- All outbound traffic (TB5) goes through it: module `http-egress`, the crate mirror, builder LLM calls [I], and backup off-host targets [I].
- It provides SSRF protection and per-caller allow-lists [I on per-caller granularity].

### 3.5 Proxy

- Caddy handles TLS and surrogate-key-aware caching [I].
- During WordPress cutover it applies the **strangler rules**, sending unmigrated paths to `legacy.<domain>` (ADR-006).

## 4. Request and render path

From PLAN §7 ([diagram c](diagrams.md#c-requestrender-data-flow-with-caching-tiers)):

1. **tokio/axum** accepts the request (via `proxy`, or directly).
2. **Route lookup** in the radix trie: a redirect, a 404, or a target `(type, id)` plus a template.
3. **Auth and session** (cached). For anonymous requests, the **full-page cache** is checked here, with stale-while-revalidate.
4. **Query planning.** The template's declared queries are collected across sections, permission predicates are injected, and the queries are batched into one or two round-trips. Results can come from the query-result cache.
5. **Section render.** For each section, the fragment cache is checked by cacheability class. On a miss, the compiled minijinja template renders, filters run in Wasmtime (10 ms wall-clock deadline, fail open, deterministic order, memoisable per request), and rich-text fields come from the rich-text cache or `cms-richtext`.
6. **Response** with `ETag`, `Cache-Control` and `Surrogate-Key`.

**Writes** (admin, REST, MCP, module commands) go through the object engine instead:

1. Permission check.
2. Transaction opens.
3. Interceptors run (veto or enrich, 5 ms).
4. Write, plus a revision and audit row.
5. `event_outbox` row.
6. Commit.
7. NOTIFY invalidates cache tags.
8. The outbox dispatcher delivers events as jobs.

## 5. Mapping to the cargo workspace (PLAN §16 E1)

E1 fixes the crate list. Which subsystem lives in which crate is [I] unless stated.

| Crate | Contains | Used by |
|---|---|---|
| `cms-core` | router, auth, object engine, query planner, render and caching, deployer, jobs, REST, MCP mount, email, media, first-party native modules [I] | `cms-cli` |
| `cms-host` | Wasmtime config (pooling, epochs, async), WIT `cms:host@N` bindings, capability linker, payload codec, HMAC'd `.cwasm` cache (E9) | `cms-core`, `test-host` |
| `cms-sdk` | guest-side SDK: wraps pinned wit-bindgen 0.62, attribute macros (`#[cms::command]`, `#[cms::on]`, …), native in-memory `Ctx` for `cargo test` (§8.3) | site modules (guest), `cms codegen` output |
| `cms-llm` | Anthropic Messages + OpenAI-compatible clients, streaming, tool use (§10.5) | `builder` |
| `cms-richtext` | Tiptap JSON → HTML renderer, golden-tested against `@tiptap/html` | `cms-core`; WP import transforms [I] |
| `cms-migrate` | schema diff vs `object_types`, DDL generator, expand-only classifier, migration journal (`migration_runs`) (§6.3) | `builder` (generate), `cms-core` deployer (apply) [I] |
| `cms-cli` | the **`cms` binary**: server roles (`--role web\|jobs`), `cms init`, `codegen`, `upgrade`, `rebuild`, `backup`, `export`/`import`, `reset`, `eject`, `contracts diff`, `test-host` subcommand [I] | operators, compose |
| `builder` | the builder service binary: agent loop, git2, sandbox job API, checks-gate orchestration | compose `builder` service |
| `test-host` | the `cms test-host` harness that runs integration tests of WASM modules against preview DBs in the sandbox | `sandbox` |
| `admin/` (Vue 3 + Vite, not a crate) | admin SPA, Tiptap 3 editor, generated TS client | served by `cms` |
| `themes/default` | default theme | bundled with core |

Generated per site, not part of the workspace: the `crates/site-types` crate (`cms codegen`) inside each site repo (§9).

**Open points** ([I]):

- The plan names both a `test-host` crate and a `cms test-host` *binary invocation* (§10.2, §14). We read that as the crate providing a `cms test-host` subcommand, or a separate binary shipped in the sandbox image.
- MCP and the OAuth resource-server middleware are placed in `cms-core`. A separate `cms-mcp` crate would also fit E13.

## 6. Interface summary

| Interface | Between | Format / contract | Versioning |
|---|---|---|---|
| WIT `cms:host@N` / `cms:guest/handlers@N` | `cms-host` ↔ guests | Component Model, `list<u8>` payloads | current + previous major (ADR-012) |
| Command / query / event contracts | modules ↔ core ↔ REST/MCP/agent | `name@major` in `.cms/registry.json` | minor = add optional fields only; `cms contracts diff` in CI |
| Job queue | `cms` ↔ `builder` ↔ jobs | Postgres rows, `SKIP LOCKED` | — |
| Release artifact | builder → deployer | `releases/<sha>/{modules/*.wasm, theme/, registry.json, migrations.lock, manifest.sig}` | bound to commit + approval token |
| REST | admin / external ↔ `cms` | OpenAPI (utoipa) | — |
| MCP | clients ↔ `/mcp` | 2026-07-28 + 2025-11-25 compat | protocol version per request |
| Site repo | builder ↔ Git remote / humans | Git; external commits go through the same gate (ADR-011) | — |

## 7. Further reading

- Performance: [`../performance.md`](../performance.md)
- Operations: [`../ops/docker.md`](../ops/docker.md), [`../ops/persistence.md`](../ops/persistence.md), [`../ops/releases.md`](../ops/releases.md), [`../ops/backups.md`](../ops/backups.md), [`../ops/ci.md`](../ops/ci.md)
- ADRs: [index](../adr/README.md), [ADR-001](../adr/0001-rust-core-wasm-modules.md), [ADR-009](../adr/0009-releases.md), [ADR-010](../adr/0010-mcp.md), [ADR-013](../adr/0013-stateless-images-data-root.md)
