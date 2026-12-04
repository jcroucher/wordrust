# Content features (M1, as built 2026-10-14, updated 2026-10-16)

What M1 added on top of the [content slice](slices/content-slice.md): scheduling, revisions and autosave, preview links, trash purge and sticky posts, term management, menus, redirect rules, SEO output (sitemap, feeds, share tags), section-list pages and the finished rich-text editor. Cards: E03-11, E03-12, E04-03 to E04-11 ([backlog](backlog/E04-content.md)).

Schema changes are additive: `core.article` v2 adds `sticky`, `noindex` and `og_image`; `core.page` v2 adds `noindex` and `og_image`; `core.page` v3 (2026-10-16) adds `sections`. Core migration `0010_content.sql` adds `autosaves`, `menus`, `menu_locations`, `redirect_rules`, `revisions.restored_from` and the `content.trash_days` setting.

## Section-list pages (E04-04)

- **Model.** `core.page` v3 has `sections`: a JSON list of `{id, type, settings?, blocks?}` (at most 50; ids `[a-z0-9][a-z0-9-]{0,63}`, unique), stored in the item's `ext` column, so no migration. It's an ordinary field, so revisions, autosave, previews, REST, the content API, MCP and export/import carry it as they carry any other [I: not tested separately for sections].
- **Rendering.** A page with sections renders them in place of its template's `body` section; the template still supplies the header, the entry header (the page's `h1`) and the footer, so choosing a template (`page.full-width`) still changes the layout. A page with no sections (missing, `null` or `[]`) renders its rich-text `body` exactly as before. The **Body** section (`richtext-body`) places that body among the sections. Rendered ids are `page-<id>`. Details: [module-theme-formats §4.3](module-theme-formats.md#43-json-templates).
- **Section types.** Those the active theme offers to pages: `main`-region sections without `pages = false`. Both bundled themes offer **Hero** (heading, introduction, optional button, tinted or plain), **Text** (optional heading, rich text, normal or wide) and **Body**. `GET /api/v1/appearance/sections` (editors and admins) lists them with their settings for the editor.
- **Checks.** Core checks the shape on every write; the active theme checks types and settings (`422` with the problem on `sections`, e.g. `Section 2: this theme has no "carousel" section`). After a theme switch, a section the new theme lacks is skipped (logged) and the rest of the page renders.
- **Caching.** Pages are page-cached and invalidated by the item's existing tags (a sections edit is an item update). Each page section is fragment-cached with a hash of its settings in the key, so two pages never share a section's fragment. Rich-text settings render through the rich-text cache, keyed by item version.
- **Admin.** In the page editor, **Sections** lists the page's sections. Each has **Edit settings** (a disclosure with a form generated from the section's schema: text, long text, URL with a hint, number with min and max, select, colour token, checkbox, rich text), **Move up**, **Move down** and **Remove**, each described by the section's heading. **Add a section** picks a type, shows its description, and adds it with a fresh id. Focus follows the moved, added or removed section, and every change is announced in the live region. There's no drag and drop (buttons are the single-pointer and keyboard way, WCAG 2.5.7). Blocks inside page sections aren't editable here yet.

## Rich-text editor (E04-03)

- **Editor.** The `richtext` widget is a Tiptap 3 editor (`admin/src/editor/`) with a toolbar for paragraph, H2–H4, bold, italic, underline, strike, inline code, link, bulleted and numbered lists, quote, code block, horizontal rule, image and gallery (from the media library), embed, custom HTML (`legacyHtml`), undo and redo. It's a WAI-ARIA toolbar: one tab stop, arrow keys, Home and End, `aria-pressed` on toggles. Toolbar buttons don't take focus on mouse down, so the selection stays. The link and embed URL field is a labelled group, not a nested form: Enter applies, Escape cancels, and neither saves the item.
- **Parity with the site.** The editor's extensions match `cms-richtext`'s node table (links get no `target`/`rel`, as in the goldens). `admin/tests/richtext-parity.test.ts` loads the 334 golden-corpus documents into the editor and records the JSON it saves and the HTML it shows (`crates/cms-richtext/tests/fixtures/editor/corpus.json`; regenerate with `UPDATE_EDITOR_CORPUS=1`). `cms-richtext`'s `editor_parity` test renders that JSON on the server and requires the same HTML: 334/334 identical. The saved JSON also round-trips through the editor unchanged.

