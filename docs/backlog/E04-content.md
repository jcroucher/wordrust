# E04 Content features

- **Goal.** WordPress-familiar editorial features on the object engine:
  - Article and Page types, a Tiptap editor with a Rust renderer
  - scheduling, previews, trash
  - taxonomies UI, menus
  - SEO, sitemap/RSS, redirects
  - REST and the domain-change flow
- **Milestones.**
  - M0.5: Article type, `cms-richtext`, minimal editor.
  - M1: everything else.
- **Dependencies.**
  - E03 (objects, revisions, terms, routes)
  - E06 (rendering)
  - E07 (admin shell)
  - E10/E09b jobs for scheduling (the job queue lands in E08-05)
- **Effort.** 3–4 wk (PLAN §16). Task sum 16.5–19 d (≈ 3.3–3.8 wk).

---

### E04-01 `core.article` type and public route [SK]
**Description:** A first-party Article schema (title, slug, excerpt, body richtext, tags, published_at) with route `/blog/{slug}` [I]. Editorial statuses: draft, scheduled, published, archived, trash.
**Acceptance criteria:**
- Creating and publishing via the service makes the article reachable at its route (200).
- A draft gets a 404 for anonymous users.
**Test plan:** e2e `content/publish-article.spec`.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** The final permalink default is a setting (E04-10).

### E04-02 `cms-richtext` Tiptap JSON → HTML renderer [SK]
**Description:** Productionise E00-12: core nodes and marks, sanitised links (ammonia policy), heading IDs, image nodes resolving media refs. Golden-tested against `@tiptap/html` in CI. Includes the rich-text HTML cache per field + version (§7 tier 3).
**Acceptance criteria:**
- 100% golden match on the corpus.
- `javascript:` and `data:` links render as `href=""`, matching Tiptap's `isAllowedUri`.
- `rel="noopener"` is added only to external links that open in a new tab.
- Unknown nodes render their children and log, or fall back to `legacy-html`. The S4 prototype failed hard here.
- Goldens are generated with the admin's real extension configuration. The admin Link extension uses `HTMLAttributes: { target: null, rel: null }`, because Tiptap's default puts `target="_blank" rel="noopener noreferrer nofollow"` on every link ([S4](../research/spikes/s4-render.md)).
- A cache hit on unchanged version is shown by a counter metric.
- Rich-text fields reach templates only as cached HTML, never as the AST. In [S6](../research/spikes/s6-perf.md) passing the 6.6 KB AST into the template context cost 1,385 µs per page at p50; cached HTML cost 91 µs and doubled uncached-page throughput.
**Test plan:** A CI golden job (Node goldens + Rust compare). A sanitiser unit test.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —

### E04-03 Tiptap editor widget in admin [M1]
**Description:** A Tiptap 3 Vue editor for `richtext` fields, saving JSON. Toolbar: headings, lists, link, bold/italic, code, quote, image placeholder.
**Acceptance criteria:**
- Edit → save → reload round-trips the JSON unchanged.
- Server render matches the editor HTML for the corpus nodes.
**Test plan:** Playwright `admin/richtext.spec`.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M1
**Deferred from the skeleton** (PLAN open decision 6, resolved 2026-10-13): the skeleton edit form uses a plain multi-line text input that saves paragraph nodes; the renderer (E04-02) stays in the skeleton.
**Assumptions:** —

