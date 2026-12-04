# Rust ecosystem assessment (axum + sqlx + Postgres core)

Researched 2026-10-13. Crate versions, publish dates, download counts and licences come from `https://crates.io/api/v1/crates/<name>`.

**Tags:** [V] verified against a primary source. [S] secondary source. [I] inference.

## Table

| Need | Best Rust option | Version / date / licence [V] | Maturity | Gap vs Node | Plan |
|---|---|---|---|---|---|
| HTTP | axum | 0.8.9 (2026-04), 515M dl | High | None | — |
| SQL | sqlx | 0.9.0 (2026-05) | High | None | Postgres only (ADR-002) |
| OAuth 2.1 authorization server | **oauth-as** | 1.0.0, 2026-09-24, MIT/Apache, 26k dl. Repo created 2026-08-08, 3 contributors | **Young.** README claims [S]: S256-only PKCE, RFC 8707, RFC 9728 (feature), RFC 7591/7592, CIMD validation (feature), DPoP, PAR, "OpenID Certified FAPI2SP". It is not an OIDC provider [V]. | **Clear gap.** Node `oidc-provider` 9.12.2 (MIT) is OpenID-certified [V/S]. | MVP uses PATs. Stage 2: oauth-as behind an `AuthorizationServer` trait, with a security review. Fallback is an Ory Hydra sidecar (Go, Apache-2.0, v26.2.0) [V]. Authelia v4.39.28 (Apache-2.0) [V]. Avoid Zitadel (AGPL-3.0) [V]. |
| OAuth client | openidconnect 4.0.1, oauth2 5.0.0 | MIT | High (client only) | — | For "login with" external identity providers. oxide-auth 0.6.1 (2024) is stale [V]. |
| MCP server | **rmcp** | 3.5.1, 2026-10-05, Apache-2.0, 35M dl | **Tier 1** since 2026-08-21 (67/67 server, 50/50 client conformance) [S]. Implements 2026-07-28 and stays compatible with 2025-11-25 [V]. `StreamableHttpService` is a Tower service that mounts on axum [V]. | About parity. Built-in OAuth is *client-side* [V]. | Resource-server token validation and `/.well-known/oauth-protected-resource` are written by hand in axum middleware (~100 lines). |
| Passkeys | webauthn-rs | 0.5.5, 2026-04-30, MPL-2.0 | High (Kanidm) | None | Post-MVP |
| TOTP | totp-rs | 6.0.0, 2026-08-06, MIT | High | None | Post-MVP |
| argon2 / bcrypt | argon2 0.6.0; bcrypt 0.19.3 | — | High | None | — |
| WordPress hashes | phpass 0.1.3 (2021, abandoned) | — | Dead | Small | Write our own: `$P$` is iterated MD5 plus a custom base64 (~40–60 lines). `$wp$2y$` is base64(HMAC-SHA384(pw, "wp-sha384")) then bcrypt-verify. Test both against real WordPress hashes and rehash to argon2id. |
| Email | lettre | 0.11.23, 2026-08-03, MIT | High (0.x) | Small | Templates in minijinja; `mrml` 6.0.1 for MJML; `mail-send` for DKIM [V] |
| HTML sanitising | ammonia | 4.2.3, 2026-10-11 | High | None | — |
| Images | image 0.25.10; fast_image_resize 6.1.0; ravif 0.13.0 (AVIF, BSD-3); webp 0.3.1 (libwebp); libvips 2.3.0 | — | Medium-high | **Mild.** `sharp` is more polished. | Re-encode every upload, which also strips EXIF. Use libvips bindings if quality or speed falls short. |
| EXIF | img-parts 0.4.0; little_exif 0.6.23 | — | Adequate | Small | Re-encoding handles it |
| Jobs | apalis 1.0.0 + apalis-postgres + apalis-cron (all released 2026-10-12); graphile_worker 0.14.1; pgmq 0.33.7 | — | apalis 1.0 is one day old | Moderate | Our own `SKIP LOCKED` queue (~150 lines) plus the `cron` 0.17 parser, behind a trait. Re-evaluate apalis later. |
| Theme templates | **minijinja** | 3.0.0, 2026-10-08, Apache-2.0, 38M dl | High (Armin Ronacher) | None (sandboxing is better than Nunjucks) | Features: fuel, auto-escape, strict undefined, recursion limit; builtins can be removed. Check the 3.0 changelog. |
| Liquid | liquid 0.26.11 (2025-02) | — | No release in 20 months | Gap vs liquidjs 10.30 | **Rejected.** We use Jinja syntax. |
| Tiptap JSON → HTML | `prosemirror` 0.5.2 (326 dl) | — | Experimental | **Clear gap.** `@tiptap/html` 3.31.4 [V] | Write `cms-richtext`: a serde enum per node/mark plus a recursive renderer (~300–500 lines). Golden-test it against `@tiptap/html` in CI. |
| Markdown | comrak 0.56.0 (GFM, BSD-2); pulldown-cmark 0.13.4 | — | High | None | — |
| HTML parse / rewrite | html5ever 0.40.1; lol_html 3.0.1 (BSD-3); scraper 0.27; htmd 0.5.5 | — | High | None (lol_html is an advantage) | Shortcode and URL rewriting during migration |
| PHP unserialize | php_serde 0.6.0 (2021); serde_php 0.5.0 (2020) | — | Stale but simple | Small | Vendor a fork. Lenient byte lengths, no objects, fuzzed. |
| WXR / XML | quick-xml | 0.42.0, 2026-08-22, 465M dl | High | None | — |
| OpenAPI | utoipa 6.0.0; aide 0.15.1; schemars 1.2.3 | — | High | Small | Generate the TS client for the Vue admin with openapi-typescript |
| LLM clients | rig-core 0.44.0; genai 0.6.5; async-openai 0.42.2 | — | 0.x, frequent breaks | **Gap.** No official Anthropic Rust SDK; community crates are stale [V]. | Our own `cms-llm`: reqwest + SSE for Anthropic Messages and OpenAI-compatible APIs, with tool use (~500 lines per provider) |
| Git | git2 0.21.0 (libgit2); gix 0.89.0 | — | git2 high; gix pre-1.0 | Rust is better | git2 now, gix later |
| Search | tantivy 0.26.2 | MIT | High | Rust is better | Postgres FTS first |
| WASM host | wasmtime / wasmtime-wasi / wasmtime-wasi-http 49.0.2 | Apache-2.0 WITH LLVM-exception | High | Rust is better | Pin the 48.x LTS line (PLAN §21) |

