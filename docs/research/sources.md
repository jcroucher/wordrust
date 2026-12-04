# Source register for [V] claims

Checked 2026-10-13. Every **[V]** claim in `docs/` should trace to a row here or to a URL or source path next to the claim.

**Convention.**
- **Summary docs** (PLAN, ADRs, specs, ops, threat model) often restate a [V] fact without repeating its URL. The source lives here or in the matching `research/*.md` file.
- **Version claims** (`crate x.y.z`, `package@x.y.z`) are verified against the registry page for that package. The patterns are:
  - `https://crates.io/crates/<name>`
  - `https://www.npmjs.com/package/<name>`
  - `https://github.com/<org>/<repo>/releases`
- **WordPress behaviour** is verified against the source in `WordPress/wordpress-develop` at the commits given in [wordpress-audit.md](wordpress-audit.md), which has file:line references.

When you add a [V] claim, add its source here or inline.

## Wasmtime and the component model

| Claim | Source |
|---|---|
| New major monthly; every 12th release is LTS with 24 months of support, others 2 months; two LTS lines supported at once | https://docs.wasmtime.dev/stability-release.html |
| 48.0.0 released 2026-08-20 (LTS; latest patch 48.0.5, 2026-10-02); 36.x still patched (36.0.17); 49.0.2 latest (2026-10-02) | https://crates.io/crates/wasmtime/versions |
| 49 requires Rust 1.96; wide-arithmetic on by default; `Config::operator_cost` changes | https://github.com/bytecodealliance/wasmtime/releases/tag/v49.0.0 |
| `func_wrap_async`: async host functions, guest runs on a fiber | https://docs.wasmtime.dev/api/wasmtime/component/struct.LinkerInstance.html |
| Epoch interruption "up to 2-3x" faster than fuel; `async_stack_zeroing`; `async_stack_size` vs `max_wasm_stack` | https://docs.wasmtime.dev/api/wasmtime/struct.Config.html |
| `Module::deserialize` is `unsafe` and "can trivially be used to execute arbitrary code" | https://docs.wasmtime.dev/api/wasmtime/struct.Module.html |
| `InstancePre` + pooling allocator for fast instantiation | https://docs.wasmtime.dev/examples-fast-instantiation.html |
| Wasmtime 1.0: SpiderMonkey instantiation ~2 ms → 5 µs; regalloc2 builds 21% (SpiderMonkey) to 42% (clang.wasm) faster; epochs ~2× faster than fuel in that benchmark | https://bytecodealliance.org/articles/wasmtime-10-performance |
| `wasm32-wasip2` is tier 2 (Rust 1.82) | https://blog.rust-lang.org/2024/11/26/wasip2-tier-2/ |
| WASI 0.3 shipped 2026-06-11 | https://bytecodealliance.org/articles/WASI-0.3 |
| wit-bindgen 0.62.0 (2026-09-10); roughly one minor per month | https://crates.io/crates/wit-bindgen |
| cargo-component last release 0.21.1 (2025-03-18); README says "experimental" | https://crates.io/crates/cargo-component |
| Zed keeps one WIT directory per API version (`since_vN`) | https://zed.dev/blog/zed-decoded-extensions |
| workerd: run possibly-malicious code inside a VM-grade sandbox | https://github.com/cloudflare/workerd |

## Rust ecosystem (versions re-checked on crates.io, 2026-10-13)

| Crate | Version (date) | Source |
|---|---|---|
| axum | 0.8.9 (2026-04-14) | https://crates.io/crates/axum |
| sqlx | 0.9.0 (2026-05-21) | https://crates.io/crates/sqlx |
| minijinja | 3.0.0 (2026-10-08) | https://crates.io/crates/minijinja, https://docs.rs/minijinja/latest/minijinja/ |
| liquid (liquid-rust) | 0.26.11 (2025-02-04), so no release in 20 months | https://crates.io/crates/liquid |
| utoipa | 6.0.0 (2026-09-22) | https://crates.io/crates/utoipa |
| apalis | 1.0.0 (2026-10-12) | https://crates.io/crates/apalis |
| rmcp | 3.5.1 (2026-10-05) | https://crates.io/crates/rmcp, https://github.com/modelcontextprotocol/rust-sdk |
| oauth-as | 1.0.0 (2026-09-24); repo created 2026-08-08, 3 contributors | https://crates.io/crates/oauth-as, https://github.com/MattJackson/oauth-as |
| rig-core / genai | 0.44.0 / 0.6.5 (both 2026-10-07), still 0.x | https://crates.io/crates/rig-core, https://crates.io/crates/genai |
| lettre | 0.11.23 (2026-08-03) | https://crates.io/crates/lettre |
| ammonia / lol_html | 4.2.3 / 3.0.1 | https://crates.io/crates/ammonia, https://crates.io/crates/lol_html |
| git2 | 0.21.0 (2026-10-06) | https://crates.io/crates/git2 |
| tantivy / moka | 0.26.2 / 0.12.16 | https://crates.io/crates/tantivy, https://crates.io/crates/moka |
| argon2 / bcrypt / webauthn-rs / totp-rs | 0.6.0 / 0.19.3 / 0.5.5 / 6.0.0 | crates.io pages for each |
| image / fast_image_resize | 0.25.10 / 6.1.0 | crates.io pages for each |
| No official Anthropic Rust SDK (negative claim) | the client SDK list in Anthropic's API docs; re-check before E12-01 (see Known gaps) |
| `@tiptap/html` 3.31.4; Tiptap static renderer | https://www.npmjs.com/package/@tiptap/html, https://tiptap.dev/docs/editor/api/utilities/static-renderer |

