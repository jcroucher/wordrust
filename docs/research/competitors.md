# Competitive and technology landscape

Researched 2026-10-13. **[V]** marks claims checked against a primary source, **[S]** a secondary source, and **[I]** our own inference.

## Direct competitors and incumbents

### Cloudflare EmDash

This is the closest competitor to what we are building.

- **Repo and status.** [V]
  - Repo `emdash-cms/emdash`, MIT licence, about 13.6k stars.
  - Current version `emdash@1.2.0`.
  - Launched as a v0.1.0 developer preview on 2026-04-01 [S].
- **Architecture.** [V]
  - An Astro 6 integration written in TypeScript. It bundles the admin, REST API, auth and media library.
  - Kysely over D1, SQLite, Turso/libSQL or PostgreSQL. Storage via the S3 API.
  - Content types are defined in the DB, and each collection gets a real SQL table.
  - Content is stored as Portable Text and edited with TipTap.
  - Login is passkey-first, with WordPress-style roles.
- **Plugins.** [V]
  - Defined with `definePlugin({ id, capabilities: ["content:read","email:send"], hooks })`.
  - Sandboxed in Dynamic Worker Loader isolates on Cloudflare, or in a `workerd` child process on Node.
  - Can provide KV storage, settings, admin pages, widgets, block types and API routes.
  - The full sandbox relies on paid Cloudflare infrastructure [S].
- **Migration and AI.** [V]
  - Imports WXR, the WordPress REST API and WordPress.com sites.
  - "Agent skills" help port plugins and themes.
  - Ships an MCP server and a CLI.
- **Sources.** https://github.com/emdash-cms/emdash · https://www.infoq.com/news/2026/04/cloudflare-emdash-wordpress · https://jorijn.com/en/blog/cloudflare-emdash-wordpress-plugin-security-model/
- **How we differ.**
  - Rust performance and footprint.
  - Per-module Wasmtime sandboxes that don't depend on Cloudflare.
  - A governed AI change lifecycle: git, sandbox, approval, release, rollback.
  - Business-record objects.
  - Deterministic importers for plugin data, plus oracle-verified conversion.
  - WooCommerce-class commerce.
- **What we borrow.** The capability-manifest vocabulary and lessons on import UX.

### WordPress 7.x

- **Release.** The current release is 7.1.3, from the version-check API [V].
- **AI features in core.** [V]
  - The Abilities API landed in 6.9. Its feature-plugin repo is archived (v0.4.0) and the code was merged into core: https://github.com/WordPress/abilities-api
  - 7.0 (about 2026-05-20) shipped a provider-agnostic AI Client in core, a Connectors screen and a Command Palette [S]: https://www.infoq.com/news/2026/07/wordpress-7-ai
- **MCP adapter.** `WordPress/mcp-adapter` v0.7.0 (GPL-2.0, about 1.8k stars) exposes abilities as MCP tools over STDIO (WP-CLI) or HTTP [V].
- **Telex (Automattic).** Turns a prompt into a block plugin zip, and since Feb 2026 also accepts sketches and screenshots [S].
- **Implication.** WordPress Abilities are a machine-readable inventory of what a plugin does. Our importer can read them as manifest hints.

## Headless and other CMSs

| Project | Version | Licence | Notes |
|---|---|---|---|
| Payload v3 | 3.90.2 | MIT | Next.js and Drizzle. **Figma acquired Payload in 2026 and Payload Cloud closed to new sign-ups** [S], so the roadmap is uncertain. No official WordPress migrator. |
| Strapi v5 | 5.57.0 | MIT core plus a proprietary `ee/` folder | Koa and Knex. Plugins run in-process. |
| Directus | 12.5.0 | Reported as MSCL-1.0-GPL, which forbids competing commercial use [V via GitHub]. A reviewer recalls BSL-1.1. **Check before citing.** | Wraps an existing DB. Not OSI-approved open source. |
| Ghost | 6.69.0 | MIT | Publishing-focused. Its WordPress importer handles posts, pages, tags and authors, but **not** custom fields, CPTs or custom taxonomies [V] (https://docs.ghost.org/migration/wordpress). |
| KeystoneJS | 2026-08 release | MIT | Built on Prisma. Slow-moving. |
| Sanity, Craft | — | proprietary / commercial | Reference points only. |

## AI app builders and coding agents

| Project | Licence | Relevance |
|---|---|---|
| Lovable, Bolt (bolt.diy v1.0.1 is MIT), v0, Dyad v1.19.0 (licence not detected; check) | mixed | Generate an app once from a prompt. None offers a governed lifecycle on a live CMS, or converts WordPress plugin *behaviour*. |
| OpenCode v1.19.0 | MIT | Client/server split. A reference for agent UX. |
| Codex CLI rust-v0.162.1 | Apache-2.0 | Written in Rust, so it's a reference for our Rust agent loop. |
| Goose v1.54.0 | Apache-2.0 | — |
| OpenHands v1.27.1 | MIT | Docker-heavy. |
| Cline | Apache-2.0 | — |
| Aider | Apache-2.0 | Stalled; last release v0.86.0 (Aug 2025). |
| Claude Agent SDK | TS: Anthropic terms (not OSI). Python: MIT | Not bundled. |

## WASM plugin platforms

These are a reference for our design. See [`wasm-runtime.md`](wasm-runtime.md).

- Zed extensions
- Shopify Functions
- Spin (Akamai/Fermyon, CNCF)
- wasmCloud
- Proxy-Wasm / Envoy
- Typst
- Lapce
- Extism

## Rich text and page editors

| Editor | Version | Licence | Verdict |
|---|---|---|---|
| Gutenberg `@wordpress/block-editor` | 18.1.0 | GPL-2.0+ | Rejected: GPL, heavy, depends on the `wp` global. |
| **Tiptap** | 3.31.4 | MIT core (Pro extensions are paid) | **Chosen** for rich text. |
| Lexical | 0.52.0 | MIT | Alternative. |
| BlockNote | 0.55.0 | MPL-2.0 core | — |
| Editor.js | 2.31.7 | Apache-2.0 | — |
| Puck | 0.23.0 | MIT | A React page builder. Doesn't fit our sections model. |
| GrapesJS | 0.23.6 | BSD-3 | — |

## Sandboxing and infrastructure

| Tool | Version | Notes |
|---|---|---|
| gVisor | release-20261005 | Optional extra hardening for the sandbox container. |
| Firecracker | 1.17.0 | Needs KVM, which many VPS hosts don't offer. |
| nsjail | 3.6 | — |
| Dagger | 0.21.10 | — |
| Rootless Docker / Podman | — | The baseline. |
| Caddy | 2.11.7 | — |
| Traefik | 3.7.14 | — |
| kamal-proxy | — | — |
| Litestream | 0.5.17 | Only relevant if we add SQLite later. |
