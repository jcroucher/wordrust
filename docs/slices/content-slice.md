# Content slice: import WordPress, edit pages

- **Status:** built 2026-10-13; the e2e DoD test is `scripts/e2e.sh`.
- **Why:** the owner asked for a usable outcome first: "a user can import WordPress and edit pages". This slice builds that outcome before the AI and release machinery of M0.5.
- **Roadmap change:** the slice pulls cards forward from M0.5 group A, B and D, M1 (E04, E05) and M5 (E14). Groups C, E and F (module host, releases, builder) are untouched and follow afterwards. No fixed decision in `AGENTS.md` changes. Recorded in [`roadmap.md`](../roadmap.md#content-slice-owner-request-2026-10-13).
- **Pending M0 items don't block it.** Nothing in this slice depends on the WASM module host, the agent, or the open S1/S3/S6 gates.

## Done when (the slice DoD)

A scripted e2e test (Playwright, `e2e/tests/import-and-edit.spec.ts`) passes against a fresh database. The test:

1. Starts `cms serve` with an empty DB and data root, then creates an admin with `cms user create`.
2. Logs in to `/admin`.
3. Uploads the fixture WXR (`fixtures/wp/basic-site.xml`, with its uploads directory) in **Import → WordPress**, runs the import, and sees a report:
   - counts for posts, pages, attachments, categories, tags and authors
   - a list of unsupported blocks and shortcodes per item
4. Opens an imported page's **old WordPress URL** on the public site and gets 200 (or a 301 to the new URL), with the title, body text and an imported image.
5. Edits that page in the admin's Tiptap editor (changes a paragraph, adds a heading), saves and publishes.
6. Reloads the public URL and sees the edit.
7. Re-runs the same import and gets no duplicates (idempotent through the ID map), and the edited page isn't overwritten unless "overwrite" is ticked.

Each crate also has unit and integration tests. `cargo test --workspace`, `cargo clippy --workspace -- -D warnings` and the admin's `npm run build` and `npm test` pass.

## Layout

```
Cargo.toml                    workspace (members = crates/*), shared [workspace.dependencies]
crates/
  cms-schema/                 TOML object-type schemas → validation, DDL (ported from spikes/s2-schema)
  cms-richtext/               Tiptap JSON → HTML (ported from spikes/s4-render) + slice nodes below
  cms-wp/                     pure WordPress logic: WXR parser, block parser, classic/wpautop → Tiptap,
                              shortcodes, PHP unserializer (scalars/arrays only), WP password verifiers
  cms-core/                   server library: config, db pool, core migrations, auth, objects service,
                              routes, media, theme render, REST API, importer service
  cms/                        the `cms` binary (clap): serve, migrate, user create, import wxr
admin/                        Vue 3 + Vite + TypeScript admin (Tiptap 3), built to admin/dist, served at /admin
themes/default/               minijinja theme (sections, templates, tokens.json, assets)
schemas/core/                 core.article.toml, core.page.toml (first-party types)
fixtures/wp/                  basic-site.xml + uploads/ (real WordPress export, see below)
e2e/                          Playwright tests
```

Crates other than these (cms-host, cms-sdk, builder, …) come with their own cards later.

## Runtime and config

- **Config:** `cms.toml` (optional) overlaid by env vars:
  - `CMS_DATABASE_URL` (default `postgres:///wordrust?host=/tmp`)
  - `CMS_DATA_DIR` (default `./data`)
  - `CMS_BIND` (default `127.0.0.1:8080`)
  - `CMS_BASE_URL` (default `http://127.0.0.1:8080`)
- **Data root:** only uploads live on disk:
  - originals are content-addressed at `data/uploads/originals/<sha256[0..2]>/<sha256>.<ext>`
  - files are staged in `data/uploads/.incoming/`, then fsynced and renamed
  - everything else is in Postgres
- **CLI:**
  - `cms serve`
  - `cms migrate`: core migrations, then object-type tables from `schemas/`
  - `cms user create --email --name --role admin [--password]`
  - `cms import wxr <file> [--uploads <dir>] [--fetch-media] [--overwrite]`
  - `cms domain change --from <old url>` / `cms domain status` (E04-13; see below)
- **Moving to a new domain (E04-13):** set `CMS_BASE_URL` to the new address and restart, then run `cms domain change --from https://old.example` (or, as a stepped-up admin, `POST /api/v1/site/domain-change {from}`). The old host answers 301 to the same path and query on the new address straight away (point its DNS at the server and keep its certificate until search engines have caught up), and a resumable core job (`core.domain-change`) rewrites absolute links to the old host in every rich-text field: link `href`, image `src`, embed `url`, and `href`/`src`/`srcset`/`poster` inside legacy HTML. Plain text that merely mentions the old address is left alone. Progress: `cms domain status` or `GET /api/v1/site/domain-changes`.
- **Startup:** `serve` runs migrations automatically. `/healthz` returns 200; `/readyz` returns 503 until the DB is reachable.

## Database (core migrations, `cms-core/migrations/`)

| Table | Purpose |
|---|---|
| `core_migrations` | applied core migration versions |
| `object_types` | applied schema id, version, hash |
| `users` | id uuid v7, email unique, display_name, role (`admin`, `editor`, `author`), password_hash (argon2id, or a WP hash rehashed on login), created_at |
| `sessions` | id = SHA-256 of a 256-bit token, user_id, csrf_token, expires_at, created_at |
| `media` | id, sha256, filename, mime, bytes, width, height, alt, caption, title, created_at, author_id |
| `routes` | path (unique per locale), target_type, target_id, kind (`object`, `redirect`), status_code, created_at |
| `terms` / `term_assignments` | taxonomy (`core.category`, `core.tag`), slug, name, parent; (type, object_id, term_id) |
| `revisions` | type, object_id, rev, data jsonb, author_id, created_at (one row per save) |
| `audit_log` | at, actor, action, target, details jsonb |
| `import_runs` | id, source, status, started_at, finished_at, report jsonb |
| `import_id_map` | run source key (site URL), wp_type, wp_id → target_type, target_id; unique (source, wp_type, wp_id) |
| `settings` | key, value jsonb (site title, tagline, permalink structure) |

Object types get generated tables (`obj_core_article`, `obj_core_page`) from `schemas/core/*.toml` through `cms-schema`'s DDL, with the system columns from [data-model §5.1](../data-model.md#51-system-columns).

## Object types

- **`core.article`** (WordPress posts). Label "Posts".
  - Fields: title, slug, excerpt, body (`richtext`), featured_image (ref media), categories and tags (`terms`), seo_title, seo_description.
  - Route `/{yyyy}/{mm}/{slug}` by default, matching the common WordPress permalink.
- **`core.page`**. Label "Pages".
  - Fields: title, slug, body (`richtext`), parent (ref core.page), menu_order, template, featured_image, seo_title, seo_description.
  - Route `/{parent-path}/{slug}`.
- **Statuses:** draft, scheduled, published, trash (and private → draft with a flag in the report).
- **Slice simplification:** the page body is a single `richtext` field, not a section list. The theme's page template is a fixed section list (header, body, footer) that renders it. Section-list page bodies (E04-04) come in M1, and the importer's block → section mapping targets them then. This keeps editing to one Tiptap editor.

## Rich text (Tiptap JSON)

`cms-richtext` renders the S4 node set (paragraph, heading, lists, blockquote, codeBlock, hardBreak, horizontalRule, image, link/bold/italic/strike/code/underline marks), plus these slice nodes:

| Node | Attrs | HTML | Admin editor |
|---|---|---|---|
| `image` | src (media URL), alt, title, width, height, mediaId | `<img>` (with `<figure><figcaption>` when caption is set) | Image extension with a media picker |
| `legacyHtml` | html (sanitised with ammonia), source (`block:<name>` or `shortcode:<name>`), note | the sanitised HTML in `<div class="legacy-html">` | atom node: shows a preview and an "Edit HTML" textarea |
| `embed` | url, provider | `<figure class="embed"><a href=url>url</a></figure>` (oEmbed later) | atom node with a URL field |
| `gallery` | images: [{src, alt, mediaId}] | `<figure class="gallery">` grid | atom node |

Unknown nodes render their children and log a warning (never panic). The admin and the renderer must agree: the Node golden test in `cms-richtext` covers the S4 nodes, and the slice nodes are covered by Rust snapshot tests plus a Vitest test in the admin that round-trips the JSON.

## REST API (`/api/v1`, JSON)

- **Auth:** a session cookie `cms_session` (HttpOnly, SameSite=Lax, Secure when the base URL is https). Every mutating request needs the `X-CSRF-Token` header, which must match the session's token. Errors use the shape `{ "error": { "code", "message", "fields"? } }`.
- **Session:** `POST /auth/login {email,password}` → `{user, csrf_token}`; `POST /auth/logout`; `GET /auth/me`.
- **Types:** `GET /types` (type ids, labels, field lists for generated forms).
- **Objects:**
  - `GET /objects/{type}?status=&q=&cursor=&limit=` → `{items, next_cursor}`, each item carrying id, title, status, updated_at, url
  - `GET /objects/{type}/{id}`
  - `POST /objects/{type}`
  - `PATCH /objects/{type}/{id}` with `{version, …fields}`. A version mismatch returns 409.
  - `DELETE /objects/{type}/{id}` moves the item to trash.
- **Media:**
  - `POST /media`: multipart; mime is sniffed; maximum 25 MB.
  - `GET /media?cursor=`
  - `PATCH /media/{id}`: alt, caption.
- **Terms:** `GET /terms/{taxonomy}`.
- **Import:**
  - `POST /imports/wxr`: multipart with the WXR file, an optional zip of `wp-content/uploads`, and the options fetch_media and overwrite. Returns `{run_id}` and runs as a background task.
  - `GET /imports/{run_id}` → `{status, progress, report}`.
  - `GET /imports`.
- **Public:**
  - Media is served at `/media/{sha256}/{filename}` with immutable caching.
  - Everything else goes through the route table: an object route renders through the theme, a redirect returns 301, and anything else is a 404 rendered by the theme.
  - `/` renders the home template (latest posts).
  - `/category/{slug}` and `/tag/{slug}` are archives.
  - `/search?q=` (or `/?s=`) is the site search: published posts and pages, best match first (E03-13).

Editors and admins may edit everything. Authors may edit only their own articles. Anonymous visitors see published items only.

### Content API (`/api/v1/content`, E04-12)

The public, `wp/v2`-like CRUD API for integrations, alongside the admin's `/objects` endpoints:

- `GET /content/{type}?status=&search=&cursor=&per_page=` → `{items, next_cursor}` with **full** objects (every field, terms as id arrays, `url`, `path`), newest change first, keyset-paginated, one SQL query per page. `GET /content/{type}/{id}`, `POST /content/{type}`, `PATCH /content/{type}/{id}` with `{version, …fields}`, `DELETE /content/{type}/{id}` (trash).
- **Callers:** visitors (no credentials) read public items only and can't write or filter by status; the admin session (cookie + `X-CSRF-Token`) sees every status; a personal access token (`Authorization: Bearer wrpat_…`) needs `content:read` to read, `content:write` to write drafts and `content:publish` to publish or change public content. The objects service's role checks apply to sessions and tokens alike.
- **`GET /openapi.json`** (public) is the OpenAPI 3.1 document for the active release, generated from the type registry: list/create and read/update/trash paths plus object, create and update schemas for every content type. It changes with releases, so it's built per request rather than derived from Rust types (utoipa) [I].

## Theme (`themes/default`)

minijinja, set up as in S4: auto-escape, strict undefined, fuel per section, compiled once.

- **Templates:** `home`, `article`, `page`, `archive`, `404` as JSON section lists.
- **Sections:** `site-header` (title, nav of top-level pages by menu_order), `article-header`, `richtext-body`, `post-list`, `site-footer`.
- **Rich text:** reaches templates as **cached HTML** ([S6](../research/spikes/s6-perf.md)). The cache is keyed by (type, id, version), held in memory with moka.
- **Quality:** semantic HTML, a skip link, visible focus and WCAG 2.2 AA contrast. Inline CSS from `tokens.json` → CSS variables.

## Admin (`admin/`)

Vue 3 + Vite + TypeScript + vue-router + Tiptap 3. Production assets are built to `admin/dist` and served by `cms` at `/admin`; the dev server proxies to `cms`.

- **Screens:**
  - Login
  - Dashboard: counts, plus a link to import
  - List per type: search, status filter, cursor paging
  - Edit (described below)
  - Media library
  - Import → WordPress (described below)
- **Edit screen:**
  - Title, slug, status, Tiptap body with a toolbar, excerpt (articles), parent and template (pages), featured image, SEO fields.
  - Save drafts, Publish, and "View" (opens the public URL).
  - Shows the 409 conflict message.
- **Import → WordPress:**
  - Upload the WXR and an optional uploads zip, with "fetch media from the original site" and "overwrite edited items".
  - Shows progress while the import runs, then the report: counts, warnings per item with links to edit them, and redirects created.
- **Accessibility:** labels, keyboard operable, focus management on route change, and no axe serious issues on these screens.
- **API types:** hand-written in `admin/src/api.ts` for the slice. OpenAPI generation (E01-04) comes later.

## Importer (`cms-wp` + `cms-core::import`)

- **Parser:** streaming with quick-xml (WXR 1.0–1.2), reading:
  - channel: title, link, base_site_url, base_blog_url
  - `wp:author`, `wp:category`, `wp:tag`, `wp:term`
  - items: post_id, post_type, status, post_name, post_parent, menu_order, post_date_gmt (falling back to post_date when it's zero), `content:encoded`, `excerpt:encoded`, link, guid, `wp:postmeta`, `wp:attachment_url`, category/tag refs
- **Postmeta:**
  - `_thumbnail_id` → featured_image
  - `_wp_page_template` → template, reported if unknown
  - `_yoast_wpseo_title` / `_yoast_wpseo_metadesc` and `rank_math_title` / `rank_math_description` → SEO fields
  - `_wp_attachment_image_alt` → alt
  - `_wp_attachment_metadata` → PHP-unserialised for width and height
- **Content conversion:**
  - **Block content** (`<!-- wp:` present) is parsed with the WordPress block grammar, ported from `parse_blocks` / the block parser spec.
    - Mapped to Tiptap: core/paragraph, heading, list, list-item, quote, image, code, preformatted, separator, spacer (dropped), gallery, embed and the core-embed variants, and html (→ legacyHtml).
    - Wrappers are flattened into their inner blocks: group, columns, column, cover inner content, buttons/button (→ a paragraph with a link).
    - Anything else → `legacyHtml` holding the block's saved HTML, reported as unsupported with its block name.
  - **Classic content:** `wpautop` (ported from `formatting.php`), then HTML → Tiptap with html5ever. Shortcodes:
    - `[caption]` → image with a caption
    - `[gallery ids=…]` → gallery
    - `[embed]` and bare oEmbed URL lines → embed
    - anything else → `legacyHtml` with source `shortcode:<name>`, reported
- **Media:**
  - Attachments are taken from `--uploads <dir>` or the uploaded zip by matching the path after `/wp-content/uploads/`. With `fetch_media` set, they're fetched over HTTP from `attachment_url` (the destination must be a public address, at most 25 MB, with a timeout).
  - Files are deduplicated by sha256.
  - Every `/wp-content/uploads/…` URL in content (including `-WxH` size variants and `-scaled`) is rewritten to the new media URL, using lol_html.
- **Authors:**
  - Authors become users with role `author` and an unusable password (never admin). The report lists them, because they need a reset.
  - WordPress hashes aren't in WXR. The `$wp$2y$`, `$P$` and `$2y$` verifiers ship in `cms-wp` now (unit-tested against real hashes) for the later DB-dump/CSV source.
- **URLs:**
  - Each item gets the route its type's pattern produces.
  - If the old permalink path (from `link`) differs, a 301 redirect route is created.
  - `?p=ID` and `?page_id=ID` links get redirects too.
  - Internal links in content that point at the old site are rewritten to new paths.
- **Idempotency:** `import_id_map` keyed by (base_site_url, wp type, wp id). A re-run updates only items the importer created and nobody has edited since (the revision author is the importer), unless overwrite is set.
- **Report** (stored in `import_runs.report`): counts per type, a skipped list with reasons, unsupported blocks and shortcodes per item, media failures, redirects created, and users created.
- **Safety:**
  - XML external entities are disabled (quick-xml doesn't resolve them; the parser asserts this).
  - Zip-slip is checked on the uploads zip.
  - The PHP unserializer never instantiates objects (`O:` → an error value, reported).

## Fixture

`fixtures/wp/` contains a **real WordPress export**, produced by `fixtures/wp/generate.sh`. The script uses the WordPress Playground CLI (`npx @wp-playground/cli`) with a Blueprint that does three things:

1. Creates the content:
   - about 12 posts and 6 pages, including nested pages
   - categories and tags
   - block content using the core blocks above, plus one unknown plugin block
   - classic content with `[caption]`, `[gallery]`, an unknown shortcode and an oEmbed line
   - 4 images
   - Yoast meta added as raw postmeta
2. Runs `wp export`.
3. Copies `wp-content/uploads`.

The generated XML and uploads are committed, so CI doesn't need Node or network. If Playground can't run here, a hand-built WXR following `wp-admin/includes/export.php` (WordPress 7.1.3) is used instead, and the README notes it.

## Cards covered

The slice implements these cards fully or in the thin form noted. The rest of each card stays open in the backlog.

- **Foundation:** E01-01, E01-02, E01-03 (no CI or compose yet: E01-06, E01-07, E09d-*).
- **Objects:** E03-01, E03-02, E03-03, E03-04, E03-07 (single-table queries, no dataloader), E03-09, E03-10.
- **Auth:** E02-01, E02-02, E02-03, E02-05 (fixed roles, not `site.toml`), E02-10 (verifiers only; no DB-dump user source yet).
- **Content and media:** E04-01, E04-02, E04-03, E04-04 (rich-text body instead of a section list), E04-10 (redirects and 404), E05-01 (no re-encode or variants).
- **Theme and admin:** E06-01, E06-02, E06-03, E06-04, E06-05, E01-04 (hand-written API client), E07-01, E07-02, E07-03.
- **Import:** E14-01, E14-02, E14-03, E14-05 (with an ID map, no staging DB), E14-06, E14-07, E14-08, E14-09 (no variants), E14-11, E14-13 (report UI).

## Known gaps

Updated 2026-10-16. The importer's gaps belong to M5 (E14); the rest of the slice's original gaps were closed in M1.

- **Not imported yet (M5, E14):**
  - menus (counted, not imported)
  - comments
  - custom post types and custom taxonomies
  - users' WordPress passwords: WXR has no hashes, so imported authors need a reset (E02-10, E14-10)
- **Media:** imported WordPress sizes (`-WxH` URLs) all map to the original file rather than to E05-03 variants (E14-09).
- **Pages:** imported pages keep a single rich-text body; they aren't converted to section lists (E14-06).
- **Robustness:**
  - An import left running across a server restart isn't marked failed.
  - The login limiter is in memory, per process.
- **Closed in M1:** password reset (E02-07), users admin (E02-09), settings screens (E07-08), image variants (E05-03), section-list pages (E04-04), the compose file, read-only containers and the rebuild-survival e2e (E01-07, E09d-02, E09d-09).