## MCP

| Claim | Source |
|---|---|
| Spec 2026-07-28 and changes from 2025-11-25 | https://modelcontextprotocol.io/specification/2026-07-28, https://blog.modelcontextprotocol.io/posts/2026-07-28/ |
| rmcp Tier 1 since 2026-08-21 [S] | https://www.digitalapplied.com/blog/mcp-sdk-conformance-tiers-what-tier-1-means |
| rmcp auth support is client-side | https://github.com/modelcontextprotocol/rust-sdk/blob/main/docs/OAUTH_SUPPORT.md |
| Tool lists may vary by granted scopes | https://modelcontextprotocol.io/specification/2026-07-28 |
| Cursor can't connect to 2026-07-28-only servers (hence the compatibility path) | https://forum.cursor.com/t/mcp-client-cannot-connect-to-modern-only-2026-07-28-streamable-http-servers-legacy-initialize-rejected/172536 |
| `oidc-provider` is OpenID-certified | https://github.com/panva/node-oidc-provider |
| Ory Hydra v26.2.0 (Apache-2.0); Authelia v4.39.28 (Apache-2.0); Zitadel AGPL-3.0 | https://github.com/ory/hydra/releases, https://github.com/authelia/authelia/releases, https://github.com/zitadel/zitadel |

## WordPress, WooCommerce and PHP runtimes

| Claim | Source |
|---|---|
| Core source facts (bootstrap order, hooks, schema, roles, `$wp$` hashing, blocks, `theme.json` `LATEST_SCHEMA = 3`, WP-Cron with no retries) | https://github.com/WordPress/wordpress-develop at the commits and file:line refs in [wordpress-audit.md](wordpress-audit.md) |
| GPLv2-or-later; plugins and themes treated as derivative works | https://wordpress.org/about/license/, https://wordpress.org/news/2009/07/themes-are-gpl-too/, https://developer.wordpress.org/plugins/wordpress-org/detailed-plugin-guidelines/ |
| Abilities API; MCP adapter; WordPress 7 AI client | https://github.com/WordPress/abilities-api, https://github.com/WordPress/mcp-adapter, https://www.infoq.com/news/2026/07/wordpress-7-ai |
| Playground / `@php-wasm/node` 3.1.58, GPL-2.0-or-later; limitations | https://github.com/WordPress/wordpress-playground, https://developer.wordpress.org/playground/developers/limitations/ |
| SQLite Database Integration 3.1.0 | https://github.com/WordPress/sqlite-database-integration |
| WordPress Importer 0.9.6; WP-CLI 2.12.0 | https://wordpress.org/plugins/wordpress-importer/, https://github.com/wp-cli/wp-cli/releases |
| WooCommerce 11.2.1; HPOS default since 8.2 | https://github.com/woocommerce/woocommerce/releases, https://developer.woocommerce.com/docs/features/high-performance-order-storage/ |
| FrankenPHP, RoadRunner, ext-php-rs, VMware WASI PHP builds | see [php-runtimes.md](php-runtimes.md) |

## Competitors and benchmarks

| Claim | Source |
|---|---|
| EmDash launched 2026-04-01, MIT, v1.2.0; D1/SQLite/Turso/Postgres; isolate plugins | https://github.com/emdash-cms/emdash, https://www.infoq.com/news/2026/04/cloudflare-emdash-wordpress |
| Ghost's WordPress importer skips custom fields and custom post types/taxonomies | https://docs.ghost.org/migration/wordpress |
| Payload, Strapi, Directus, Ghost versions and licences | the GitHub repos linked in [competitors.md](competitors.md) |
| Litestream as the SQLite replication reference | https://github.com/benbjohnson/litestream |
| SWE-bench Multilingual: Rust 58.1% vs JS/TS 34.9% (n=43 each) | https://www.swebench.com/multilingual.html |
| RustEvo²: post-cutoff API success drops 56% → 32.5%, RAG +13.5 points [S] | https://arxiv.org/abs/2503.16922 |
| Shopify OS 2.0 JSON templates and sections [S] | https://shopify.dev/docs/storefronts/themes/architecture/templates/json-templates |

## Known gaps

- **Row-level spot checks.** Some [V] claims in long tables, for example plugin and WooCommerce meta-key names, were checked against source when they were written, but the URL isn't repeated per row. Treat them as [V] at document level and re-check against fixtures in M5/M8/M9.
- **"No official Anthropic Rust SDK"** is a negative claim. Re-check it before writing `cms-llm` (E12-01).
- **RoadRunner v3.0.0, Hydra v26.2.0, Authelia v4.39.28.** These versions come from GitHub release pages and change often. Re-verify at M4.