## Scheduling (E04-05)

- An item saved as `scheduled` with a future `published_at` waits. It is publicly visible from its time (reads treat `published_at <= now()` as public), and the core cron job `core.content.publish_scheduled` (every minute, on the E08 job queue) flips it to `published`.
- The flip (`objects::publish_due(state, now)`) claims due rows with `FOR UPDATE SKIP LOCKED` while they are still `scheduled`, bumps the version, writes a revision and an `object.publish_scheduled` audit row, and emits `content.<type>.saved@1` and `content.<type>.published@1` in the same transaction. A retry or a second worker finds nothing to do, so the event fires exactly once.
- `published@1` now means "the status became `published`" (on a save, or from the scheduler), not "became visible". Saving as `scheduled` with a time already past publishes immediately, as WordPress does.
- Every node runs the scheduler safely: occurrences are deduplicated by `cron:<job>:<time>`.

## Revisions, restore and autosave (E03-11)

| Endpoint | |
|---|---|
| `GET /api/v1/objects/{type}/{id}/revisions` | `{items: [{rev, author_id, author_name, created_at, status, version, title, restored_from}]}`, newest first |
| `GET …/revisions/{rev}` | the item as saved in that revision |
| `POST …/revisions/{rev}/restore` `{version}` | saves that revision's field values as a new version (and a new revision with `restored_from`); 409 on a stale version. Status and publish date are kept; terms that no longer exist are dropped |
| `GET / PUT / DELETE …/autosave` | the caller's autosave: `PUT {version, data: {…fields}}`. It never changes the item; a save by the same user clears it |

The admin edit screen shows the history (preview and restore per revision), autosaves every 30 s while there are unsaved edits, and offers a newer autosave for restore when the item is opened.

## Preview links (E04-06)

`POST /api/v1/objects/{type}/{id}/preview` `{rev?, ttl_hours?}` returns `{url, path, expires_at}`: `/_preview/{type}/{id}?exp=…&sig=…[&rev=…]`. The signature is an HMAC over type, id, revision and expiry with `data/secrets/content-preview.key`. Anyone with the link sees that one item until it expires (24 h by default, at most 7 days); after that, or with any change to the link, it is a 404. Responses are `Cache-Control: no-store`, `X-Robots-Tag: noindex, nofollow` and `Referrer-Policy: no-referrer`. Minting needs the right to edit the item. These are distinct from change-request previews (`/preview/<cr>`, [ai-agent.md](ai-agent.md)).

## Trash and sticky posts (E04-07)

