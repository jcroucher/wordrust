# AI-Native CMS ("wordrust", name TBD): Technical Architecture and Phased Development Plan

> This plan responds to `AI_Native_CMS_Project_Overview.md`. Research date: 2026-10-13.
>
> Evidence tags:
> - **[V]** checked against the primary source, a registry, or GitHub data during this session.
> - **[S]** from a secondary source.
> - **[I]** inference or assumption that still needs a spike.
>
> After approval, this plan is expanded into `docs/` in the repo (§19). No product code is written until then.

---

## 0. Context and decisions already made

The brief asks for:

- An open-source, self-hosted CMS that feels familiar to WordPress users from day one.
- An embedded AI software engineer the site owner can talk to, so the site grows through conversation.
- That engineer writes real code: versioned, reviewable, reversible, and still working when AI is offline.
- WordPress migration and an MCP interface.

Decisions confirmed with the user:

| Decision | Choice |
|---|---|
| Stack | **Rust core + WebAssembly component modules written in Rust** (Wasmtime). This was re-evaluated on the evidence after the user pushed back on a TypeScript-only first draft. See ADR-001. |
| Performance priorities | **High traffic** (throughput per core, tail latency) and **dynamic pages** (logged-in, commerce, API traffic that can't be page-cached). |
| Team | Solo developer working with AI coding agents. |
| MCP auth | Scoped personal access tokens (PATs) for the MVP. An OAuth 2.1 authorization server later (M4), behind a swappable `AuthorizationServer` trait: Rust `oauth-as` after a security review, with an Ory Hydra (Go) sidecar as the fallback. |
| Deliverable | `docs/` in this repo. |

### Competitive reality (biggest research finding)

**Cloudflare EmDash** launched 2026-04-01; `emdash@1.2.0` [V].

- MIT-licensed, TypeScript on Astro.
- Each content type is defined in the DB and gets a real SQL table. Content is stored as Portable Text.
- Capability-manifest plugins running in V8 isolates (`workerd`).
- Ships an MCP server and WordPress WXR/REST import.

**WordPress 7.x** now has AI features [V]:

- an Abilities API (6.9)
- a provider-agnostic AI Client (7.0)
- an official MCP adapter

So our differentiation is:

1. **A governed AI software-engineering lifecycle inside the product.** Plan → worktree → sandboxed build/test → diff/preview → human approval → atomic release → rollback. Self-hosted, bring your own model.
2. **Performance and density.** A Rust core with in-process Wasmtime sandboxes: sub-millisecond module calls, high throughput on uncached dynamic pages, small footprint.
3. **A typed object platform.** Business records such as orders and bookings are first-class, not "posts".
4. **Honest, deep WordPress migration.** Deterministic importers for popular plugins' data, AI conversion verified against a real-WordPress oracle, and URL/SEO parity reports.
5. **No vendor cloud dependency.**

EmDash is TypeScript, so building on it is out. Spike S0 becomes a design study: borrow its capability vocabulary, import formats and UX lessons.

---

## 1. Challenges to the brief

| # | Brief assumption | Position | Reasoning |
|---|---|---|---|
| C1 | Rust core is a candidate | **Adopt Rust core and Rust-authored WASM modules** (ADR-001) | The evidence supports it. One backend language. Wasmtime gives per-module isolation inside the process and keeps DB transactions on the host side. Rust scores well on agentic benchmarks when the agent gets compiler feedback (SWE-bench Multilingual: Rust 58.1% vs JS/TS 34.9% [V]). The small footprint is visible to users. **Costs accepted:** about 3–6 extra weeks of ecosystem work, slower edit/compile loops, monthly wit-bindgen churn (a new minor release about every month) [V]. **Still challenged:** Rust doesn't protect the core from AI edits; packaging does (C4). Cached pages are fast in any stack, so Rust's advantage only shows on uncached and dynamic paths, and that is what we benchmark. |
| C2 | "What can AI hot-reload without rebuilding" is the key question | **Reframe** | Principle 4 already forces test → approve → release. The goal is a fast, atomic, reversible *release*. With WASM, that's an in-process swap of the component registry with no restart (ADR-009). Patching code in place without a release is an anti-goal. |
| C3 | The AI builds a shop with payments from a prompt | **Constrain** | Payment, auth and tax code must not be generated per install. These ship as first-party, maintained modules. The AI configures and extends them through contracts. Payments use hosted Stripe Checkout or Payment Element. Being in SAQ-A scope depends on PCI DSS 4.0.1 script-integrity eligibility; this is documented. |
| C4 | The AI may modify core when necessary | **Core is immutable in installs** | Core ships as a signed image or binary. The site repo holds modules, themes, schemas and config. Changes the core needs become upstream proposals. |
| C5 | Arbitrary WP plugin conversion | **Tiered** | **T0:** deterministic data importers (ACF, CPT UI, Yoast, Redirection, CF7). **T1/T2:** AI conversion verified against an oracle. **T3** (WooCommerce, page builders, WPML): a native equivalent plus a data importer. |
| C6 | PHP compatibility runtime | **No production PHP** | PHP runs only as a migration-time **oracle** (WordPress Playground or Docker WordPress inside the sandbox). During cutover, a reverse-proxy strangler sends unmigrated paths to the legacy site. A WP API shim would mean re-implementing WordPress, it would be GPL-encumbered, and the hooks wouldn't behave the same. |
| C7 | Visual edits survive AI regeneration | **Constrain the model** | The visual editor edits only *declared* data: tokens, section/block settings, layout JSON, and scoped overrides keyed by `data-cms-id`. It never edits template source. Contract tests enforce that settings and slots are preserved. Shopify Online Store 2.0 uses the same pattern. |
| C8 | Nontechnical users install via Docker | **Reword** | Compose is the substrate, not the UX. MVP: documented compose plus `cms init`. Later: a one-line installer and marketplace images. A single static binary also makes "download and run" possible. |
| C9 | Generic objects table | **Hybrid: generated per-type tables** (§6) | Real columns, FKs and indexes. `jsonb` for the long tail. Shared system tables for revisions, routes and audit. |
| C10 | RAG/vector DB for agent context | **Not for MVP** | A generated manifest, contract registry, symbol index and ripgrep are enough. |
| C11 | MCP can trigger deploys after approval | **Approval only out-of-band** | MCP can create change requests. Approval tokens are minted only by a human admin session with step-up auth. |
| C12 | SQLite and Postgres from day one | **Postgres only** | Transactional DDL, JSONB/GIN, FTS, `SKIP LOCKED`, replicas for scale. High-traffic goals favour Postgres anyway. SQLite stays a post-MVP option for tiny installs via sqlx. |
| C13 | Guest language | **Rust → `wasm32-wasip2`** (tier 2 since Rust 1.82 [V]) | Small, fast components with strict compiler feedback. **Hedge:** WIT doesn't depend on the guest language, so if S3 shows the agent is unreliable at Rust guests, TypeScript guests (ComponentizeJS, ~8 MB, slower) target the *same* host interfaces and the core doesn't change. |
| C14 | Isolation | **Two layers** | **(1)** Unvalidated code, including `build.rs` and proc-macros (which run at compile time), runs **only** in the `sandbox` container: no secrets, no prod DB, egress denied. **(2)** Validated modules run in Wasmtime: one `Store` per invocation, epoch deadlines, memory caps, and only the imports their manifest declares. Undeclared imports aren't linked, so instantiation fails. The deployer compiles `.wasm` itself and never accepts `.cwasm` from outside, because `Module::deserialize` is `unsafe` and can "trivially be used to execute arbitrary code" [V]. |
| C15 | WordPress breadth before AI | **Walking skeleton first** | Prove the differentiator in a thin end-to-end slice, then widen the CMS. |
| C16 | Every AI feature needs code | **Most features need no compile** | Object types are data files (TOML schemas). Admin CRUD is generated from the schema. Public display is minijinja templates. Rust module code is written only for *behaviour* (validation logic, commands, events, integrations). This keeps most agent loops compile-free and fast. |

---

## 2. Product positioning

**Target users, in order:**

1. Agencies and businesses outgrowing WordPress plugin sprawl or hitting performance limits.
2. Technical site owners who want ownership plus AI velocity.
3. WordPress agencies migrating clients.

**Positioning:** a fast, WordPress-familiar CMS where an AI engineer extends your site with real, tested, reversible code that you own.

**Non-goals (MVP):**

- Running WordPress plugins or themes unchanged
- Multisite
- A plugin marketplace for untrusted third parties
- Multi-region HA
- Handling raw card data
- Pixel-perfect classic-theme conversion
- Local models matching frontier models
- A hosted SaaS

---

## 3. WordPress source audit (summary; full write-up in `docs/research/wordpress-audit.md`)

**Reviewed:**

- `github.com/WordPress/wordpress-develop` trunk `f1364dae` (2026-10-12, `7.2-alpha-63166`, `wp_db_version 61833`) [V]
- stable `7.1.3` (`ab1bc858`, 2026-10-06) [V]
- WooCommerce 11.2.1 (2026-10-09) [V]
- WordPress Importer 0.9.6 [V]
- WP-CLI 2.12.0 [V]
- WordPress Playground / `@php-wasm/node` 3.1.58 [V]
- SQLite Database Integration 3.1.0 [V]

**Licence:** WordPress core is GPLv2-or-later. WordPress.org treats plugins and themes as derivative works [V].

**Key findings [V], with file:line references in the full doc:**

**Bootstrap** (`wp-settings.php`)

- Load order: drop-ins → mu-plugins → network plugins → `muplugins_loaded` (563) → plugins → `pluggable.php` (624), so plugins can override core functions such as `wp_hash_password`.
- Then `plugins_loaded` (642) → `setup_theme` (717) → theme `functions.php` → `after_setup_theme` (769) → `init` (791) → `wp_loaded` (813).
- URL routing uses regex rules stored in the `rewrite_rules` option. Template selection is a fixed conditional chain in `template-loader.php`.

**Hooks** (`class-wp-hook.php`)

- How they work:
  - Integer priority buckets, `ksort`ed, in insertion order within a bucket.
  - `accepted_args` slicing.
  - Nested and re-sorting iteration.
  - Global `$wp_filter` and `$wp_current_filter`.
  - `do_action` is just `apply_filters` with the return value discarded.
- Pain points:
  - Untyped arguments and return values.
  - "Priority wars" between plugins.
  - Dynamic hook names that defeat static analysis.
  - Actions that `echo`, forcing output buffering.
  - No record of which plugin owns a callback.
  - Removing a callback needs the identical callable.

**Schema** (`schema.php`)

- One overloaded `wp_posts` table that also holds revisions, menus, templates, global styles, fonts, changesets and the oEmbed cache.
- EAV meta tables: `meta_value longtext`, with only a `meta_key(191)` prefix index.
- `options.autoload` values: on, off, auto, auto-on, auto-off, plus legacy yes/no.
- PHP-serialized arrays everywhere.

**Roles**

- Stored in the `{prefix}user_roles` option. User capabilities are serialized in usermeta.
- `map_meta_cap()` is roughly an 800-line switch.

**Auth**

- WordPress 6.8+ stores `$wp$2y$…`, which is bcrypt over `base64(HMAC-SHA384(pw, 'wp-sha384'))` (`pluggable.php:2764–2827`). It still verifies phpass `$P$` and plain `$2y$`.
- We verify all three formats and rehash on login, so imported users keep their passwords.
- "Nonces" are reusable 12–24h HMACs.

**Blocks**

- Stored in `post_content` with `<!-- wp:ns/name {json} -->` delimiters.
- Static blocks persist their HTML. Dynamic blocks render on the server.
- Block themes: `theme.json` schema v3, `templates/*.html`, `parts/`. User edits are stored as `wp_template` posts.

**Cron**

- One autoloaded option, triggered by visitor traffic via a loopback request. No retries.

**Plugins**

- Activation, deactivation and uninstall hooks, plus the `Requires Plugins` header (6.5).
- **No migration framework.** Plugins use `dbDelta`.

**AI parity bar**

- Abilities API (`wp_register_ability`, JSON-Schema I/O, `wp-abilities/v1`) and the `wp_ai_client_prompt()` client.

**WooCommerce**

- Order storage (HPOS): `wc_orders`, `wc_order_addresses`, `wc_order_operational_data`, `wc_orders_meta`. HPOS has been the default since 8.2. Legacy `shop_order` posts and a sync mode are still supported.
- Products are posts + meta + `wc_product_meta_lookup`. Attributes are `pa_*` taxonomies.
- Action Scheduler handles background jobs. There are two checkouts (classic and blocks).

### Capability map

| Area | (a) Match for parity | (b) Redesign | (c) Defer | (d) Compat / migration tooling |
|---|---|---|---|---|
| Content | posts, pages, CPTs, statuses, revisions, autosave, scheduling, sticky | typed per-type tables; content as a JSON AST | post formats, links, trackbacks, XML-RPC | WXR importer; block → section converter; shortcode mapper; `wpautop` normaliser |
| Taxonomy | hierarchical and flat, term meta | terms as typed objects | term_group | term ID remap |
| Fields | `register_meta`-style typed fields | declared schema → columns / jsonb | — | meta-type inference; safe PHP unserializer |
| Options | site settings | typed per-module settings | autoload | allow-listed options importer |
| Users / roles | 5 roles, meta-caps, app passwords, reset | roles in config; resource-scoped permissions | `user_level` | `$wp$` / `$P$` / `$2y$` verifiers |
| Auth | login, reset, sessions | argon2id, DB sessions, real CSRF, passkeys / TOTP | — | — |
| Media | library, sub-sizes, srcset, alt | on-demand variants; private media | CDN-offload plugins | fetch, dedupe, URL rewrite |
| Editor | rich blocks, synced patterns | Tiptap JSON inside sections | Gutenberg compat | core-block mapping; unknown → `legacy-html` |
| Themes | templates, parts, global styles, fonts, menus | minijinja + JSON templates + tokens | classic PHP hierarchy, Customizer, widgets | theme.json → tokens; block templates → JSON templates; classic → render-capture |
| Routing | permalinks, redirects, 404, sitemap, feeds | compiled route table | .htaccess | permalink structure → routes; 301 map |
| Hooks | — | typed events / filters / commands (§8) | — | mapping guide (§8.4) |
| Cron / jobs | scheduled publish, email | Postgres queue with retries | — | cron → jobs |
| API | `wp/v2`-like CRUD | one registry → REST + MCP + agent tools | XML-RPC | optional read-only `wp/v2` shim [I] |
| Plugins | install, deps, uninstall | manifest, migrations, capabilities | marketplace | conversion pipeline (§12) |
| Multisite | — | — | defer | import one site of a network |
| AI | Abilities-equivalent registry | commands/queries are the abilities | — | Abilities → manifest hints |

**Migration edge cases to test:**

- **Data encoding:** serialized PHP; utf8 vs utf8mb4 mojibake; zero `post_date_gmt`.
- **URLs and IDs:** absolute URLs in http, https and www variants; `guid`s must stay immutable; ID references in synced patterns and navigation.
- **Content markup:** shortcodes; oEmbed lines; `wpautop`; blocks from missing plugins; dynamic blocks with empty saved HTML.
- **Plugin data:** Elementor / Divi / WPBakery; ACF repeaters; Yoast / RankMath meta; HPOS vs legacy orders.
- **Media:** `-scaled` images; missing sub-sizes; offloaded media.
- **Site-level:** multisite `wp_N_` table prefixes; `sticky_posts`; legacy password hashes.

---

## 4. Technology research summary (full matrices in `docs/research/{technology,rust-ecosystem,wasm-runtime}.md`)

### Core stack

| Need | Choice | Version / licence [V] | Notes / gaps |
|---|---|---|---|
| HTTP | **axum** 0.8.9 + tower + tokio | MIT | de-facto standard |
| SQL | **sqlx** 0.9.0 (Postgres) | MIT/Apache | dynamic queries for generated tables via a small query builder (`sea-query` [I]). Not used for DDL: S2 hand-writes the DDL generator. Still to be evaluated for the query compiler (E03-07) |
| DB | PostgreSQL 17/18 | PostgreSQL | transactional DDL, replicas |
| Module runtime | **wasmtime / wasmtime-wasi 48.x LTS** (latest is 49.0.2, not LTS; see §21) | Apache-2.0 + LLVM exception | A new major release every month, and every 12th release is **LTS (24 months)** [V]. We pin to an LTS line. Async host functions with synchronous guests via `func_wrap_async` [V]. Pooling allocator + `InstancePre` + CoW gives µs-level instantiation (Wasmtime 1.0 measured ~5 µs for SpiderMonkey [V]). Epoch interruption is 2–3× cheaper than fuel [V]. |
| Guest bindings | **wit-bindgen 0.62** (pinned, wrapped by our `cms-sdk` crate) | Apache-2.0 | cargo-component is stalled (last crates.io release 0.21.1, 2025-03-18) [V], so we use plain `cargo build --target wasm32-wasip2` |
| Templates | **minijinja 3.0.0** | Apache-2.0 | sandboxed, `fuel`, auto-escape, strict undefined. **Not** Liquid: `liquid-rust` hasn't shipped a release in 20 months [V] |
| Rich text (admin) | Tiptap 3.31 (Vue) | MIT core | No Rust renderer existed. **S4 closed the gap**: a 334-line prototype matches `@tiptap/html` 3.31.4 byte for byte on 334 golden docs ([S4](research/spikes/s4-render.md)). Productionise in E04-02; per-extension goldens in CI |
| Admin UI | Vue 3 + Vite SPA | MIT | typed client generated from **utoipa 6.0** OpenAPI [V] |
| Sanitising / HTML | ammonia 4.2.3, lol_html 3.0.1, html5ever 0.40.1 | MIT / BSD-3 | lol_html for streaming rewrites (URLs, shortcodes) |
| Auth | argon2 0.6, bcrypt 0.19, webauthn-rs 0.5.5 (MPL-2.0), totp-rs 6.0 | — | write our own `$P$` phpass verifier (crate abandoned) and `$wp$` verifier (~60 lines each) |
| Email | lettre 0.11.23 | MIT | templates in minijinja (MJML optional via `mrml`) |
| Jobs | own `SKIP LOCKED` queue on sqlx (~150 lines) + `cron` parser | — | apalis 1.0 was released 2026-10-12, so it's evaluated later behind a trait [V] |
| Images | `image` 0.25 + `fast_image_resize` 6.1 + `ravif` (AVIF) + `webp` (libwebp) | MIT/BSD | mild gap vs sharp; libvips bindings as an option if needed |
| Search | Postgres FTS → **tantivy** 0.26 later | MIT | tantivy is a Rust advantage |
| Cache | **moka** (in-process) + Postgres `LISTEN/NOTIFY` invalidation; optional Valkey for multi-node | MIT/Apache [I] | see §7 |
| MCP | **rmcp 3.5.1** | Apache-2.0 | Tier-1 since 2026-08-21 [S]. Spec 2026-07-28 with 2025-11-25 compatibility [V]. `StreamableHttpService` mounts on axum [V]. Auth support is client-side only, so we handle resource-server validation ourselves |
| OAuth AS (stage 2) | evaluate **oauth-as** 1.0 behind an `AuthorizationServer` trait; fallback is Ory Hydra (sidecar) | MIT/Apache; Hydra Apache-2.0 | oauth-as is 2 months old with 3 contributors, so it **needs a security review** [V] |
| LLM providers | own thin `cms-llm` crate: Anthropic Messages + OpenAI-compatible (covers OpenAI, Ollama, vLLM, LM Studio); streaming + tool use | — | no official Anthropic Rust SDK; rig/genai are 0.x [V] |
| Git | **git2** 0.21 (libgit2) | MIT/Apache | worktrees, commits, diffs; gix later |
| OpenAPI → TS | utoipa + openapi-typescript | — | — |
| Proxy / TLS | Caddy 2.11 | Apache-2.0 | can be swapped for any proxy; axum serves directly too |
| Egress | Smokescreen [I] | MIT | SSRF protection, allow-lists |
| Supply chain | private crate mirror with allow-list + release cooldown; `cargo-deny`, `cargo-audit`; gitleaks | — | — |
| WP oracle | WordPress Playground CLI / `wordpress` Docker image | GPLv2+ (separate tool) | sandbox only |

### Competitive landscape (full table in `docs/research/competitors.md`)

| Project | What | Licence | Takeaway |
|---|---|---|---|
| EmDash 1.2 | TS/Astro CMS, isolate plugins, MCP | MIT [V] | closest competitor; borrow its capability vocabulary |
| WordPress 7.1 + Abilities + MCP adapter | the incumbent, with AI added on | GPLv2+ [V] | parity bar |
| Payload 3 | TS CMS on Next.js | MIT [V] | acquired by Figma: roadmap risk [S] |
| Strapi 5 / Directus 12 / Ghost 6 | headless / DB-wrapper / publishing | MIT + EE / not OSI (verify MSCL vs BSL) / MIT | Ghost's WP import drops custom fields and CPTs [V] |
| Zed, Shopify Functions, Spin 4.2, wasmCloud 2.10 | Rust/WASM plugin platforms | various | proven model. Lessons: versioned WIT (Zed keeps `since_vN` dirs), binary-size and fuel caps (Shopify: 256 KB, 11M instructions [S]), weak debugging |
| Lovable, Bolt, v0, Dyad | prompt → app | mixed | one-shot generation, no governed lifecycle |
| OpenCode, Codex CLI (Rust), Goose, OpenHands | coding agents | MIT / Apache | Codex CLI's Rust crates are a reference for our loop [I] |

**Rejected:**

- **Gutenberg** — GPL, heavy, assumes the `wp` global.
- **Liquid** — the Rust crate is stale.
- **deno_core / V8 in the core** — two heavy runtimes.
- **TypeScript core hosting WASM** — Node is weak at hosting components.
- **cargo-component** — stalled.
- **Leptos / Dioxus admin** — still 0.x; the editor ecosystem is JS.
- **Directus** — not OSI.

---

## 5. Architecture Decision Records (full text in `docs/adr/`)

### ADR-001: Rust core with Rust-authored WASM component modules

| | **Rust core + Rust WASM modules** | Rust core + TS WASM modules | TS core + process-isolated TS modules | Rust core + embedded V8 | PHP/Laravel |
|---|---|---|---|---|---|
| Backend languages | **1** | 2 | 1 | 2 | 1 |
| Throughput / latency on dynamic pages | **best** | good (guest slower) | moderate | good | moderate |
| Footprint | **smallest** (tens of MB core [I]) | ~8 MB per component | ~0.8–1.2 GB stack [I] | +30–40 MB V8 | moderate |
| Module isolation | **strong, per-module, in-process; host-side transactions** | same | process-level only | isolate-level | weak |
| Agent reliability | **good with compiler loop** [V benchmarks]; WIT is post-cutoff for models, so the SDK hides it | best DX | good | good | good |
| Edit → running time | 1–5 s incremental build [I] + Cranelift compile on deploy | seconds | seconds | ms | ms |
| Ecosystem tax | +3–6 weeks (OAuth AS, Tiptap renderer, LLM client, jobs) | same | lowest | high | low |
| Solo-dev effort | medium-high | medium-high | lowest | high | medium |

**Decision: column 1.**

**Why:**

- The user's priorities are high traffic and dynamic pages.
- Per-module sandboxing inside the process (no IPC, transactions stay on the host side).
- One backend language.
- Strong compile-time feedback for the agent.
- Clear differentiation from EmDash.

**Fallback:** column 2 (TypeScript guests on the same WIT) if S3 fails.

**Rejected:**

- **TypeScript core** — weaker isolation and performance for the stated goals.
- **Embedded V8** — two runtimes.
- **PHP** — invites in-process WordPress compatibility.

**Go / no-go gates (M0):**

- **S1 runtime:**
  - Instantiate + call a module with `InstancePre` and the pooling allocator: p99 ≤ 100 µs.
  - Passing a 50 KB payload across the boundary: ≤ 1 ms.
  - RSS per live instance ≤ 2 MB [I].
  - Cranelift compile of a 1–2 MB component ≤ 2 s.
- **S3 agent:**
  - Using `cms-sdk`, a frontier model builds the Event behaviour module (RSVP with capacity check in a transaction, plus an email event) and passes its tests in ≥ 70% of 10 runs, within 8 build-fix iterations.
  - Warm incremental build ≤ 10 s in the sandbox.
- **If S3 fails:** switch the default guest language to TypeScript (ComponentizeJS). The host and WIT stay unchanged.

**What changes without a platform rebuild:**

| Change | Mechanism | Restart? | Time [I] |
|---|---|---|---|
| Content, menus, media, users | DB write | no | instant |
| Schema-only feature (new type, fields) | TOML schema → generated migration → release | no | seconds |
| Template, section or token change | minijinja templates + assets in a new release; registry swap | no | < 5 s |
| Module behaviour | `cargo build --target wasm32-wasip2` in the sandbox → `.wasm` artifact → deployer compiles with Cranelift and builds `InstancePre` → health check → atomic `ArcSwap` of the release registry; in-flight requests finish on the old release | no | 10–60 s + test time |
| New crate dependency | allow-listed crate mirror (cooldown) → build | no | + build time |
| Core upgrade | new signed image / binary; rolling restart with health checks | yes | 1–3 min |

### ADR-002: Postgres only for MVP (C12)

### ADR-003: Hybrid per-type tables (§6)

### ADR-004: Typed extension contract: events, interceptors, filters, commands, queries (§8)

### ADR-005: One composition model (C7)

- **Themes** are minijinja templates, JSON templates and design tokens.
- **Templates and pages** are ordered *section lists* (`sections: [{type, settings, blocks}]`).
- **Rich text** (Tiptap AST) appears only inside section/block settings and `richtext` fields.
- **WordPress block import** targets sections. Anything unmapped becomes a `legacy-html` block.
- **Data access:** sections call **declared queries**, which core prefetches and batches once per request. This prevents N+1 queries.
- **minijinja** runs with fuel, a recursion limit, strict undefined and auto-escape.
- **Island JS** only after review, served under a hashed CSP.

### ADR-006: No production PHP; Playground oracle + reverse-proxy strangler

| Option | Verdict |
|---|---|
| A. No PHP | **MVP and default** |
| B. PHP-FPM + WordPress API shim | reject: re-implements WordPress, poor hook fidelity, GPL |
| C. Real WordPress sidecar with a data bridge | reject as a runtime. Use it as **(i)** the conversion oracle in the sandbox and **(ii)** a reverse-proxy strangler during cutover |
| D. php-wasm / Playground | **oracle only** — not proven as a production server |

### ADR-007: Licence

- **Core and SDKs:** Apache-2.0.
- **WordPress-derived converted modules:** GPL-2.0-or-later, kept in the user's repo and never bundled into core.
- **Open decision:** AGPL-3.0 for the core.

### ADR-008: Agent architecture

- Our own Rust agent loop in `builder` with constrained tools.
- No generic shell.
- The builder never executes repo code.

### ADR-009: Releases

- A release is an immutable artifact plus a DB pointer.
- Activation is an in-process registry swap.
- Migrations are expand-only.

### ADR-010: MCP

- Uses **rmcp**.
- **Stage 1:** PATs (Claude Code, Cursor, VS Code).
- **Stage 2:** an OAuth 2.1 authorization server (PKCE, RFC 9728 metadata, RFC 8707 resource, RFC 9207 issuer, CIMD first; DCR deprecated in 2026-07-28, optional for backward compatibility; `iss` emitted) built on `oauth-as` behind a trait, with a security review. Hydra sidecar is the fallback.
- S5 verified the 2026-07-28 deltas ([S5 verdict](research/spikes/s5-mcp.md)).

### ADR-011: Human developer path and remote Git

- Optional push/pull to any remote.
- External commits pass the same checks gate and approval before release.
- `cms export` / `cms import` produce and restore a portable bundle (repo + DB dump + uploads).

### ADR-012: WIT versioning

- Host interfaces are packaged as `cms:host@N.x`.
- The host supports the current and previous major (Zed-style `since_vN`).
- Modules declare `contract = "cms@1"`.
- Wasmtime and wit-bindgen are pinned per core release.
- Cross-version CI compiles fixture modules against every supported WIT.

### ADR-013: Stateless images, one bind-mounted data root (§14 "State and persistence")

- No state lives in images or container filesystems.
- Containers run read-only.
- An install-ID interlock blocks "fresh install over existing data".
- Upgrades and rebuilds take a backup first.
- The rebuild-survival e2e is a release gate.

---

## 6. Data architecture

**Three classes of data:**

1. **Editorial content:**
   - statuses (draft, pending review, private, scheduled, published, archived, trash), matching WordPress statuses
   - revisions, autosave, preview tokens
   - locale / translation groups
   - routes
2. **Business records:**
   - no publish workflow
   - append-only audit log
   - strict FKs and constraints
   - idempotency keys
   - per-type soft-delete, retention and PII flags
3. **System configuration:**
   - **Git:** schemas, modules, themes, templates, tokens, enabled modules, roles
   - **DB:** environment settings and encrypted secrets

### 6.1 Schema definition (Git; data, not code)

```toml
# modules/events/schemas/event.toml
id = "events.event"
version = 3
class = "editorial"
label = { one = "Event", many = "Events" }
permissions = { read = "public:published", write = "events.manage" }
routes = { public = "/events/{slug}" }
indexes = [["starts_at", "status"]]

[fields]
title     = { type = "text", required = true, max = 200, searchable = true }
slug      = { type = "slug", from = "title", unique = true }
starts_at = { type = "datetime", required = true, index = true }
ends_at   = { type = "datetime", rules = ["gte:starts_at"] }
venue     = { type = "ref", to = "events.venue", on_delete = "restrict" }
capacity  = { type = "int", min = 0, pii = false }
body      = { type = "richtext" }
tags      = { type = "terms", taxonomy = "core.tag" }
extra     = { type = "json" }   # stored in the jsonb tail
```

- The schema files are validated against a JSON Schema.
- Declarative `rules` cover common validation without any code. Complex validation goes in an interceptor (§8).
- `cms codegen` generates a `site-types` Rust crate (typed structs, field enums, query builders) for guest modules, and TypeScript types for the admin.

### 6.2 Physical model (Postgres)

**Per type: `obj_events_event`**

- `id uuid` (v7)
- `status`, `locale`, `translation_group`, `author_id`
- `created_at`, `updated_at`, `published_at`
- `version int` (optimistic lock)
- generated `search tsvector`
- `ext jsonb`
- one column per scalar field; FK columns
- generated join tables for many-to-many

**Shared tables**

- **Schema and content history:** `object_types` (applied version + hash), `revisions (type, object_id, rev, data jsonb, author, created_at)`, `audit_log`.
- **Routing and taxonomy:** `routes (path, locale, target_type, target_id, kind, status_code)`, `terms`, `term_assignments`.
- **Media, identity and settings:** `media`, `users`, `sessions`, `roles`, `grants`, `settings`.
- **Jobs, releases and migrations:** `jobs`, `event_outbox`, `releases`, `migration_runs`.
- **AI, MCP and secrets:** `change_requests`, `agent_runs`, `ai_usage`, `mcp_tokens`, `oauth_*`, `secrets` (envelope-encrypted).

**Query API**

- Typed, compiled to parameterised SQL.
- Core injects the permission predicates.
- Cursor pagination.
- Batched per request (dataloader-style).
- FTS through `search`; tantivy later.

### 6.3 Schema evolution

- The builder diffs schema files against `object_types` and generates a migration (SQL, plus an optional Rust/WASM data step). The migration is committed.
- **Classifier:**
  - **Additive** — proposed in the plan approval and applied at the deploy approval. Both approvals are required, as in §10.7.
  - **Backfill** — runs as a resumable, idempotent job.
  - **Destructive** — **not allowed in the MVP**.
- **Expand-only MVP:**
  - A rename is add + backfill + an alias in the registry.
  - A drop is *deprecate and hide*.
  - Physical cleanup is a separate admin action, allowed only when no release in the rollback window references the field. It takes a snapshot first.
  - So **code rollback** never requires **DB rollback**, and the UI says so.
- **Mechanics:**
  - Steps run in four phases [V S2]:
    1. **Tx**: one transaction.
    2. **Concurrent**: each step alone, outside a transaction (e.g. `CREATE INDEX CONCURRENTLY`).
    3. **Post**: one transaction for steps that need a concurrent step first (e.g. `ADD CONSTRAINT … USING INDEX` after `CREATE UNIQUE INDEX CONCURRENTLY`).
    4. **Backfill**: resumable batched jobs.
  - Every migration dry-runs against preview data.
  - Steps are journalled in `migration_runs`.
  - At startup the deployer resumes or rolls back half-applied releases, and never activates an incomplete one.

---

## 7. Performance architecture (high traffic and dynamic pages)

**Targets** (proposed; baselined in S6 and enforced in CI from M1) [I]:

| Scenario (2 vCPU / 4 GB, Postgres on the same host, seeded with 10k articles + 1k events) | Target |
|---|---|
| Cached anonymous page | ≥ 15k req/s, p99 ≤ 5 ms |
| Uncached article page (5 sections, 2 declared queries) | ≥ 2k req/s, p95 ≤ 15 ms, p99 ≤ 40 ms |
| Logged-in dynamic page (personalised section + 1 module filter) | ≥ 1.5k req/s, p95 ≤ 20 ms |
| REST/MCP typed query (20 rows) | p95 ≤ 10 ms |
| Module invocation overhead (host → guest → host call), microbenchmark | p99 ≤ 100 µs |
| Module filter call under page load (S6) | p50 ≤ 150 µs, p99 ≤ 2 ms |
| Core RSS under load (excluding Postgres) | ≤ 200 MB |

**Request path:**

1. tokio/axum
2. route lookup (in-memory compiled radix trie from `routes`, refreshed on NOTIFY)
3. auth and session (cached)
4. **query planning**: the template's declared queries are batched into one or two SQL round-trips
5. section render: compiled minijinja templates cached per release; per-section **fragment cache**
6. response with ETag and surrogate keys

**Caching tiers** (each tagged by object and type, invalidated via `LISTEN/NOTIFY`):

1. **Full-page cache** for anonymous traffic.
   - moka in-process; optional Valkey for multi-node.
   - stale-while-revalidate.
   - `Cache-Control` and `Surrogate-Key` headers so a CDN or Caddy can cache too.
2. **Fragment cache per section.** Each section declares its cacheability: `public`, `per-role`, `per-user` or `none`. A logged-in page reuses public fragments and renders only the private ones.
3. **Rich-text HTML cache** per field and version.
4. **Query result cache** for declared queries, with tag invalidation.

**Database:**

- Indexes generated from the schemas.
- Prepared statements and a tuned sqlx pool.
- **CI query-plan gate:** `EXPLAIN` on generated queries against seed data fails on sequential scans over large tables, and on large `Sort` nodes in list queries (S6).
- Read replicas route declared read-only queries (post-MVP).

**Modules on the hot path:**

- `InstancePre` and the pooling allocator.
- One store per invocation; epoch deadlines (filters default to 10 ms wall-clock and fail open; S6 saw legitimate calls trap at 20 ms on a busy host).
- Payloads are handles or compact binary (CBOR via `minicbor-serde`, chosen in S1), not big JSON.
- Heavy work goes to jobs.
- Filters run in deterministic order and can be memoised per request.

**Performance budgets in the checks gate:**

- The agent's change requests run a k6/oha load profile against the changed routes in the sandbox.
- A regression of more than 15% on p95 blocks approval unless the user explicitly overrides it.

**Scale-out:**

- Stateless `cms` nodes behind any load balancer.
- Release artifacts in shared storage (S3-compatible) or replicated by the deployer.
- Postgres primary plus replicas.
- Invalidation over NOTIFY, or Valkey pub/sub.
- Builder and sandbox stay singletons.
- MCP 2026-07-28 is stateless; the 2025-11-25 compatibility path needs sticky sessions (rmcp `legacy_session_mode` defaults on), or rmcp's `session_store` hook backed by Postgres/Valkey [I].

---

## 8. Extension API specification (ADR-004, ADR-012)

### 8.1 Five primitives, typed and versioned

| Primitive | Semantics | Ordering | Errors | Example |
|---|---|---|---|---|
| **Event** | fact delivered after commit via outbox → job queue; at-least-once; idempotent (`event.id`) | unordered; retries with backoff; dead-letter | isolated per listener | `content.<type-id>.published@1` (e.g. `content.events.event.published@1`), `commerce.order.created@1`, `user.registered@1` |
| **Interceptor** | sync, in the transaction (host-held handle), veto or enrich; 5 ms deadline | explicit `before/after` by module id, topologically sorted; cycles or conflicts fail the build | veto → typed domain error | `commerce.order.validate@1`, `content.before-save@1` |
| **Filter** | pure transform `(input) → output` of the same schema; only declared read queries; 10 ms wall-clock deadline (S6) | before/after, then module id | trap → skip + warn (configurable fail-closed) | `navigation.items.transform@1`, `render.content.transform@1` (AST), `seo.meta.transform@1` |
| **Command** | named, permissioned write in a SERIALIZABLE tx, re-run by the host on serialization failure (S3); auto-exposed as REST, admin action, MCP tool and agent tool | single owner | typed result/error | `commerce.order.refund@1` |
| **Query** | named read; cacheable; same exposure as commands | single owner | — | `events.upcoming@1` |

- **Lifecycle phases:** install, migrate, start, stop, uninstall (with a data-retention choice).
- **`render.page.before`** is route middleware (redirect, headers, cache tags), never an echo.

### 8.2 Host interfaces (WIT) and capabilities

```wit
// Abridged. The full draft is in extension-api.md.
package cms:host@1.0.0;

interface types   { record error { code: string, message: string } record invocation { user-id: option<string>, locale: string, release: string } }
interface objects { use types.{error};
  resource tx {
    get: func(type-id: string, id: string) -> result<option<list<u8>>, error>;
    find: func(type-id: string, query: list<u8>) -> result<list<u8>, error>;
    count: func(type-id: string, query: list<u8>) -> result<u64, error>;
    create: func(type-id: string, data: list<u8>) -> result<string, error>;
    update: func(type-id: string, id: string, patch: list<u8>, expected-version: u32) -> result<_, error>;
    delete-where: func(type-id: string, query: list<u8>) -> result<u64, error>;
  }
}
interface email  { send: func(template: string, to: string, data: list<u8>) -> result<_, error>; }
interface jobs   { enqueue: func(name: string, payload: list<u8>, run-at: option<u64>) -> result<_, error>; }
interface http-egress { fetch: func(req: list<u8>) -> result<list<u8>, error>; }  // allow-listed hosts only
interface settings { get: func(key: string) -> option<list<u8>>; }
interface log    { emit: func(level: u8, msg: string, fields: list<u8>); }

// Separate package, so cms:host does not depend on the guest (no cycle).
package cms:guest@1.0.0;
interface handlers { use cms:host/types@1.0.0.{error, invocation}; use cms:host/objects@1.0.0.{tx};
  // The host opens the transaction and passes it in. Commands, interceptors, event handlers, jobs and lifecycle phases get a
  // read-write tx scoped to the invocation. Filters and queries get a read-only tx.
  on-event: func(inv: invocation, tx: borrow<tx>, name: string, payload: list<u8>) -> result<_, error>;
  run-command: func(inv: invocation, tx: borrow<tx>, name: string, input: list<u8>) -> result<list<u8>, error>;
  run-query: func(inv: invocation, tx: borrow<tx>, name: string, input: list<u8>) -> result<list<u8>, error>;
  run-filter: func(inv: invocation, tx: borrow<tx>, name: string, input: list<u8>) -> result<list<u8>, error>;
  run-interceptor: func(inv: invocation, tx: borrow<tx>, name: string, draft: list<u8>) -> result<list<u8>, error>;
  run-job: func(inv: invocation, tx: borrow<tx>, name: string, payload: list<u8>) -> result<_, error>;
  lifecycle: func(phase: string) -> result<_, error>;
}
world module {
  import cms:host/objects@1.0.0; import cms:host/email@1.0.0; import cms:host/jobs@1.0.0;
  import cms:host/http-egress@1.0.0; import cms:host/settings@1.0.0; import cms:host/log@1.0.0;
  export handlers;
}
```

- **Capabilities are enforced structurally.** The linker only provides the imports a manifest declares. Within `objects`, the host checks type-level read/write grants on every call. `http-egress` checks the host allow-list, and the egress proxy enforces it a second time.
- **Payloads** are `list<u8>`, encoded with the `site-types` serde structs (format chosen in S1). The WIT stays stable while site schemas evolve.

### 8.3 Manifest and guest code

```toml
# modules/events/module.toml
id = "events"
version = "1.4.0"
contract = "cms@1"
license = "Apache-2.0"
requires = { core = "^1.2", modules = { media = "^1" } }
capabilities = ["objects:events.*:rw", "objects:core.user:r", "email:send", "jobs", "http:api.mapbox.com"]
provides = { object_types = ["events.event", "events.venue", "events.rsvp"], commands = ["events.rsvp@1"], queries = ["events.upcoming@1"] }
subscribes = { events = ["user.deleted@1"], filters = [{ name = "navigation.items.transform@1", after = ["core.menus"] }] }
admin = { nav = [{ label = "Events", object_type = "events.event" }] }
theme = { sections = ["sections/upcoming-events.jinja"] }
origin = { kind = "ai", change_request = "cr_01J…" }
```

```rust
// modules/events/src/lib.rs
use cms_sdk::prelude::*;
use site_types::events::{Event, Rsvp, rsvp};

#[cms::on("user.deleted@1")]
fn on_user_deleted(e: UserDeleted, ctx: &Ctx) -> Result<()> {
    ctx.objects::<Rsvp>().delete_where(rsvp::user_id.eq(e.user_id))
}

#[cms::command("events.rsvp@1", permission = "authenticated")]
fn rsvp(input: RsvpInput, ctx: &Ctx) -> Result<RsvpOutput> {
    ctx.tx(|tx| {
        let ev: Event = tx.get(input.event_id)?.ok_or(err!("not_found"))?;
        let taken = tx.count::<Rsvp>(rsvp::event_id.eq(ev.id))?;
        ensure!(ev.capacity.map_or(true, |c| taken < c), "event_full");
        let id = tx.create(Rsvp { event_id: ev.id, user_id: ctx.user_id()?, ..Default::default() })?;
        ctx.jobs().enqueue("events.send-confirmation", &id)?;
        Ok(RsvpOutput { id })
    })
}
```

- **Synchronous guest code.** The host does async I/O behind `func_wrap_async` and fibers [V], so the agent never writes async or lifetime-heavy Rust.
- **Native unit tests.** `cms-sdk` provides a native in-memory `Ctx`, so the same module can be unit-tested natively with `cargo test`. That gives fast, debuggable tests, and only integration tests run as WASM in the test host.
- **Registry.** `.cms/registry.json` is generated at build time. It lists every contract, its schema, its providers and subscribers, and its docs. The agent, MCP and the admin "Developer → Contracts" page all read it.
- **Versioning.** Contracts are `name@major`. A minor version may only add optional fields. Deprecations get at least two core minor releases. `cms contracts diff` runs in CI.
- **Observability.**
  - Tracing spans per invocation, attributed to the module.
  - Structured logs per module.
  - WASM coredumps on trap, captured in the sandbox.
  - A hook inspector (post-MVP).

### 8.4 WordPress hook mapping (examples; full table in docs)

| WordPress | Native | Fidelity |
|---|---|---|
| `init`, `plugins_loaded` | module `start` lifecycle | good |
| `save_post`, `save_post_{type}` | `content.<type>.saved@1` event, or the `content.before-save@1` interceptor | good (semantics chosen explicitly) |
| `transition_post_status`, `publish_post` | `content.<type>.published@1` | good |
| `the_content` | `render.content.transform@1` on the AST, or a custom node renderer | partial: HTML-regex filters must be rewritten |
| `pre_get_posts` | `content.query.scope@1` filter on a typed query AST | partial: by-reference mutation of `WP_Query` doesn't map |
| `wp_enqueue_scripts` | declarative `assets` | good |
| `admin_menu`, `add_meta_box` | manifest `admin.nav`, schema field groups | good for CRUD |
| `rest_api_init` + `register_rest_route` | command / query (REST generated automatically) | good |
| `template_redirect` | route middleware | good |
| `wp_head`, `wp_footer` | typed theme slot contributions | good |
| `user_register` | `user.registered@1` | good |
| `authenticate` | auth-provider contract | partial |
| `wp_schedule_event`, `cron_schedules` | `jobs` with cron syntax | good |
| `woocommerce_before_calculate_totals`, `woocommerce_cart_calculate_fees` | steps in `commerce.pricing.pipeline@1` | partial |
| `woocommerce_payment_gateways` | `commerce.payment-provider@1` | partial (hosted providers only) |
| `gettext` | i18n catalogue overrides | partial |

**Cannot be mapped faithfully:**

- `all` (replaced by tracing)
- pluggable function overrides
- `query`, `posts_where`, `posts_clauses`, `posts_join` (raw SQL string mutation)
- `echo` / output buffering, or mutation of globals (`$post`, `$wp_query`, `$wp_rewrite`)
- side effects in `shutdown`
- `option_{name}` / `pre_option_*` arbitrary overrides
- tricks that depend on `wp_loaded` ordering
- hook names computed at runtime without bound

---

## 9. Module and theme formats

```
site/                                  # one Git repo per install (/data/site)
  site.toml                            # enabled modules, active theme, locales, roles/permission sets
  Cargo.toml                           # workspace for site modules (members = modules/*)
  AGENTS.md
  schemas/                             # site-level object types (TOML)
  modules/<id>/{module.toml, Cargo.toml, src/, schemas/, migrations/, sections/, tests/, README.md}
  themes/<id>/{theme.toml, tokens.json, templates/*.json, sections/*.jinja, blocks/*.jinja, layouts/, snippets/, assets/, locales/, overrides.json}
  crates/site-types/                   # generated by `cms codegen` (committed)
  docs/adr/
  .cms/{registry.json, manifest.json, lock}
  .gitignore                           # uploads/, .env*, *.sql, target/
```

**First-party modules** (`core.*`, `commerce`, `forms`, `seo`, `email`):

- Native Rust in the core binary, versioned with core.
- Their source is available read-only in the agent's context.
- `cms eject <module>` turns one into a site-owned WASM module.
- `cms upgrade` runs the site's tests against the new core in the sandbox before switching.

**Admin:**

- **MVP:** screens generated from schemas (list, edit, filters, command actions).
- **Post-MVP:** custom components run in a sandboxed iframe on a separate origin, with a postMessage bridge limited to the module's capabilities.

**Themes:**

- `tokens.json` holds colour, type, spacing, radii and breakpoints. WordPress `theme.json` maps onto it.
- JSON templates are lists of sections.
- Each section file declares a `{% schema %}`-equivalent front-matter block: settings, blocks, slots and **cacheability**.
- `overrides.json` holds visual-editor styles.
- Optional island JS is bundled at build time in the sandbox.

---

## 10. AI agent design (ADR-008)

### 10.1 Change-request lifecycle

```
chat → intake (≤3 focused questions) → context build → PLAN (impact, files, schema diff, capabilities, compile-needed?, cost est.)
 → [approve plan] → worktree cr/<id> + preview DB (schema + synthetic seed; optional PII-masked subset)
 → implement loop (edit → sandbox job: cargo check/clippy/test native → wasm build → integration tests in test host; ≤8 iterations)
 → checks gate (clippy -D warnings, tests, contract tests, migration dry-run, cargo-deny/audit, gitleaks, axe, perf budget)
 → preview URL + plain-language diff + test/perf report + migration class + capability diff
 → [approve + step-up; deployer verifies approval token] → merge commit (trailers: Change-Request, Agent, Model, Tests)
 → release (§14) → monitor 10 min → auto-rollback of code pointer on health/error-rate regression
```

### 10.2 Execution and data rules

- **The builder never executes repo code.** `build.rs`, proc-macros, tests and build tooling all run as jobs in the `sandbox`.
  - The sandbox has the Rust toolchain, the `wasm32-wasip2` target and a warm per-site `target/` directory (sccache [I]).
  - Crates come from the **allow-listed mirror only**.
  - It runs a `cms test-host` binary against preview DBs.
- **Concurrency:** change requests queue FIFO, one sandbox job per change request by default.
- **Preview data:**
  - Synthetic seed by default, with an optional masked subset.
  - A full production clone (`pg_dump`/restore) is used only for builder-run migration dry-runs, which return counts, timings and errors only.

### 10.3 Context retrieval

Assembled per task within a token budget:

- `.cms/registry.json` and `manifest.json`
- `AGENTS.md` and module READMEs
- relevant ADRs
- the **pinned `cms-sdk` docs and WIT files**: post-cutoff APIs need them in context (RustEvo²: 56% → 32.5% success on post-cutoff APIs; RAG +13.5 points [S])
- a tree-sitter symbol index and ripgrep
- recent change requests touching the same files
- redacted logs

A drift check compares the manifest with code and docs.

### 10.4 Tools (no generic shell)

- Wire names use underscores (`repo_read`), because providers reject dots in tool names (S3); the dotted names below are aliases.
- **Read:** `repo.read`, `repo.search`, `repo.symbols`, `registry.lookup`, `schema.describe`, `logs.query` (redacted), `content.sample` (synthetic or masked).
- **Write:** `repo.edit`, allow-listed to `modules/**`, `themes/**`, `schemas/**`, `site.toml`, `docs/**`. Also `schema.propose` and `deps.add` (allow-listed; needs approval).
- **Execute** (sandbox jobs): `checks.run`, `build.run`, `preview.build`, `preview.request`, `browser.screenshot`, `perf.run`.
- **Diagnose:** `jobs.inspect` (dead-letter, retries), `email.deliveries` (status only), `health.report`.
- **Control:** `user.ask`, `plan.submit`, `cr.submit`.

### 10.5 Providers

- Implemented in `cms-llm`:
  - Anthropic Messages
  - OpenAI-compatible endpoints: OpenAI, Ollama, vLLM, LM Studio
- **Secrets** are encrypted and never placed in the model context.
- **Cost:**
  - a cost meter and budget cap per change request
  - a data-exposure panel showing what goes to the provider
- **Model quality:** the agent eval publishes a score per configured model, and the UI warns when a model scores low.

### 10.6 Prompt-injection posture

**Untrusted inputs:**

- repo files and imported plugins or themes
- fetched pages, content and logs
- MCP inputs

**Defences:**

- A **quarantined reader**: a tool-less call with schema-constrained JSON output.
- Capability-limited tools and an egress allow-list.
- No access to secrets.
- Edits are confined to a worktree.
- Human approval, with the capability and permission diffs shown prominently.

### 10.7 Autonomy policy

| Autonomous | Needs approval | Always human + step-up | Never |
|---|---|---|---|
| read, plan, edit the worktree, run sandbox checks, preview, docs | merge/deploy, any migration, new crate, new capability or egress domain, sending to real recipients, bulk content edits | roles/permissions, payment/auth config, secrets, backup restore, physical column cleanup | edit core, shell, read secrets, disable checks, force-push, accept `.cwasm` |

---

## 11. Security architecture and threat model (`docs/security/threat-model.md`)

### Trust boundaries

1. Internet → proxy → `cms`
2. `cms` host ↔ Wasmtime guests (WIT imports only)
3. `cms` ↔ `builder` (job queue; `cms` has no repo write access and no Docker socket)
4. `builder` → `sandbox` (no secrets; preview DBs; egress proxy)
5. Everything → egress proxy → internet
6. `builder` → LLM provider
7. MCP clients → `/mcp` (PAT, later OAuth)

### Mitigations

**Insecure generated code**

- The checks gate runs clippy, tests, `cargo-deny`/`cargo-audit` and Semgrep rules [I].
- Guests can only reach declared imports.
- Human review before release.

**Supply chain**

- Crate mirror with an allow-list and a 7-day release cooldown.
- Lockfile committed.
- Signed core images (post-MVP: cosign + SBOM).
- Wasmtime pinned to an LTS line.

**Code execution / escape**

- Unvalidated code runs only in the hardened `sandbox` container: no Linux capabilities, read-only rootfs, seccomp, resource caps, optional gVisor.
- Wasmtime guards validated modules (memory isolation, epochs, `async_stack_zeroing` with pooling [V]).
- The deployer compiles `.wasm` itself and HMACs the cached `.cwasm` in a directory only the host can write.

**Malicious imported plugins and themes**

- PHP runs only inside the oracle sandbox, on fixture data, with no egress.
- Zip-slip protection and size limits on uploads.

**Data**

- Permission predicates are enforced in core queries.
- Resource-scoped grants.
- PII flags drive masking and keep PII out of LLM context.
- Secrets are envelope-encrypted, and the install wizard forces a key backup. Losing the key loses only the secrets.

**Web**

- minijinja auto-escape, CSP nonces/hashes.
- SameSite cookies + CSRF tokens.
- Parameterised SQL only; no raw-SQL capability.
- Rate limits.
- Upload sniffing and SVG sanitising.
- SSRF blocked at the egress proxy.

**Public abuse**

- Honeypot and time-trap; optional captcha module.
- Email verification for registration.
- Per-IP and per-account limits.

**Releases**

- Approval tokens are minted only by step-up human sessions. A compromised builder can't self-approve.
- The artifact hash is bound to the approved commit.

**Audit**

- Append-only: auth, approvals, releases, migrations, MCP calls and agent tool calls.

---

## 12. WordPress migration and conversion

### 12.1 Site migration pipeline

```
Source (WXR | REST+app password | DB dump+uploads | live install w/ permission)
 → Inventory → Mapping plan (CPT→type, meta→field, plugin data→T0 importer; UI-editable)
 → Dry run into staging DB → transforms (blocks→sections/AST; unknown→legacy-html; shortcodes→mappers or flagged;
   wpautop; URL rewrite via lol_html; ID remap) → media fetch/dedupe/variants
 → Parity tests (old vs new: status, title, canonical, meta desc, h1, links, images, redirects, forms, axe diff, Lighthouse delta, optional visual diff)
 → Report (per URL) → Cutover (delta import, DNS switch, legacy.<domain> kept; strangler for unmigrated paths; cut-back = DNS revert)
```

- **Users:** WXR contains no password hashes, so they come from a DB dump or CSV. Verify `$wp$2y$`, `$P$` and `$2y$`, then rehash to argon2id. Otherwise send a reset email (opt-in).
- **Safe PHP unserializer:** a vendored `php_serde` fork. Scalars, arrays and stdClass only; never objects; fuzzed.
- **Acceptance criteria (basic editorial site):**
  - 100% of published posts, pages and attachments imported.
  - 100% of URLs return 200 or 301.
  - Titles and meta descriptions match.
  - 0 broken internal links.
  - Every unsupported block or shortcode is listed in the report.

### 12.2 Theme conversion

- **Block themes:**
  - `theme.json` → tokens.
  - `templates/*.html` and `parts/` → JSON templates and sections.
  - Patterns → section presets.
- **Classic themes:** render-capture, then the AI produces an original minijinja theme. The original assets are reused only if the licence allows it and the user confirms.
- Both produce a compatibility report.

### 12.3 Design-from-URL

1. Fetch public pages only, in the sandbox browser, honouring robots.txt.
2. A quarantined model extracts abstract attributes (grid, spacing, palette roles, type pairing, component inventory) as JSON.
3. Generate an original theme.
4. Never copy images, logos, text or verbatim CSS.
5. Run a trademark/impersonation check.
6. Ask the user for rights-cleared assets.

### 12.4 Plugin conversion

**Oracle**

- Playground CLI runs in the sandbox with a Blueprint fixture.
- It records HTTP responses, DB diffs, emails and cron effects as goldens.
- The generated module must pass the goldens.

**Licensing gate**

- **Detect and attest:** detect the plugin's licence; the user attests their rights.
- **GPL plugins:** source-informed conversion, output under GPL-2.0-or-later with attribution.
- **Unknown or proprietary plugins:** spec-only clean room (agent A writes a spec from docs and black-box behaviour; agent B implements without source access; logs retained), or decline.
- **Never** reimplement licence checks or paid-service access.
- **Trademarks** are stripped.

| Tier | Strategy | Representative plugins | Success metric |
|---|---|---|---|
| T0 data | deterministic importer (native Rust) | ACF, CPT UI, Yoast / RankMath, Redirection, CF7 (+ Flamingo) | 100% mapped or reported |
| T1 simple | AI conversion | Hello Dolly, a shortcode plugin (e.g. Table of Contents Plus), Simple Custom Post Order | ≥ 95% goldens, ≤ 1 manual fix |
| T2 medium | AI + oracle | Redirection behaviour, an SMTP-settings plugin, a small custom-table plugin, a REST plugin | ≥ 80% goldens + gaps reported |
| T3 complex | native module + data importer | WooCommerce, Elementor, WPML / Polylang, The Events Calendar | data parity; features via native modules |

### 12.5 Commerce (M9)

- **First-party `commerce` module** (native Rust): products, variants, inventory, carts, orders, customers, tax rules plus a provider hook, shipping, discounts, emails.
- **Payments:** a Stripe Checkout / Payment Element provider contract.
- **Money and webhooks:** integer minor units; idempotent webhooks.
- **WooCommerce importer:** reads HPOS and legacy storage, products, variations and `pa_*` attributes, customers, coupons, and order history.
- **Verification:** golden totals checked against a WooCommerce oracle.
- **Performance:** cart and checkout are dynamic-page targets (§7).

---

## 13. UX flows (wireframe descriptions in `docs/ux/`)

**Admin shell**

- Left nav: Dashboard, Content (per type), Media, Menus, Appearance, Modules, Users, Settings, **Developer** (Changes, Releases, Contracts, Logs, Health, Performance).
- Persistent right-hand AI panel.

**Change request card**

- Plan, impact, capability diff, a "compile needed?" badge, and a cost estimate, with [Approve plan].
- Live steps and checks.
- Responsive preview.
- Diff grouped by module, with a plain-language summary per hunk.
- Test and perf report; migration badge.
- [Request changes] / [Approve & deploy] (with re-auth).

**Visual editor**

- Element picker that maps to a section, block or token.
- Settings plus a Style tab for scoped overrides.
- Breakpoints, undo/redo.
- "Ask AI" scoped to the selection.
- Publish creates a commit and a theme release.

**Git and releases timeline**

- Commits with change request, author/agent, tests, perf and deploy status.
- [Revert] creates a new change request; [Roll back release] repoints to the previous release.
- A banner explains that data isn't rolled back, with a link to backups.

**Migration wizard:** Source → Inventory → Mapping → Dry run → Report → Cutover.

**Plugin converter:** Upload → Licence and rights → Inventory/spec → Oracle scenarios → Progress → Goldens report → Change request.

**Install wizard:** Site → Admin → Theme → AI provider (optional) → Key backup → Done.

---

## 14. Docker, CI/CD and self-hosting

### Compose services (single node)

| Service | Role |
|---|---|
| `proxy` | Caddy: TLS, strangler rules. Optional; `cms` can serve TLS itself. |
| `cms` | One Rust binary: public render, admin API/SPA, REST, MCP, auth, jobs, deployer, Wasmtime host. Roles can be split with `--role web\|jobs` to scale. |
| `builder` | Rust: agent loop, git2, orchestration. Owns `/data/site` read-write. Never executes repo code. |
| `sandbox` | Rust toolchain + `wasm32-wasip2`, `cms test-host`, Playwright, k6/oha; Playground CLI from M8. Network limited to `pg-preview` and `egress`. No secrets. |
| `postgres` | Production database only. |
| `pg-preview` | A separate, ephemeral Postgres instance for preview and dry-run databases. The sandbox can reach only this instance, never production. |
| `egress` | Allow-list proxy. |

### State and persistence: rebuilds must never lose changes or uploads (hard requirement)

**Principle.** Images and containers are disposable and hold no state. Rebuilding, recreating, pulling or upgrading any image must never touch data. All state lives under a single **data root** on the host.

**Data root**

- A **bind mount** at `./data/` by default; the path is configurable. Named volumes are not used.
- Bind mounts survive even `docker compose down -v`. They are also visible and easy to back up.

**Read-only containers**

- Every service runs with a read-only root filesystem (`read_only: true`), with `tmpfs` for `/tmp`.
- Code that tries to write state outside the data root fails loudly in dev and CI, instead of silently losing data on the next rebuild.

| State | Location | Survives rebuild/recreate | Backed up | If lost |
|---|---|---|---|---|
| Content, users, settings, change requests, audit | `data/postgres/` | yes | nightly `pg_dump` + pre-upgrade dump | restore from backup |
| **User uploads** (originals) | `data/uploads/originals/` (content-addressed, or S3) | yes | restic nightly | restore from backup |
| Image variants | `data/uploads/variants/` | yes | no | regenerated on demand |
| **AI and visual changes** (site Git repo, incl. committed history) | `data/site/` | yes | restic nightly + optional auto-push to a remote | restore from backup or remote |
| **In-progress change requests** (worktrees + agent run state) | `data/site/.worktrees/` + `change_requests`/`agent_runs` tables | yes; the builder resumes interrupted runs on start | yes (with repo/DB) | the change request is marked interrupted; the user can resume or discard |
| Visual-editor drafts | DB plus draft commits on `drafts/<user>` branches (never only in browser storage) | yes | yes | — |
| Releases (immutable artifacts) | `data/releases/<sha>/` | yes | yes | can be rebuilt from the repo at that commit |
| Compiled `.cwasm` cache | `data/cache/cwasm/` (host-only, HMAC) | yes | no | recompiled from `.wasm` |
| Crate mirror, `target/` build cache | `data/cache/{crates,target}/` | yes | no | refetched or rebuilt (slower, no data loss) |
| Secrets + master key | `data/secrets/` (0600) | yes | **separate** key backup, forced in the install wizard | the master key is unrecoverable by design; re-enter provider/SMTP secrets |
| Backups | `data/backups/` + optional off-host target (S3/SFTP) | yes | — | — |
| Sandbox / preview DBs | ephemeral | not needed | no | recreated |

**Safety interlocks**

- **Install identity check.**
  - Each of `data/postgres`, `data/site` and `data/uploads` carries an `install_id` marker. The same ID is stored in the DB.
  - On startup, `cms` **refuses to run the setup wizard or initialise** if any of these is the case:
    - one store is empty while another is populated (e.g. a fresh DB volume next to an existing repo)
    - the IDs don't match
    - the data root isn't a mount
  - This prevents the classic "rebuild created a fresh install on top of my data" accident.
- **Pre-flight before any upgrade or rebuild.**
  - `cms upgrade` and `cms rebuild` take an automatic `pg_dump` and a repo bundle before pulling or recreating.
  - Postgres major versions are pinned in the compose file. A major change goes through `cms upgrade --postgres`, which does dump, new major, restore, then verify. It never just swaps the image.
- **Fixed UIDs/GIDs in all images**, so file ownership in the data root stays valid across rebuilds.
- **Destructive commands are explicit.**
  - Docs and `cms` warn that only deleting `./data/` destroys data.
  - `cms reset` requires typing the site name and takes a final backup first.
- **Uploads are written atomically.** Write to a temp file in `data/uploads/.incoming`, fsync, rename, then commit the DB row. A nightly integrity job reconciles DB rows against files and reports orphans or missing files.
- **Dev mode follows the same rules.** Source code is bind-mounted separately from `./data/`, so rebuilding the dev image never touches site data.

**Footprint targets** [I, measured in S6]:

- `lite` (no AI: `cms` + `postgres`) runs on 1 GB.
- AI-enabled needs 4 GB. Rust builds are memory-hungry, so sandbox jobs are queued.

### Releases

A release is `releases/<sha>/{modules/*.wasm, theme/, registry.json, migrations.lock, manifest.sig}`.

**Deployer (inside `cms`):**

1. Verify the approval token and the artifact hash.
2. Run expand migrations.
3. Compile components with Cranelift and build `InstancePre`.
4. Run smoke and health checks in shadow mode.
5. Swap the pointer in a DB transaction.
6. `ArcSwap` the release registry on every node (NOTIFY).
7. Jobs and events record their release id and run against it (N and N-1 kept loaded).
8. Auto-rollback on a health or error-rate regression.

The rollback window is the last 5 releases [I] and can be configured. The `cms` process keeps the current release (N) and the previous one (N-1) loaded.

### Core upgrades

`cms upgrade`:

1. Run the site tests against the new core in the sandbox.
2. `pg_dump`.
3. Pull the signed image.
4. Run core migrations (expand-only per minor).
5. Rolling restart.
6. Revert automatically on failure.

### Backups

- Nightly `pg_dump` plus restic (uploads + repo), local and/or S3.
- Snapshot before any physical cleanup.
- `cms backup verify` and a CI restore drill.

### Portability

`cms export` / `cms import`.

### Our CI

- **Checks:** fmt, clippy, unit and integration tests (Postgres), WIT cross-version fixtures, the Tiptap renderer golden tests.
- **e2e (Playwright):**
  - the install wizard
  - publishing
  - an AI change using a **recorded-LLM fixture**
  - MCP with a PAT
  - WXR import
- **Performance:** the perf suite runs against the §7 targets; a regression is a failure.
- **Rebuild-survival e2e** (required, runs on every core PR):
  1. Install the site.
  2. Create content and upload media.
  3. Deploy an AI change (recorded LLM).
  4. Start a second AI change and leave it mid-flight.
  5. Save a visual-editor draft.
  6. Run `docker compose build --no-cache` + `up -d --force-recreate`, then `down` + `up`, then `down -v` + `up`.
  7. Assert that everything is intact: content, files byte-identical, Git history, release pointer, the draft, and the in-flight change request resumable.
  8. Separately, assert that starting with an empty DB next to a populated repo **refuses** to initialise.
- **Builds:** multi-arch image builds.

---

## 15. Phased roadmap (solo + AI agents; ~30 productive hours/week; ranges, not dates)

**Critical path:** M0 gates → M0.5 skeleton → M1 widen → M2 harden → M5 import → MVP. M4 (OAuth) runs in parallel with M5.

| Phase | Scope | Est. |
|---|---|---|
| **M0 Spikes** | **S0** EmDash design study. **S1** Wasmtime host: `cms:host@1` draft, pooling + `InstancePre`, async host fns, tx resource, payload format, compile and RSS (**gate**). **S2** TOML schema → DDL + expand-only classifier + codegen. **S3** agent loop with `cms-llm` + `cms-sdk`, writing the Event behaviour module (**gate**; fallback TS guests). **S4** minijinja sections + JSON templates + Tiptap Rust renderer. **S5** rmcp + PAT with Claude Code / Cursor / VS Code; re-verify auth deltas. **S6** perf harness and baseline. | 4–6 wk |
| **M0.5 Walking skeleton** (demo items 3–6 + 7 thin) | `cms` binary + Postgres; Article type; one theme; schema-driven Vue admin; password auth + re-auth step-up; site repo, builder, sandbox jobs; agent builds Event (schema + template + behaviour module) → diff/approve → release swap → failing release auto-rolls back; MCP PAT create/publish; compose (`deploy/compose.yml`) | **~24–26 wk** after thinning (sum of the [SK] task cards; 25–27 wk as first specified, 10–13 wk top-down). See §21 |
| **M1 Widen CMS** (items 1–2) | install wizard; email subsystem; reset; optional registration + verification; roles; Page type; revisions/scheduling/trash/preview; taxonomies; media + variants; menus; routes/redirects/sitemap/RSS/SEO; domain change flow; settings; default + second theme; REST; FTS; caching tiers (§7); backups + export/import; updates UI (notify) | 12–16 wk |
| **M2 Harden lifecycle** | all 5 primitives + registry docs; egress proxy; crate mirror + cooldown; checks gate incl. perf budget; backfill jobs + migration journal + crash recovery; masked preview; remote Git + external-commit gate; cost meter; quarantined reader; 10-task agent eval; diagnose tools; WIT cross-version CI | 7–10 wk |
| **M5 WP import (basic)** (item 8) | WXR + uploads, users + hash verify, block → section transforms, shortcodes, URL map, parity crawler, report | 5–7 wk |
| **M4 MCP OAuth** (parallel) | `oauth-as` evaluation + security review (or Hydra), CIMD (DCR optional), scopes ↔ permissions, MRTR confirmations, rate limits, audit | 4–6 wk |
| **= MVP** (brief §14 items 1–8) | first *differentiated* demo at the end of M0.5: **~28–32 wk** after thinning (§21) | **~58–79 wk** + 25% buffer (≈ 73–99 wk, about 1.5–2 years solo). The low end is the task-card sum (a floor); the high end is the §16 epic ranges. The original top-down figure of 42–58 wk was too optimistic. See `backlog/README.md#effort-reconciliation` |
| M6 Visual + chat theme editing | picker, overrides, tokens, undo/redo, scoped AI | 6–10 wk |
| M7 Theme import + design-from-URL | block-theme converter, render-capture, safeguards | 6–8 wk |
| M8 Plugin conversion | T0 importers, Playground oracle harness, T1/T2 pipeline, licensing gate | 10–14 wk |
| M9 Commerce | commerce module, Stripe, emails, Woo importer, golden totals, checkout perf | 12–20 wk |
| M10 Parity and scale | comments/moderation, forms builder, privacy export/erase, multilingual, read replicas + multi-node, tantivy, TOTP/passkeys, custom admin components, SQLite option, TS guest language, `wp/v2` read shim | ongoing |
| **Final demo** | convert a representative WP site end to end (blog + CPT + ACF + Yoast + CF7 + small WooCommerce store) with an honest report, then run it with the AI disconnected | after M9 |

**Deferred past MVP:**

- TOTP/passkeys
- hook inspector, OpenTelemetry export
- hash-chained audit
- cosign/SBOM
- the polished installer
- full i18n UI
- custom admin components
- TypeScript guests (unless the S3 gate fails, in which case they become the default in M0)

---

## 16. Implementation backlog (epics; full task cards with acceptance criteria, tests, priority and effort in `docs/backlog/`)

Tasks are sized at ≤ 2 days each.

| Epic | Contents | Effort |
|---|---|---|
| **E0 Spikes** | S0–S6 with written verdicts and gate results | 4–6 wk |
| **E1 Platform skeleton** | cargo workspace (`cms-core`, `cms-host`, `cms-sdk`, `cms-llm`, `cms-richtext`, `cms-migrate`, `cms-cli`, `builder`, `test-host`) + `admin/` (Vue) + `themes/default`; CI; compose | 1–2 wk |
| **E2 Auth/users** | argon2id; `$wp$`/`$P$`/`$2y$` verifiers with real-hash fixtures; sessions; CSRF; reset; roles/permission sets; step-up | 2–3 wk |
| **E3 Object engine** | TOML schema loader + JSON Schema validation; DDL generator; codegen (`site-types`, TS types); typed query compiler + permission predicates + batching; revisions; audit; routes; FTS | 4–6 wk |
| **E4 Content features** | Page/Article, Tiptap editor + custom nodes, scheduling job, previews, trash, taxonomies, menus, SEO, sitemap/RSS | 3–4 wk |
| **E5 Media** | uploads, re-encode (strips EXIF), variants, alt text, private media, SVG sanitise | 1–2 wk |
| **E6 Theme engine** | minijinja env + limits, section schemas + cacheability, JSON templates, tokens → CSS vars, default + second theme (WCAG 2.2 AA) | 3–4 wk |
| **E7 Admin UI** | Vue shell, generated CRUD, settings, health/logs, change-request and release UIs | 4–5 wk |
| **E8 Extension system** | registry builder, 5 primitives, ordering solver, outbox + dispatcher, tracing | 2–3 wk |
| **E9 Module host** | Wasmtime config (pooling, epochs, async), WIT `cms:host@1`, capability linker, payload codec, `cms-sdk` macros + native test `Ctx`, deployer compile + HMAC cache | 4–6 wk |
| **E9b Email** | lettre transports, templates, queue, dead-letter, delivery log | 1 wk |
| **E9c Portability** | export/import, remote Git, external-commit gate | 1–2 wk |
| **E9d Persistence and safety** | data-root layout, read-only containers, install-ID interlock, atomic uploads + integrity job, builder resume of interrupted change requests, `cms upgrade/rebuild` pre-flight backups, Postgres major-upgrade path, fixed UIDs, rebuild-survival e2e | 1–2 wk (skeleton: the layout, interlock and e2e) |
| **E10 Releases/migrations** | artifacts, approval tokens, pointer + `ArcSwap`, multi-release jobs, rollback, classifier, journal/recovery, backups | 3–4 wk |
| **E11 Builder/sandbox** | worktrees (git2), sandbox job API, crate mirror + allow-list + cooldown, checks gate, gitleaks, commit trailers | 3–4 wk |
| **E12 AI agent** | `cms-llm`, chat, change requests, context builder, tools, quarantined reader, approvals, cost meter, eval suite | 5–7 wk |
| **E13 MCP** | rmcp server, tools/resources from registry, annotations, PATs; later OAuth AS + MRTR | 1–2 wk + 4–6 wk |
| **E14 WP import** | quick-xml WXR, unserializer fork, transforms (lol_html), media, users, URL map, parity crawler, report UI | 5–7 wk |
| **E15 Performance** | perf harness, caching tiers, query-plan gate, budgets in checks | 2–3 wk |
| **E16+** | visual editor, theme import, plugin conversion, commerce (M6–M9) | — |

**Example task card:**

> **E9-03 Capability linker**
>
> **Behaviour:** given `module.toml` capabilities, the linker provides only the declared WIT imports. Object grants are checked on every call.
>
> **Acceptance criteria:**
> - A module that imports `email` without declaring it fails to instantiate.
> - Writing an undeclared type returns `forbidden`.
> - The p99 overhead added by checks is ≤ 5 µs.
>
> **Tests:** a fixture-module matrix.
>
> **Effort:** 3–4 d. **Priority:** P0.

---

## 17. Risks and open decisions (ranked)

| # | Risk | Severity | Uncertainty | Mitigation / spike |
|---|---|---|---|---|
| R1 | Scope vs solo capacity (bottom-up ~58–64 wk of tasks for the MVP epics; skeleton ~24–26 wk after thinning) | Critical | Med | skeleton first; deferrals; demo-driven milestones |
| R2 | Agent unreliable writing Rust guests against post-cutoff WIT/SDK | High | High | S3 gate; `cms-sdk` hides wit-bindgen; SDK docs in context; schema-only features avoid code; TS-guest fallback |
| R3 | Agent output quality / long-term drift | High | High | constrained tools, schema-driven UI, contract tests, eval suite, drift checks |
| R4 | Sandbox escape / unsafe generated code | High | Med | sandbox-only execution of unvalidated code; Wasmtime; no `.cwasm` ingestion; approval tokens |
| R5 | Wasmtime / wit-bindgen churn (monthly) | Med | Med | pin LTS (24-month support [V]); versioned WIT; cross-version CI |
| R6 | OAuth AS security (young `oauth-as` crate) | High | Med | PATs for MVP; trait boundary; security review; Hydra fallback |
| R7 | Perf targets not met on dynamic pages | Med | Med | S6 baseline early; caching tiers; query batching; perf gate |
| R8 | Ecosystem gaps (Tiptap renderer, LLM client, jobs) | Med | Low | budgeted (+3–6 wk); golden tests vs `@tiptap/html` |
| R9 | EmDash / WordPress-AI overlap | High | Med | performance + governed lifecycle + business objects + migration depth |
| R10 | Approval fatigue | High | High | plain-language summaries, highlighted capability diffs, risk tiers, auto-rollback, no destructive migrations |
| R11 | Licensing disputes on conversions | Med | Med | licensing gate, GPL-tagged outputs, spec-only mode |
| R12 | Migration fidelity expectations | Med | Low | tiered promises, parity reports, strangler cutover |
| R13 | Commerce correctness / tax | High (M9) | Med | first-party module, hosted payments, golden tests |
| R14 | Local models too weak | Med | High | published eval scores; local models for chat / quarantine roles |
| R15 | Data loss on Docker rebuild, recreate or upgrade (uploads, AI changes, in-flight work) | Critical | Low (with controls) | stateless read-only images; single bind-mounted data root; install-ID interlock; pre-flight backups; rebuild-survival e2e as a release gate |

**Open decisions:**

Decisions 1, 3, 4, 5 and 6 were resolved on 2026-10-13 (§21). Decision 2 (the project name) stays open.

1. ~~Licence: Apache-2.0 vs AGPL-3.0 core.~~ **Apache-2.0** (§21).
2. Project name. **Open.** "wordrust" is the working name.
3. ~~Payload codec: CBOR vs postcard (S1).~~ **CBOR via `minicbor-serde`** (S1; §21).
4. ~~Admin: Vue (default) vs React.~~ **Vue 3** (§21).
5. ~~Wasmtime LTS line to pin.~~ **48.x** (§21).
6. ~~**Skeleton scope vs speed.** As specified, the skeleton is ~25–27 wk. Options:
   - accept that length
   - thin it, e.g. drop the P1 skeleton cards, a log-only email stub, a non-blocking perf report, and PAT-only MCP
   - assume more AI-agent acceleration than the cards allow

   Recommendation [I]: thin it, and keep the full DoD for M2.~~ **Thinned** (§21).

---

## 18. Definition of done (scripted e2e wherever possible)

**M0**

- Every spike has a written verdict.
- The S1 and S3 gates have recorded numbers.
- ADR-001 is confirmed, or switched to TypeScript guests.

**M0.5 skeleton**

- Starting from `deploy/compose.yml`, one chat request delivers an Event type with:
  - generated admin CRUD
  - a public page
  - validation, plus an RSVP behaviour module that enforces capacity in a transaction
  - tests
- Diff, tests and perf are shown, and approval needs re-auth.
- It goes live with **no core restart**: release swap in ≤ 60 s plus test time.
- A follow-up change keeps existing events.
- A failing release auto-rolls back, and history shows the change request, the model and the tests.
- Claude Code over MCP with an editor PAT can publish a post, but cannot deploy or read users.
- **The rebuild-survival e2e passes:** no content, upload, commit or in-flight change request is lost across rebuild, recreate or `down -v`.

**M1**

- Clean install on a 2 GB VPS in ≤ 15 min.
- Page and post: create, schedule, publish. Upload media with alt text. Switch between two themes.
- Password reset email works.
- **§7 perf targets met** on the reference box.
- Lighthouse ≥ 90 on the default theme; axe shows 0 serious issues.
- `cms export` → `cms import` reproduces the site.

**M2**

- 10-task agent eval ≥ 80% with a frontier model, and a local model's score published.
- An external commit gets the same gate.
- A killed backfill resumes.
- A test asserts that no PII-flagged field reaches the LLM.
- A perf regression > 15% blocks approval.

**M4**

- claude.ai connects via OAuth with an editor scope.
- A 2025-11-25 client works.
- Destructive tools require MRTR confirmation.
- Every call is in the audit log.

**M5**

- A 50-page / 200-post WXR site imports with its media.
- 100% of URLs return 200 or 301.
- The parity report is generated.
- Users log in with their WordPress passwords.

**M6**

- Visual overrides survive AI regeneration of a section (contract test).
- Undo/redo and breakpoints work.
- Publishing creates 1 commit and 1 release.

**M7**

- Twenty Twenty-Five converts with ≥ 90% of templates mapped.
- Twenty Twenty-One converts via render-capture, with a gap report.
- Design-from-URL output contains no remote assets or verbatim copy (test).

**M8**

- T0 importers bring over 100% of fixture data.
- T1 conversions pass ≥ 95% of goldens.
- T2 conversions pass ≥ 80% of goldens.
- The licensing gate blocks proprietary plugins unless spec-only mode is chosen.

**M9**

- Variant product → cart → Stripe test checkout → order email.
- Webhook replay is idempotent.
- Woo import works from both HPOS and legacy storage.
- Golden totals match on 50 carts.
- Checkout meets the dynamic-page perf target.

**Final**

- Representative WordPress site converted, with:
  - content and URLs at 100%
  - T0 plugin data at 100%
  - commerce data imported with matching totals
  - unsupported features listed
- It runs with the AI provider disconnected.

---

## 19. Execution after approval (docs only; still no product code)

1. Write `docs/`:
   - `README.md` (index + executive summary)
   - `research/{wordpress-audit, woocommerce, technology, rust-ecosystem, wasm-runtime, competitors, licensing, mcp}.md`, with URLs, versions and [V]/[S]/[I] tags
   - `adr/0001–0013-*.md`; ADR-001 records the TypeScript-first draft, the user's pushback, and the evidence for re-evaluating
   - `architecture/{overview, diagrams}.md`, with Mermaid diagrams for:
     - components and trust boundaries
     - Compose topology
     - the request/render path with caching tiers
     - the AI change-lifecycle sequence
     - the deployer state machine
     - the MCP auth/tool flow
     - the migration pipeline
     - plugin conversion with the oracle
   - `data-model.md`, `extension-api.md` (WIT draft plus the full WordPress hook map), `module-theme-formats.md`, `performance.md`
   - `ai-agent.md`, `security/threat-model.md`, `migration/{site, themes, plugins, commerce}.md`
   - `ux/*.md`, `ops/{docker, persistence, releases, backups, ci}.md`; `persistence.md` covers the state table, interlocks, and the upgrade/rebuild runbook
   - `roadmap.md`, `backlog/E*.md`, `risks.md`, `definition-of-done.md`
2. `git init`, plus an `AGENTS.md` pointing coding agents to `docs/` and the milestone order.
3. Save a project memory noting the user's priorities (performance: high traffic + dynamic pages; Rust + WASM modules).
4. **Verify:**
   - every [V] claim has a URL or source path (done 2026-10-13 through `research/sources.md`; see its known gaps)
   - every epic has acceptance criteria
   - every milestone has a definition of done
   - the Mermaid diagrams render (`npx @mermaid-js/mermaid-cli` in the scratchpad)
   - all cross-links resolve

---

## 20. Corrections from the documentation review (2026-10-13)

Writing the detailed docs turned up gaps in this plan. The resolutions below **take precedence** over earlier sections where they conflict. Items tagged [I] are proposals that still need confirming.

### Security and trust

1. **Install wizard on a public IP.** `cms init` prints a **one-time setup token**, and the wizard won't run without it. This stops someone else claiming an exposed fresh install.
2. **Release artifact provenance.**
   - The sandbox build job writes `releases/staging/<sha>/` and records the artifact hash in the change request.
   - The approver sees that hash, and it is bound into the approval token.
   - The deployer checks the hash before promoting the release.
   - Residual risk: a compromised builder could alter the source the build sees. A reproducible-build check (rebuilding in a second sandbox and comparing hashes) is post-MVP [I].
   - The builder never signs anything.
3. **Production-clone migration dry-runs** (including the optional WASM data steps) run in the **sandbox**, not the builder.
   - They use a restored copy on `pg-preview`.
   - Only counts, timings and errors go back to the model.
   - The sandbox has no LLM access and only allow-listed egress.
4. **Approvals.**
   - Rolling back a release needs an admin with re-auth.
   - Overriding a perf block and changing PAT scopes are audited actions.

### Persistence

5. **Postgres directory layout.** PGDATA is `data/postgres/pgdata/`, and the install-ID marker sits beside it in `data/postgres/install_id`. This keeps the data directory empty when `initdb` runs.
6. **Backups** also cover `data/releases/`.
7. **Rebuild-survival e2e.** Visual-editor drafts don't exist until M6, so until then the draft step uses a placeholder draft commit.

### Performance

8. **Perf budget baseline.** Changes are compared against the latest baseline from `main`, run in the same sandbox on the same seed.
9. **Regression thresholds.**
   - Our own CI fails on a >10% p95 regression [I].
   - A site change request is blocked on >15%.

### Data model and contracts

10. **Statuses** gain `pending` and `private`, for WordPress parity.
11. **Roles.** The `roles` table is a copy rebuilt from `site.toml` on every release. Git is the source of truth.
12. **WIT.** The guest world lives in `cms:guest` (see §8.2), and the host passes the transaction in. The full draft is in `extension-api.md`.
13. **Event names** use the type id: `content.<type-id>.<verb>@N`.

### Migration

14. **Comments.** WXR comments are imported **read-only** in M5 and shown on posts. Moderation and new comments arrive in M10.
15. **Legacy unsalted MD5 password hashes** go through the reset flow.
16. **Other import sources.** REST/app-password and live-install sources arrive with M8 tooling. M5 covers WXR, uploads, and a DB dump or CSV for users.
17. **Custom post types** get acceptance criteria across M5–M8 (`migration/site.md`).
18. **WooCommerce import** also brings over tax rates, shipping zones and rounding/tax settings, which golden totals depend on.
19. **Redirection plugin.** Plain URL redirects are T0. Conditional match types are T2.
20. **Clean-room output licence** defaults to Apache-2.0, and the user can change it [I].

### Delivery

21. **M0.5 scope helpers.**
    - Email is log-only in M0.5; real email arrives in M1.
    - Perf reports are shown but don't block until M2.
    - The compose file lives in `deploy/compose.yml`.
22. **Numbering.** There is no M3. Its scope was split between M0.5 and M2 when the skeleton was introduced. The numbers are kept stable so that references don't break.
23. **TS guests** are post-MVP *unless* S3 fails, in which case they become the default in M0.
24. **Footprint.** "Clean 2 GB VPS" in the M1 DoD means the `lite` profile. AI-enabled installs need 4 GB.
25. **Egress proxy.** It runs in every profile where modules declare `http:` capabilities, including `lite`.
26. **Task size.** Tasks are ≤2 days, so the E9-03 example in §16 splits into two cards (see `backlog/E09-module-host.md`).
27. **MRTR** (multi round-trip requests, defined in `research/mcp.md`) is part of ADR-010. It is how destructive MCP tools ask for confirmation in M4.

## 21. Decisions resolved (2026-10-13)

The owner accepted the recommendations for open decisions 1, 4, 5 and 6. These entries override earlier sections.

1. **Licence: Apache-2.0** for the core and SDKs. AGPL-3.0 is no longer under consideration. Converted WordPress modules stay GPL-2.0-or-later in the user's repo ([ADR-007](adr/0007-licence.md)). The name and a trademark search still need doing before the repo goes public.
2. **Admin UI: Vue 3** + Vite, with Tiptap's Vue bindings. React is no longer under consideration.
3. **Wasmtime: pin the 48.x LTS line.**
   - Wasmtime 48.0.0 was released 2026-08-20. 48 is divisible by 12, so it's an LTS release with 24 months of support, to about 2028-08 [V].
   - The previous LTS, 36.x, is still patched (36.0.17 on 2026-10-02) but ends about 2027-08 [V].
   - 49.x (49.0.2) is the newest release but only gets 2 months of support [V].
   - Sources: https://docs.wasmtime.dev/stability-release.html and https://crates.io/crates/wasmtime/versions.
   - S1 (E00-01…E00-05) runs on 48.x. If a gate fails only because of something fixed in 49+, record that in the S1 verdict and stay on 48 unless the fix is essential.
   - Moving to the next LTS (60.x, due about 2027-08) is a between-milestones upgrade (R5).
4. **Skeleton thinned.** Seven [SK] cards the M0.5 DoD doesn't need move later:
   - to M1: E03-06 (TS codegen), E04-03 (Tiptap editor widget; the skeleton uses a plain text input), E07-04 (admin command actions), E10-06 (manual rollback; auto-rollback stays)
   - to M2: E08-06 (lifecycle phases), E08-11 (per-invocation tracing), E11-04 (warm build cache)

   **What changes in the estimates.** The skeleton goes from 25–27 wk to **~24–26 wk**, and the first differentiated demo from 29–33 wk to **~28–32 wk**. The MVP stays at **~58–79 wk + 25%**, because the deferred work still lands in M1/M2.

   **What doesn't change.** The M0.5 DoD is unchanged. Every remaining card serves one of its criteria, so a bigger cut would drop a differentiator from the demo.

   **An earlier demo.** Ordering the WASM module-host cards last gives an internal checkpoint (a schema- and template-only AI change) about 3 weeks earlier ([backlog](backlog/README.md#effort-reconciliation)).
5. **Payload codec: CBOR via `minicbor-serde`** (open decision 3, closed by S1 / E00-04).
   - postcard was fastest, but it's positional: a new reader fails on records written before an optional field was added ("Hit the end of buffer").
   - Releases N and N-1 run side by side, and outbox events and jobs outlive releases, so evolution tolerance decides it.
   - minicbor-serde is about 2× faster than ciborium, and ciborium hasn't had a release since 2024-01.
   - Evidence: [S1 verdict](research/spikes/s1-wasmtime-host.md).
   - Caveat (S3): JSON values must go through `encode_json`; plain `encode` turns `null` into an empty array.
6. **S1 status (2026-10-13).** Conditional pass.
   - Passing: compile time (1 MB in 204 ms, 2 MB in 353 ms), RSS (109 KiB per live instance), the 50 KB payload, transactions, epochs and capability gating.
   - The instantiate + call p99 gate (≤ 100 µs) measured 262 µs on macOS, with a p50 of 32 µs. It's pending a run on the Linux reference box (`spikes/s1-wasmtime-host/Dockerfile.bench`).
   - The documented WIT had a keyword bug (`record` used as a parameter name). It's fixed in §8.2 and in `extension-api.md`.
7. **S5 status (2026-10-13).** Automated criteria pass; the Claude Code, Cursor and VS Code checks are pending the owner ([S5 verdict](research/spikes/s5-mcp.md)). Decisions:
   - PATs use the prefix `wrpat_` plus 256 random bits, and are stored as SHA-256 digests (high entropy, so a slow hash adds nothing).
   - Registration is CIMD-first (DCR deprecated in 2026-07-28).
   - Stage-1 protected-resource metadata lists the site origin as a placeholder issuer until M4.
   - rmcp's `allowed_hosts` must be set from the site domain (the DNS-rebinding control).
8. **S2 status (2026-10-13).** All criteria pass ([S2 verdict](research/spikes/s2-schema.md)). Decisions:
   - Migrations run in four phases: Tx → Concurrent → Post → Backfill (§6.3). Two phases weren't enough, because `ADD CONSTRAINT … USING INDEX` must follow `CREATE UNIQUE INDEX CONCURRENTLY`.
   - On `soft_delete` types, uniqueness is a partial unique index (`WHERE deleted_at IS NULL`), so a soft-deleted row doesn't block a new one ([data-model §5.3](data-model.md#53-record-class-example-for-contrast)).
9. **S3 status (2026-10-13).** Everything except the live agent gate passes ([S3 verdict](research/spikes/s3-agent.md)). The 10-run live eval waits on the owner's approval to spend (about $10–30 for Claude Opus 5.5, $4–12 for GPT-6.1 Sol). Decisions:
   - Command and interceptor transactions run `SERIALIZABLE`, and the host re-runs the whole invocation on `40001`/`40P01` (§8.1). At READ COMMITTED the naive RSVP handler overbooked in 7 of 10 runs; with SERIALIZABLE and retry it was exact in 10 of 10.
   - SDK capabilities are Cargo features generated from `module.toml`. This is required, because without it every module imports `cms:host/jobs`.
   - Agent tool names use underscores, and the 8-iteration cap counts build/check runs only, with a separate 60-turn cap.
   - Warm incremental build: 0.8–1.9 s (gate ≤ 10 s). The SDK docs are about 1,640 tokens (budget 20k).
10. **S6 status (2026-10-13).** The perf harness is done ([S6 verdict](research/spikes/s6-perf.md)). The Mac baseline is informational only, because the host was overloaded; the Linux reference run decides the targets. Decisions:
    - The module target splits into a microbenchmark (p99 ≤ 100 µs) and an under-load target (p50 ≤ 150 µs, p99 ≤ 2 ms).
    - Filter deadlines are 10 ms wall-clock and fail open with a metric.
    - The rich-text HTML cache is required: templates get cached HTML, never the AST.
    - The query-plan gate also fails on large `Sort` nodes, and generated SQL table-qualifies columns.