**Status:** done 2026-10-16 (`admin/src/editor/`; see [content-features.md](../content-features.md#rich-text-editor-e04-03)). [V] The Tiptap 3 editor (headings, bold/italic/underline/strike/code, link, lists, quote, code block, rule, image, gallery, embed, custom HTML, undo/redo; WAI-ARIA toolbar with roving tabindex) was already the edit form's `richtext` widget; finished here: the link/embed popover was a `<form>` nested in the item's edit form, so applying a link also saved the item (now a labelled group; Enter applies; regression test in `admin/tests/editor.test.ts`), and toolbar buttons keep the editor's selection on mouse down. [V] Server render matches the editor: `admin/tests/richtext-parity.test.ts` loads all 334 golden-corpus documents (34 hand-written + 300 seeded) into the editor with the admin's real extensions and records the JSON it saves and the HTML it shows (`crates/cms-richtext/tests/fixtures/editor/corpus.json`); `cms-richtext`'s `editor_parity` renders that JSON on the server: 334/334 identical. The saved JSON also round-trips through the editor unchanged. [V] e2e `admin/richtext.spec` (`e2e/tests/admin/richtext.spec.ts`) passes locally: toolbar formatting from keyboard and mouse, publish, reload, save again with the stored JSON unchanged, public page structure, axe clean. [I] Image "placeholder": images come from the media picker (no empty placeholder node).

### E04-04 `core.page` type with section-list body
**Description:** Page type whose body is a section list (ADR-005) using the theme's sections. Hierarchical parent. Template selection.
**Acceptance criteria:**
- A page with 3 sections renders.
- A child page route is `/parent/child`.
- A template switch changes the layout.
**Test plan:** e2e `content/page.spec`.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M1
**Assumptions:** Section-list editing UI is basic (a form per section). The visual editor comes in M6.

**Status:** done 2026-10-16 (`core.page` v3; see [content-features.md](../content-features.md#section-list-pages-e04-04) and [module-theme-formats §4.3](../module-theme-formats.md#43-json-templates)). [V] `sections` (`type = "json"`, `widget = "sections"`, stored in `ext`, no migration): a page with sections renders them in place of its template's `body` section (ids become `page-<id>` in `data-cms-id`); a page without sections keeps its rich-text body; a **Body** section places the body among the sections. [V] Writes are shape-checked in core (≤ 50 sections, unique `[a-z0-9-]` ids, known keys) and checked against the active theme (`Renderer::validate_sections`: a section type pages may use, valid settings), 422 on `sections`; a section a later theme lacks is skipped when rendering, not fatal. [V] Hierarchical parent (`/parent/child`) and template choice (`page.full-width`) were already built and work with sections. [V] Both themes gain **Hero** and **Text** sections (new `richtext` setting type, rendered through the rich-text cache, never the AST in context); `pages = false` keeps `h1`-owning sections out of page bodies. [V] Admin: `SectionsEditor` (add, Move up/down, remove, settings forms generated from `GET /api/v1/appearance/sections`; keyboard only, focus follows the section, announcements, axe clean). [V] Caches: page sections' fragments are keyed by a hash of their settings; the page cache follows the item's existing tags; stale-page test in `crates/cms-theme/tests/page_sections.rs`. [V] e2e `content/page.spec` (`e2e/tests/content/page.spec.ts`, DoD 1.3) passes locally: a page built from three sections with the keyboard renders them in order under its parent, a template switch changes the layout, axe clean on the editor and the page, and a scheduled page goes live. [I] Blocks inside page sections aren't editable in the admin yet (the API accepts them); no drag and drop (buttons are the keyboard-equal way, WCAG 2.5.7).

### E04-05 Scheduling job and publish transitions
**Description:** `scheduled` status with `published_at` in the future. A cron job on the E08 queue publishes on time and emits `content.<type>.published@1`.
**Acceptance criteria:**
- The article publishes within 60 s of its time [I].
- The event is emitted exactly once (idempotent on retry).
**Test plan:** Integration test with clock injection. A job retry test.
**Priority:** P0 · **Effort:** 1 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-14 ([content-features.md](../content-features.md)). [V] The core cron job publishes `scheduled` items whose time has come and emits `content.<type>.published@1` exactly once, also across a job retry; a time already past publishes on save. Tests: `crates/cms-core/tests/content.rs` (clock injection and a retry), e2e `content/schedule` in `e2e/tests/content-m1.spec.ts`.

### E04-06 Preview tokens
**Description:** Signed, expiring preview links for drafts and revisions, which render with draft data.
**Acceptance criteria:**
- The preview URL shows the draft.
- After expiry it returns 404.
- Preview responses send `Cache-Control: no-store` and are never full-page cached.
**Test plan:** Integration test plus a cache assertion.
**Priority:** P1 · **Effort:** 1 d · **Milestone:** M1
**Assumptions:** 24 h default expiry [I].

**Status:** done 2026-10-14 ([content-features.md](../content-features.md)). [V] Signed, expiring preview links for drafts and revisions render with draft data through the theme; a changed signature, another item or an expired link is a 404; responses are `no-store` and never enter the page cache. Tests: `crates/cms-core/tests/content.rs` `preview_links_show_drafts_and_revisions_and_are_never_cached`, `crates/cms-theme/tests/render.rs` `draft_previews_render_through_the_theme`, `crates/cms-theme/tests/page_cache.rs`.

### E04-07 Trash, restore and sticky
**Description:** Soft-delete to trash. Restore. Permanent delete after N days via a job [I: 30]. A sticky flag for articles.
**Acceptance criteria:**
- Trashed items disappear from public lists and routes.
- Restore brings back the route.
- Sticky items sort first in `content.latest` [I].
**Test plan:** Integration tests.
**Priority:** P1 · **Effort:** 1 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-14 ([content-features.md](../content-features.md)). [V] Trashed items leave public lists and routes, restore brings the route back, and the nightly `core.content.purge_trash` job deletes them after `content.trash_days` (default 30; audited `object.purge`); sticky posts sort first. Tests: `crates/cms-core/tests/content.rs` `trash_restore_and_purge_after_retention`, `sticky_posts_sort_first`.

### E04-08 Taxonomy admin and term archives
**Description:** Admin UI for categories and tags. Public term archive routes with pagination.
**Acceptance criteria:**
- `/category/{slug}` lists its posts.
- Pagination links work.
- An empty term returns 200 with an empty state [I].
**Test plan:** e2e `content/taxonomy.spec`.
**Priority:** P1 · **Effort:** 1–1.5 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 ([content-features.md](../content-features.md#terms-e03-12-e04-08)). [V] Admin **Taxonomies** screen (add, edit, re-parent, delete, counts); `/category/{slug}` and `/tag/{slug}` archives (categories include child categories) with pagination; an empty term is a 200 with the theme's empty state; a new slug leaves a 301. Tests: `crates/cms-theme/tests/render.rs` (`term_archives_paginate_and_an_empty_term_is_a_page`, `archives_and_not_found_use_the_theme`, `category_archives_include_child_categories`) and e2e `content/taxonomy` (`e2e/tests/content/taxonomy.spec.ts`, axe on the admin screen and the archive).

### E04-09 Menus
**Description:** A menu object with nested items (link, object ref, term ref) and theme menu locations. The `navigation.items.transform@1` filter point.
**Acceptance criteria:**
- A menu with nested items renders in the header location.
- A deleted referenced page drops out of the menu.
**Test plan:** Integration + e2e `content/menus.spec`.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-14 ([content-features.md](../content-features.md)). [V] Menus with items nested up to three levels (object, term, URL), assigned to theme locations; references resolve at request time and a missing, trashed or non-public target drops out with its children moving up. Tests: `crates/cms-core/tests/content.rs` `menus_validate_assign_and_drop_gone_targets`, `crates/cms-theme/tests/render.rs` `an_assigned_menu_replaces_the_page_navigation`, e2e `content/menus`. The `navigation.items.transform@1` filter point runs on every `navigation.menu@1` result since 2026-10-18 (E08-08).

### E04-10 Permalinks, redirects and 404
**Description:** Permalink settings. Automatic 301 when a slug changes. Manual redirect rules (exact + prefix). 404 template.
**Acceptance criteria:**
- After a slug change, the old URL returns 301 to the new one.
- Redirect loops are rejected at save time.
**Test plan:** Integration tests.
**Priority:** P0 · **Effort:** 1–1.5 d · **Milestone:** M1
**Assumptions:** Regex redirects are post-MVP [I].

**Status (permalink settings):** done 2026-10-16 with E07-08 (the redirects, slug-change 301s and 404 template were already built; see [content-features.md](../content-features.md#redirects-e04-10)). [V] Per-type patterns (`{yyyy}` `{mm}` `{dd}` `{slug}`), validated; saving re-routes every item in one transaction, old public paths 301, collisions refuse the change with nothing written; `crates/cms-core/tests/settings.rs`. [I] Hierarchical types keep `/{path}`; other processes pick up a change on restart; re-routing is synchronous.

**Status:** done 2026-10-14; permalink settings 2026-10-16 with E07-08 ([content-features.md](../content-features.md)). [V] A slug change leaves a 301 that beats manual rules; manual rules (exact and prefix) reject loops at save time; the theme's 404 template keeps the site chrome. Tests: `crates/cms-core/tests/content.rs` (`redirect_rules_match_and_loops_are_rejected`, `slug_change_redirect_still_works_and_beats_rules`), `crates/cms-core/tests/settings.rs` (permalinks).

### E04-11 SEO fields, sitemap and RSS
**Description:** Per-object SEO fields (title, meta description, canonical, noindex, OG image). `seo.meta.transform@1` filter. `/sitemap.xml` (index + per type). RSS/Atom feeds for articles.
**Acceptance criteria:**
- The sitemap validates against the sitemaps.org XSD.
- The feed validates (W3C feed validator offline [I]).
- `noindex` items are excluded from the sitemap.
**Test plan:** XSD validation in CI. e2e checks of the meta tags.
**Priority:** P0 · **Effort:** 1.5–2 d · **Milestone:** M1
**Assumptions:** Matching Yoast/RankMath data is an M8 importer concern.

**Status:** done 2026-10-16 except feed validation ([content-features.md](../content-features.md)). [V] Per-object SEO fields (title, description, canonical, noindex, share image) render as meta and share tags; `/sitemap.xml` index plus per-type sitemaps leave out `noindex`, drafts and private media. [V] Every sitemap document is validated against the sitemaps.org XSDs (vendored in `fixtures/xsd/`) with `xmllint` in `crates/cms-core/tests/content.rs`; CI installs `libxml2-utils` and sets `CMS_REQUIRE_XMLLINT=1`, so a missing validator fails there. RSS 2.0 and Atom 1.0 are checked for well-formedness and required elements only: no offline W3C feed validator is wired in [I]. The `seo.meta.transform@1` filter point runs on every page's SEO meta since 2026-10-18 (E08-08).

### E04-12 Content REST API
**Description:** `wp/v2`-like CRUD REST for every editorial type, generated from the registry with utoipa docs. PAT and session auth. Cursor pagination.
**Acceptance criteria:**
- The OpenAPI document lists every type's endpoints.
- Permission predicates apply (anonymous sees only published content).
- p95 ≤ 10 ms for a 20-row query (§7).
**Test plan:** A contract test from the OpenAPI document. The E15 perf scenario.
**Priority:** P0 · **Effort:** 1.5–2 d · **Milestone:** M1
**Assumptions:** The `wp/v2` read shim is M10.

**Status:** done 2026-10-14 (`api::content`, `api::openapi`, `objects::rest`; see [content-slice.md](../slices/content-slice.md#content-api-apiv1content-e04-12)). [V] `/api/v1/content/{type}` CRUD for every content type of the active release, for visitors (public items only, read-only), sessions (cookie + CSRF) and PATs (`content:read`/`write`/`publish` scopes over the same role checks as REST and MCP). Lists return full objects in one SQL round trip (terms by subquery, canonical path by join) with `(updated_at, id)` cursor pagination. [V] `GET /api/v1/openapi.json` is generated from the type registry per request; `crates/cms-core/tests/content_api.rs` checks that it lists list/create/read/update/trash for every content type (and none for taxonomies) and validates every response the test gets (201, 200, 204, 404, 409, 422) against the documented schema with `jsonschema` — which caught optional fields documented as non-nullable. Also tested: drafts and future-scheduled items invisible to visitors (list and by id), status filter refused for visitors, CSRF still required for cookies, PAT scopes (read-only token can't write, write-only token can't publish or edit/trash live items), cursor walk returns every item once. [S] Latency: p95 16 ms for a 20-row page over 200 articles in the debug build, in process (printed by the test, bounded at 100 ms); the §7 ≤ 10 ms target on the reference box is for the E15 perf job (claimed by the parallel session), not measured here. [I] The OpenAPI document is hand-built JSON rather than utoipa derives, because the types are runtime data. Not done: `search` is a plain FTS filter here (ranking is E03-13); `refs` fields read as `null` as in `GET /objects`; no ETag/conditional GET yet.

### E04-13 Domain change flow
**Description:** Change the site URL: update settings, rewrite absolute internal URLs in rich text (lol_html for HTML, AST walk for Tiptap), and add a redirect from the old host.
**Acceptance criteria:**
- After the change, there are 0 internal links to the old domain on a 100-post fixture.
- The old host returns 301.
**Test plan:** Integration test with a link crawler (the E14 parity crawler, or a simple version) [I].
**Priority:** P1 · **Effort:** 1–1.5 d · **Milestone:** M1
**Assumptions:** Runs as a resumable job.

**Status:** done 2026-10-14 (`cms_core::domain`, migration `0012_domain.sql`, `cms domain change|status`, `POST /api/v1/site/domain-change`; see [content-slice.md](../slices/content-slice.md#runtime-and-config)). [V] The site's address stays `CMS_BASE_URL` (config); the flow starts after it points at the new host: it records the change (`domain_changes`), adds the old host to the `site.previous_hosts` setting (and `site.base_url`), writes one audit row, and queues the core job `core.domain-change`. [V] A middleware answers any request whose `Host` is a previous host with a 301 to the same path and query on the new base; requests for the configured host skip the lookup. [V] The job walks every content type's rich-text columns in id order, `BATCH` = 50 rows per transaction, committing each batch with its cursor, so a killed job resumes without rescanning; it rewrites `href`/`src`/`url` attributes in the Tiptap AST and `href`/`src`/`srcset`/`poster` in `legacyHtml` blocks with lol_html, matching the old host exactly (scheme-insensitive, `//host` too; look-alike and sub-domains untouched), and bumps each changed item's `version` (which also invalidates its cached HTML). [V] `crates/cms-theme/tests/domain_change.rs`: 100 posts (90 with links in every form, 10 without), step-up required, the current address refused, the old host 301s at once (case-insensitive, path and query kept), one batch then a worker tick finishes with every post scanned exactly once, then a crawl of all 100 public pages through the default theme finds 0 `href`/`src`/`srcset` URLs on the old host; external and look-alike links survive; re-running is a no-op; editors get 403. [I] No revision row per rewritten item (one audit row for the whole change). Not done: no admin screen for it yet (API and CLI only — the settings screens are E07-08); links stored outside rich text (menus, SEO fields, `url` fields) aren't rewritten; the redirect list lives in `settings`, so it's lost if settings are reset.