- Trashed items leave public lists and routes; changing the status back restores the route.
- The nightly core job `core.content.purge_trash` deletes items whose last change (the trashing) is older than the `content.trash_days` setting (default 30; `0` turns purging off), with their term assignments, routes (including redirects to them), revisions and autosaves. Each item is deleted in its own transaction and audited as `object.purge`.
- `sticky` posts sort first in `content.latest@1` when the section passes `sticky = true` (the default theme's post list does, on the home page and archives).

## Terms (E03-12, E04-08)

- `PATCH /api/v1/terms/{taxonomy}/{id}` `{name?, slug?, description?, parent_id?}` and `DELETE …/{id}` (editors and admins; audited as `term.update` / `term.delete`). A parent that is the term itself or one of its descendants is a 422; a taken slug a 409. Deleting moves the term's children up to its parent.
- A slug change turns the old archive URL (`/category/old`) into a 301 to the new one.
- `GET /api/v1/terms/{taxonomy}` adds `count` (items using the term) and `path` (archive URL).
- Public lists can include child terms (`PublicListQuery::term_children`); category archives do.
- Admin: **Taxonomies** (`/admin/taxonomies/<taxonomy>`).

## Menus (E04-09)

- Themes declare locations in `theme.toml`: `[menus] primary = "Main navigation"` ([module-theme-formats §4.1](module-theme-formats.md#41-themetoml-i-syntax)). The renderer exposes them (`Renderer::menu_locations`).
- `GET/POST /api/v1/menus`, `GET/PATCH/DELETE /api/v1/menus/{id}` (`PATCH` takes `{version, name?, items?}`), `GET /api/v1/menu-locations`, `PUT /api/v1/menu-locations/{location}` `{menu_id|null}`. Changes need an editor or admin and are audited.
- Items nest up to three levels (200 items per menu): `{label, kind: "object", type, target}`, `{label, kind: "term", taxonomy, target}` or `{label, kind: "url", url}` (site paths, http(s) and mailto only), each with `children`.
- Rendering resolves references at request time (one query per referenced type, one for terms). An item whose target is missing, trashed or not public drops out and its children take its place. An empty label uses the target's title.
- The theme query `navigation.menu@1 {location, limit}` returns the assigned menu's items (`{title, path, children}`), or the top-level pages when no menu is assigned. The default theme's header uses it.
- **TODO (M2):** the `navigation.items.transform@1` filter point. Filter contracts don't exist yet (the registry rejects filter subscriptions), so `menus.rs` carries a TODO where the filter will run. `seo.meta.transform@1` is in the same position.
- Admin: **Menus** (`/admin/menus`).

## Redirects (E04-10)

- Automatic redirects (slug changes, renamed terms, imported WordPress URLs) stay in the route table.
- Manual rules: `GET/POST /api/v1/redirects`, `PATCH/DELETE /api/v1/redirects/{id}` with `{source, match: "exact"|"prefix", target, status_code: 301|302, note?}` (editors and admins; audited). A prefix rule keeps the rest of the path (`/old` → `/new` sends `/old/a` to `/new/a`).
- Rules are consulted only when the route table has nothing for the path, so a page always wins; an exact rule can't be created on a page's path, and replaces an automatic redirect at that path. Exact beats prefix; the longest prefix wins.
- Saving follows the redirect chain from the rule's source through routes and rules (including the new one) and rejects loops (`422 redirect_loop`), including a prefix that redirects into itself.
- Admin: **Redirects** (`/admin/redirects`).
- **Permalink settings** (2026-10-16, with E07-08): Settings → Permalinks, or `PATCH /api/v1/settings {"permalinks": {"core.article": "/{slug}"}}` (admins). Each non-hierarchical content type with a public route can take a pattern of `{yyyy}`, `{mm}`, `{dd}`, `{slug}` (required) and lowercase literal segments; presets: Month and name (the default), Day and name, Year and name, Post name. `null` goes back to the schema's pattern. Pages keep `/{path}`. Saving re-routes every item of the type in one transaction ([`crates/cms-core/src/objects/permalinks.rs`](../crates/cms-core/src/objects/permalinks.rs)): public items' old paths become 301s, drafts just move; if two items would share a path, or a path belongs to something else (a page at `/about`), nothing changes and the save fails with 409. The setting (`permalinks`) is laid over the live types by `AppState::types()`, so every write and the sitemap use it; `cms serve` loads it at startup. [I] Re-routing runs in the request (fine for thousands of items; a job would be needed for very large sites), and another `cms` process sees a change only after it restarts. Tests: `crates/cms-core/tests/settings.rs`.

## SEO output (E04-11)

- Fields: `seo_title`, `seo_description`, `noindex`, `og_image` (falls back to the featured image). The default layout emits `og:type`, `og:url`, `og:description`, `og:image`, the robots `noindex` tag, and RSS/Atom alternate links.
- `/sitemap.xml`: a sitemaps.org 0.9 index of `/sitemaps/site.xml` (the home page) and `/sitemaps/<type>-<n>.xml` (10,000 URLs each) for editorial types with a public route. Items with `noindex` are left out.
- `/feed` (RSS 2.0 with `content:encoded`) and `/feed/atom` (Atom 1.0): the latest 20 posts, with absolute links. These paths, `/sitemap.xml` and `/sitemaps/…` take precedence over content routes.
- Tests check well-formedness and the required elements (`crates/cms-core/tests/content.rs`, `e2e/tests/content-m1.spec.ts`). Every sitemap document is also validated against the sitemaps.org XSDs (`fixtures/xsd/`) with `xmllint`, which CI requires (`CMS_REQUIRE_XMLLINT=1`); there's no offline W3C feed validator in CI yet.

## Forms (E16c-06)

A form (`/api/v1/forms`, **Forms** in the admin) is a list of fields, the
mails a submission sends and two messages. A page shows it with the theme's
**Form** section (setting: the form's slug), which posts to
`POST /forms/{slug}`.

- **Fields:** text, email, url, tel, number, range, date, textarea, select,
  checkbox, radio, consent and file. Names are lowercase (`your_email`).
- **Spam:** a honeypot field and a signed render time (a submission sooner
  than 3 s after the form rendered is a bot's). Both refuse silently: the
  sender sees the success answer. Each address may send 10 a minute
  (`CMS_FORM_RATE`; off when `CMS_LOGIN_IP_LIMIT=0`, behind a proxy that
  hides addresses), and each form stores 60 a minute from everyone
  (`CMS_FORM_SITE_RATE`), which caps the mail a form can send even behind
  such a proxy. Only submissions that pass the traps and validation count
  toward it, so junk can't use up real visitors' share; while a form is at
  its cap every request gets 429, trapped or not, so the answer doesn't
  tell a bot it got past the traps. Where addresses are hidden (the
  per-address limit off), a form also takes at most 20 requests a minute
  per submission it may store, counted before parsing. That cap is
  address-blind, so a flood can hold such a form for a minute; let the
  proxy pass client addresses to avoid it. Multipart bodies are taken only
  by forms with a file field, and at most their file fields' sizes. The render time has no maximum age [I]: a page can stay in
  the page cache for long, and an expired time would drop real messages
  without a word.
- **Mail:** each mail's `to`, `subject` and `body` are minijinja templates
  over `fields`, `site`, `form`, `submitted_at` and `meta`, rendered with a
  fuel limit; values are escaped into HTML mail. `to` is up to 5
  comma-separated parts, each rendered on its own to at most one address,
  so a visitor's value can name one recipient (a confirmation to the
  sender), never a list. Mail goes out through the `core.form-mail` email template, which a
  theme can override.
- **Files** (at most 10 MB, of the field's types, or pdf, jpg, jpeg, png,
  gif, webp and txt) are kept as sent in `uploads/forms/<submission>/`, not
  in the media library, and go with the submission. Editors download them
  as attachments; they're in backups with the other uploads.
- **Submissions** are personal data: editors and admins see them, can delete
  one, and each form deletes them after its `retention_days` (default 365;
  0 keeps them). Deleting a form keeps its submissions, unfiled.
- Without JavaScript the visitor returns to the page at
  `#form-<slug>-sent` or `#form-<slug>-invalid`; with `Accept:
  application/json` the answer is `{ok, message, errors}`.

## Tests

- Rust: `crates/cms-core/tests/content.rs` (scheduling with a controllable clock and a job retry, revisions, preview links, purge, sticky, terms, menus, redirects, sitemap and feeds); `crates/cms-theme/tests/render.rs` (menu in the header, share tags, sticky, child-term archives, previews).
- Rust (2026-10-16): `crates/cms-theme/tests/page_sections.rs` (three sections in place of the body, rich-text and child pages, template switch, checks on save, the editor's section list, stale page and per-page fragments with the caches on, a section the theme lacks); `cms-core` unit tests for the shape check; `cms-richtext`'s `editor_parity`.
- Admin: `admin/tests/content.test.ts` (views and axe); `admin/tests/sections.test.ts` (the section-list editor: add, reorder, remove, focus, generated forms, axe); `admin/tests/editor.test.ts` and `admin/tests/richtext-parity.test.ts`.
- e2e: `e2e/tests/content-m1.spec.ts` (`content/schedule`, `seo/sitemap-feeds`, `content/menus`); `e2e/tests/content/page.spec.ts` (`content/page`, DoD 1.3); `e2e/tests/content/taxonomy.spec.ts` (`content/taxonomy`, E04-08); `e2e/tests/admin/richtext.spec.ts` (`admin/richtext`); run with `scripts/e2e.sh`.