**S3 notes on `cms-llm`** ([S3 verdict](spikes/s3-agent.md)) [V]:

- Anthropic: thinking can't be disabled on Opus 5.5 (control it with effort); a forced `tool_choice` returns 400 while thinking is on; enable `fallbacks: "default"`; use `eager_input_streaming` with strict input validation.
- OpenAI now leads with its Responses API. The Chat Completions path still covers OpenAI, Ollama and vLLM, but a Responses backend may be needed later.

## Verdict: ecosystem tax

**Low tax.** Rust matches or beats Node here:

- HTTP and SQL
- MCP (rmcp, Tier 1)
- auth primitives and sanitising
- Markdown, HTML and XML
- OpenAPI
- git
- search
- minijinja
- the WASM host

**Real gaps.** Budget time for these:

1. **The OAuth authorization server.** This is the biggest risk. The MVP uses PATs. Later we add oauth-as with a security review, or a Hydra sidecar.
2. **Tiptap JSON rendering.** About a week, plus ongoing golden tests.
3. **An LLM client.** A few days, plus maintenance.
4. **Job queue maturity.** A few days.
5. **Small pieces:** phpass/`$wp$` verifiers, a PHP unserialize fork, lossy WebP/AVIF tuning.

**Churn to plan for:**

- apalis 1.0 is brand new.
- rig, genai and async-openai break often.
- Wasmtime has monthly major releases (pin LTS).
- wit-bindgen has monthly minor releases (pin it and wrap it).

**Estimate:** about 3–6 extra weeks in year one compared with a Node core, mostly up front on authorization and rich text [I].

## Sources

- crates.io API: `https://crates.io/api/v1/crates/{name}`
- npm registry: https://registry.npmjs.org/{oidc-provider,liquidjs,@tiptap/html,sharp,graphile-worker}/latest
- rmcp: https://github.com/modelcontextprotocol/rust-sdk and https://github.com/modelcontextprotocol/rust-sdk/blob/main/docs/OAUTH_SUPPORT.md
- MCP SDK tiers: https://modelcontextprotocol.io/docs/sdk and https://www.digitalapplied.com/blog/mcp-sdk-conformance-tiers-what-tier-1-means
- oauth-as: https://github.com/MattJackson/oauth-as
- oidc-provider: https://github.com/panva/node-oidc-provider
- Wasmtime release policy: https://docs.wasmtime.dev/stability-release.html
- minijinja: https://docs.rs/minijinja/latest/minijinja/
- Tiptap static renderer: https://tiptap.dev/docs/editor/api/utilities/static-renderer
