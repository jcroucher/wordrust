# WordPress site migration

Expands [PLAN §12.1](../PLAN.md). Milestone **M5** (basic) and later stages through M9 ([roadmap](../roadmap.md)). Epic **E14** ([backlog](../backlog/README.md)).

Related: [themes.md](themes.md) · [plugins.md](plugins.md) · [commerce.md](commerce.md) · [UX: migration wizard](../ux/migration-wizard.md) · [research/wordpress-audit.md](../research/wordpress-audit.md) · [ADR-006 no production PHP](../adr/0006-no-production-php.md) · [ADR-005 composition model](../adr/0005-one-composition-model.md)

Tags: **[V]** verified in source or registry · **[S]** secondary · **[I]** inference or detail added in this doc, to be confirmed by a spike or fixture.

---

## 1. Pipeline

```
Source (WXR | REST+app password | DB dump+uploads | live install w/ permission)
 → Inventory → Mapping plan (CPT→type, meta→field, plugin data→T0 importer; UI-editable)
 → Dry run into staging DB → transforms (blocks→sections/AST; unknown→legacy-html; shortcodes→mappers or flagged;
   wpautop; URL rewrite via lol_html; ID remap) → media fetch/dedupe/variants
 → Parity tests (old vs new: status, title, canonical, meta desc, h1, links, images, redirects, forms, axe diff, Lighthouse delta, optional visual diff)
 → Report (per URL) → Cutover (delta import, DNS switch, legacy.<domain> kept; strangler for unmigrated paths; cut-back = DNS revert)
```

Principles:

- **No PHP in production** (ADR-006). PHP runs only as an oracle in the `sandbox` (Playground CLI or the `wordpress` Docker image), on fixture or staging data, with no egress.
- **Deterministic first.** Everything in this doc is native Rust in `cms-migrate`. The AI is used only for mapping *suggestions* and for theme/plugin conversion ([themes.md](themes.md), [plugins.md](plugins.md)).
- **Every run is a dry run until cutover.** Runs go into a staging DB, are journalled in `migration_runs`, and are idempotent and resumable [I].
- **Honest output.** Anything not mapped is listed in the report. Nothing is silently dropped.
- Imported source content is **untrusted** input (prompt injection, XSS, PHP object payloads). It is sanitised before it is rendered, and it reaches a model only through the quarantined reader (PLAN §10.6).

---

## 2. Supported inputs

| Input | What it carries | Missing / caveats | Stage |
|---|---|---|---|
| **WXR 1.2** export (`export.php`) [V] | authors, categories, tags, terms + termmeta, nav menus, posts + raw serialized postmeta, `wp:attachment_url`, `is_sticky`, comments [V] | no options, password hashes, plugin tables, media binaries, theme settings or widgets [M per audit]. `_edit_lock` skipped [V] | M5 |
| **REST + application password** (`wp/v2`) | posts, pages, CPTs with `show_in_rest`, terms, users (no hashes), media URLs, menus, templates, global styles | meta only if registered with `show_in_rest`; no hashes; rate-limited by the host [I] | M5 [I] |
| **DB dump + uploads directory** (`mysqldump` SQL + `wp-content/uploads` archive) | everything, including options, hashes, plugin tables, HPOS tables | needs the table prefix; the dump is parsed, never executed against MySQL [I]; zip-slip and size limits (PLAN §11) | M5 |
| **Live install, with owner permission** | a DB dump and uploads pulled via WP-CLI (`wp db export`, archive of uploads) run by the owner, or a short-lived application password | we never ask for the admin password or SSH keys to be stored; credentials are secrets, deleted after the run [I] | post-M5 [I] |
| **Exporter plugin** (optional, GPL, outside core; idea from EmDash, [S0](../research/spikes/s0-emdash.md)) | custom meta, ACF, Yoast/Rank Math, comments, menus, settings through an application-password-authorised endpoint on the source site | must be installed on the source; it's a separate GPL tool in its own repo (ADR-007) | post-M5 [I] |
| **CSV of users** | `user_login`, `user_email`, `user_pass` hash, role | for WXR-only sources that still want password continuity | M5 |

Input guards (all inputs): max archive size and file count, path normalisation (zip-slip), MIME sniffing, XML parsed with `quick-xml` with entity expansion disabled [I], SQL dumps parsed as data only.

Multisite: one site of a network can be imported (PLAN §3 capability map). Tables are resolved by `wp_N_` prefix; global users are filtered to those with a `wp_N_capabilities` key [I].

---

## 3. Inventory report

Produced by a read-only scan of the input. Stored as `inventory.json` attached to the `migration_runs` row, and shown in the wizard's Inventory step. Fields:

| Group | Fields |
|---|---|
| **Source** | input kind; `site_url`, `home_url`; WP version, `db_version`; table prefix; multisite yes/no (+ blog id); DB charset/collation per table (utf8 vs utf8mb4); locale (`WPLANG`); timezone (`timezone_string` / `gmt_offset`); `permalink_structure`, `category_base`, `tag_base` |
| **Content** | per post type: count by status (`publish`, `future`, `draft`, `pending`, `private`, `trash`, `auto-draft`, `inherit`); revision count; hierarchical yes/no; registered-by guess (core / plugin slug / unknown — unknown means the registering plugin is inactive, so rows are orphaned [V audit §3]) |
| **Taxonomies** | per taxonomy: term count, hierarchical, object types, term meta keys; shared-term anomalies (pre-4.2), `term_group` use |
| **Fields** | per post type: meta key → row count, distinct-value count, inferred type (int/float/bool/date/datetime/url/email/id-ref/serialized-array/json/html/text), serialized yes/no, multi-row-per-key yes/no, owner guess (ACF `_key` pointer, Yoast `_yoast_wpseo_*`, …), sample (masked if PII) |
| **Users** | count by role; custom roles from `{prefix}user_roles`; **hash format histogram** (`$wp$2y$`, `$P$`, `$2y$`, other/MD5, none); duplicate emails; application-password users |
| **Media** | attachment count and total size; files present / missing / `-scaled` with `original_image`; sub-size files missing; **offload detected** (attachment URLs on a host other than `upload_url_path`/uploads base) |
| **Blocks** | histogram of block names across all `post_content`, `wp_template`, `wp_template_part`, `wp_block`; blocks whose namespace has no active plugin; dynamic blocks with empty saved HTML; freeform (classic) post count |
| **Shortcodes** | histogram by tag, with owner plugin guess and whether a mapper exists |
| **Page builders** | Elementor (`_elementor_data`), Divi / WPBakery (shortcode families) — flagged T3 |
| **Plugins** | active and inactive plugins with version, licence header, and tier classification (T0 importer available, T1/T2 candidate, T3 native, unsupported) — see [plugins.md](plugins.md) |
| **Theme** | active theme + parent; block or classic; `theme.json` version; user customisations present (`wp_global_styles`, `wp_template` posts) — see [themes.md](themes.md) |
| **Site features** | menus (`nav_menu` + `wp_navigation`); widgets present (not migrated); `sticky_posts`; comments count by status; redirects sources (Redirection, Yoast Premium, RankMath); WooCommerce storage mode (HPOS / legacy / compatibility) |
| **Data quality** | mojibake candidates (double-encoded UTF-8); `post_date_gmt = 0000-00-00` rows; serialized strings with wrong `s:N:` lengths; orphaned meta; auto-draft and revision bloat |
| **Estimates** | expected import time and storage [I]; items that will appear in the report as unsupported |

---

**As built (E14-04).** `cms_wp::inventory` covers the WXR-derived groups above. Source, content, taxonomies, fields, blocks, shortcodes, plugins referenced, menus and other site features, comments, media counts and the data-quality checks are all there. Facts only a DB dump or uploads copy carries (hash histogram, roles, charsets, missing files, offload by `upload_url_path`) come with E14-09/10. The inventory is stored as JSON on the `migrations` row, not in a separate `inventory.json` file.

## 4. Mapping plan (UI model)

The mapping plan is a document generated from the inventory, then edited in the wizard's Mapping step. It is the only thing the importer reads to decide what goes where.

```toml
# data/site/migration/<run-id>/plan.toml   [I: location]
source = { run = "mr_01J…", site_url = "https://example.com" }

[[types]]
from = "post_type:post"        ; to = "core.article"   ; action = "import"
[[types]]
from = "post_type:event"       ; to = "events.event"   ; action = "create-type"   # proposes a TOML schema
origin = "cptui"               ; confidence = 1.0
[[types]]
from = "post_type:oembed_cache"; action = "skip"       ; reason = "derived cache"

[[fields]]
type = "events.event" ; from = "meta:event_start" ; to = "starts_at" ; as = "datetime" ; parse = "Ymd His" ; origin = "acf"
[[fields]]
type = "events.event" ; from = "meta:_legacy_counter" ; action = "skip"
[[fields]]
type = "events.event" ; from = "meta:extra_*" ; to = "ext" ; as = "json"     # jsonb tail (PLAN §6.2)

[[taxonomies]]
from = "category" ; to = "core.category" ; [[taxonomies]] from = "post_tag" ; to = "core.tag"

[importers]                      # T0 importers (plugins.md §6)
acf = true ; yoast = true ; redirection = true ; cf7 = true

[users]
import = true ; roles = { administrator = "admin", editor = "editor", shop_manager = "?" }
reset_email = false              # opt-in (PLAN §12.1)

[urls]
old_bases = ["http://example.com", "https://example.com", "https://www.example.com"]
permalinks = "preserve"          # or "native" + 301 map
```

Each mapping row carries: `from`, `to`, `action` (`import` · `create-type` · `map-to` · `merge` · `skip`), `as` (target field type), parser options, `origin` (`default-rule` · `t0:<importer>` · `ai-suggested` · `user`), `confidence` (0–1), `reason`, and `affected` (row count from the inventory) [I].

UI rules:

- Rows are grouped by Types → Fields → Taxonomies → Users → Plugin data → URLs. Unresolved rows (no target, low confidence, conflicting types) are pinned at the top and block "Dry run" until resolved or set to `skip` [I].
- AI suggestions come from a quarantined, tool-less call that sees meta key names, inferred types and masked samples only, never PII-flagged values (PLAN §10.6, §11) [I].
- `create-type` rows generate **schema TOML** proposals. These follow normal schema evolution (PLAN §6.3): additive, committed, and **approved by a human** before the real import (PLAN §10.7, "any migration needs approval"). The dry run uses them unapproved in staging only [I].
- The plan file is versioned in the site repo, so a re-run (e.g. the cutover delta) is reproducible [I].

**As built (E14-04).**
- The plan is JSON on the `migrations` row, with the same row shape (`from`, `to`, `action`, `origin`, `reason`, `affected`, plus `needs_review`).
- Field actions are `field` (a declared field), `ext` (the jsonb tail), `skip`, and `importer` (keys the importer maps itself, fixed for now).
- Types and taxonomies are `import`/`skip`.
- `create-type`, `merge`, `confidence`, AI suggestions, T0 importers, users/URLs sections and the TOML file in the site repo are not built yet.
- Unresolved rows are flagged (`needs_review`), not blocking. The dry run falls back to skip and reports them, as the UX doc's "Mapping incomplete" state describes.

---

## 5. Transforms

Order per object: decode → unserialize meta (§8) → ID allocation (§5.5) → content transforms (§5.1–5.3) → URL rewrite (§5.4) → validate against schema → write to staging.

### 5.1 Blocks → sections / Tiptap AST

Composition model (ADR-005): a page is an ordered **section list** `sections: [{type, settings, blocks}]`; rich text is a **Tiptap AST** inside section/block settings or `richtext` fields. Block markup is parsed with a clean-room tokenizer for `<!-- wp:ns/name {json} -->…<!-- /wp:ns/name -->` and self-closing `/-->`; content outside any block becomes a freeform block [V audit §6]. We do not port `class-wp-block-parser.php` (GPL); the grammar is an interoperability format [V licensing].

Rules:

1. **Runs of flow blocks** (paragraph, heading, list, quote, code, …) at the top level are merged into one `rich-text` section whose `body` is a Tiptap document [I: section name].
2. **Layout blocks** (group, columns, cover, media-text, …) become their own sections; their inner flow blocks become Tiptap AST in the section's settings or child blocks.
3. **Static blocks:** attributes come from the delimiter JSON; when an attribute is sourced from saved HTML (e.g. image `alt`, `href`), it is read from the inner HTML with html5ever [I].
4. **Dynamic blocks** (empty or stale saved HTML) map to sections with **declared queries** (ADR-005), never to frozen HTML.
5. **Unknown or missing-plugin blocks** → `legacy-html` block containing the saved inner HTML, sanitised with ammonia, and flagged in the report. If the saved HTML is empty (dynamic block from a missing plugin), the block is a visible placeholder in preview and an error-level report item [I].

Core-block mapping (targets marked [I] are names to be fixed in E06/E14):

| WordPress block | Target | Notes |
|---|---|---|
| `core/paragraph` | Tiptap `paragraph` | inline marks: bold, italic, link, code, strike, sub/sup, `mark`; `dropCap` → node attr [I] |
| `core/heading` | Tiptap `heading{level}` | `anchor` → `id` attr |
| `core/list`, `core/list-item` | `bulletList` / `orderedList` / `listItem` | `start`, `reversed` preserved |
| `core/quote` | `blockquote` | citation → `cite` child [I] |
| `core/pullquote` | `pullquote` custom node [I] | |
| `core/code` | `codeBlock` | language from class if present |
| `core/preformatted` | `codeBlock{plain}` [I] | |
| `core/verse` | `paragraph` with `hardBreak`s, `verse` style [I] | |
| `core/separator` | `horizontalRule` | style variation → attr |
| `core/spacer` | section spacing setting, or `spacer` block [I] | height → nearest spacing token |
| `core/table` | Tiptap `table` / `tableRow` / `tableCell` / `tableHeader` | caption → `figcaption` [I] |
| `core/image` | `image{media_id}` | `id` remapped (§5.5); `sizeSlug` dropped, variants regenerated (§6); `href`, `alt`, caption kept |
| `core/gallery` | `gallery` block (media refs) | nested `core/image` or legacy `ids` attr |
| `core/audio`, `core/video`, `core/file` | `audio` / `video` / `file` blocks (media refs) | |
| `core/embed` (all variations) | `embed{url, provider}` block | resolved through oEmbed at render with an egress allow-list; `oembed_cache` posts are not imported [I] |
| `core/buttons`, `core/button` | `buttons` block with `button` items | colours → nearest token or scoped override |
| `core/columns`, `core/column` | `columns` section with `column` blocks | widths kept as fractions; `isStackedOnMobile` → breakpoint setting |
| `core/group` (incl. Row / Stack / Grid variations) | `group` section (layout: flow/row/stack/grid) | nested groups flattened to depth 2, deeper → child blocks [I] |
| `core/cover` | `cover` section | background media ref, overlay, min-height, focal point |
| `core/media-text` | `media-text` section | |
| `core/details` | `details` block | |
| `core/footnotes` | `footnotes` node | data from the `footnotes` post meta [I] |
| `core/more`, `core/nextpage` | excerpt marker / page-break node | |
| `core/html` | `legacy-html` (sanitised) | always reported (info) |
| `core/shortcode` | shortcode mapper (§5.2) | |
| `core/freeform` (classic content) | `wpautop` (§5.3) → HTML → Tiptap AST | |
| `core/block` (synced pattern ref) | shared-section reference | `ref` remapped from `wp_block` ID (§5.5) |
| `core/navigation`, `core/navigation-link` | menu reference | `ref` remapped from `wp_navigation`; classic `nav_menu` imported as menus |
| `core/latest-posts`, `core/archives`, `core/categories`, `core/tag-cloud`, `core/calendar`, `core/rss`, `core/search` | dynamic sections with declared queries | `core/rss` needs an egress allow-list entry (approval) |
| `core/query`, `core/post-template`, `core/query-pagination`, `core/post-title`, `core/post-content`, `core/post-date`, `core/post-excerpt`, `core/post-featured-image`, `core/post-terms` | template-level sections bound to the page context / declared queries | normally in templates, see [themes.md](themes.md) |
| `core/site-title`, `core/site-logo`, `core/site-tagline`, `core/template-part` | theme snippets / layout parts | see [themes.md](themes.md) |
| `core/social-links`, `core/social-link` | `social-links` block | |
| `core/missing`, any unknown `ns/name` | `legacy-html` + report | |

**As built (E14-06).** The mapping `cms-wp` does today, with one golden per block type (`crates/cms-wp/tests/goldens/blocks.json`). `block_support()` reports it to the inventory.

| WordPress block | Built as | Differs from the table above |
|---|---|---|
| paragraph, heading, list, list-item, quote, pullquote, verse, code, preformatted, separator, image, button | Tiptap nodes from the saved HTML | `pullquote`/`verse` are plain `blockquote`/`paragraph` |
| group, columns, column, buttons, row, stack, media-text, cover, details | their inner blocks, flattened into the body | no layout sections yet |
| gallery, embed (and `core-embed/*`), shortcode, freeform | `gallery`, `embed`, shortcode mappers, `wpautop` | |
| `core/file` | a paragraph linking the file by its name | no `file` block |
| `core/block` | the synced pattern's content, inlined (cycle-safe) | no shared-section reference |
| `core/latest-posts` | `latest-posts` section (live `content.latest@1`; `postsToShow`, `displayPostDate`) | |
| `core/categories`, `core/tag-cloud` | `term-list` section (live `taxonomy.terms@1`; list or cloud; counts) | |
| `core/html` | sanitised `legacy-html`, not reported | |
| `core/spacer` | dropped | |
| `core/more`, `core/nextpage`, `core/archives`, `core/calendar`, `core/latest-comments` | dropped and reported | no excerpt marker or page break; no date archive, calendar or comments yet |
| `core/rss` and everything else | `legacy-html` and reported (an error-level note when the saved HTML is empty) | `rss` needs egress approval, so it isn't fetched |

The dynamic blocks become **sections** because rich text is cached per item version, and a live list inside it would go stale.
- **Splitting.** When the target type has a `sections` field (`core.page`, and `core.article` from v3) and the active theme offers the section, the importer splits the content into ordered `text` sections around one live section per block. The `body` keeps the text for search, feeds and excerpts.
- **Fallback.** Otherwise each block is a reported placeholder.

Block-level `className`, `style` and `layout` attributes map to tokens when the value matches a theme preset (`var:preset|color|…`), and to a scoped override (`overrides.json`, keyed by `data-cms-id`, PLAN §9) otherwise [I].

### 5.2 Shortcodes

- Parsed with a clean-room parser for `[tag attr="v" attr2=v2 positional]…[/tag]`, self-closing `[tag /]`, and `[[escaped]]` [I]. Nesting is depth-limited.
- **Mappers** are a registry `tag → fn(attrs, inner) → node | section | unmapped` in `cms-migrate`:
  - core: `caption`, `gallery`, `audio`, `video`, `playlist`, `embed` → native blocks.
  - T0-importer-provided: `contact-form-7` → forms block; page-builder families are reported as T3 ([plugins.md](plugins.md)).
  - plugin conversions (T1/T2) can register additional mappers through the converted module [I].
- **Unmapped** shortcodes are **flagged**: the original shortcode text is preserved verbatim in a `legacy-html` block (escaped, so it renders as text rather than executing anything), listed in the report by tag and URL, and highlighted in preview [I].
- Shortcodes inside attributes or HTML attributes are reported, not expanded [I].

### 5.3 `wpautop` normaliser

Classic content has no `<p>` tags; WordPress adds them at render time [V audit (d)]. We implement an equivalent normaliser in Rust, specified from **observed behaviour**, not translated from `formatting.php` (GPL, licensing §10) [I]:

- double newline → paragraph; single newline → `<br>` except inside block-level elements and `<pre>`, `<script>`, `<style>`, `<textarea>`;
- block-level tags are not wrapped; shortcodes on their own line are not wrapped;
- **oEmbed:** a bare URL on its own line becomes an `embed` block [V audit (d)].

Verification: a golden corpus of classic posts rendered through `the_content` in the Playground oracle; our output is compared after HTML normalisation (same comparator as [plugins.md §3.4](plugins.md#34-normalisation-and-comparison)). Target: 100% on the corpus before M5 is done [I].

Applied only to freeform/classic content and to fields an importer marks as `wpautop` (e.g. ACF WYSIWYG).

### 5.4 URL rewriting

- **Old bases:** every variant of `siteurl`/`home` — `http`/`https`, `www`/bare, protocol-relative `//`, trailing slash, JSON-escaped `https:\/\/`, URL-encoded — plus the uploads base and any offload host [V audit (d)].
- **Where:** HTML in content and richtext (streamed with **lol_html** on `href`, `src`, `srcset`, `poster`, `data-*` URL attributes, inline `style` `url()`), block attribute JSON, meta values and allow-listed options **after** unserializing (so `s:N:` length prefixes are never broken, the classic search-replace bug [V audit (d)]).
- **What to:**
  - internal permalinks → stable internal references (`cms://object/<type>/<id>` [I]) resolved at render, so later slug changes don't break links;
  - upload URLs (including sub-size URLs `-300x200.jpg` and `-scaled`) → the media object, rendered with our variants;
  - unknown internal URLs → left as-is and listed as possible broken links.
- **Never rewritten:** `guid`. It is stored read-only as `wp_guid` for provenance and feed continuity [V audit (d)] [I: field name].

### 5.5 ID remap

- Two passes. **Pass 1** allocates a UUIDv7 for every importable source row; **pass 2** transforms content using the map. This handles forward references (menus, patterns, parents).
- Map table: `migration_id_map(run_id, source_kind, source_id, target_type, target_id)` [I], kept after cutover for audits and for the delta import.
- `source_kind` covers: `post` (by post type), `term` (both `term_id` and `term_taxonomy_id`), `user`, `comment`, `nav_menu_item`, `attachment`, ACF field key.
- References remapped: `post_parent`; `_thumbnail_id`; `menu_order`; nav item `_menu_item_object_id` / `_menu_item_menu_item_parent`; `core/block.ref`; `core/navigation.ref`; `core/image.id`; `core/gallery.ids`; `[gallery ids=…]`; ACF relationship / post_object / image / gallery values; Yoast primary term; WooCommerce product/variation/order references ([commerce.md](commerce.md)); `sticky_posts` option.
- Dangling references → report (warning) and the field is left null [I].
- `menu_order` and `sticky_posts` are preserved (sticky → `sticky` flag) [V audit (d)].

### 5.6 Other content rules

- **Dates:** `post_date_gmt` is authoritative; when it is `0000-00-00 00:00:00`, it is derived from `post_date` plus the site timezone [V audit (d)].
- **Encoding:** detect double-encoded UTF-8 (mojibake) per column using the inventory's charset data and repair only with a reversible check; otherwise report [I].
- **Statuses:** `publish`→published, `future`→scheduled, `draft`/`pending`→draft (pending → `review` flag [I]), `private`→published with restricted read [I], `trash`→trash. `auto-draft` and `inherit` are not imported, except revisions (optional, last N, default 0 [I]).
- **Trash meta** (`_wp_trash_meta_*`) restores the pre-trash status [V audit §3].
- **Comments:** imported into storage only if the comments module exists; comments/moderation is an M10 item in PLAN, so in M5 they are counted and reported [I].

---

## 6. Media

| Step | Rule |
|---|---|
| Source | DB-dump runs read files from the uploads archive; WXR/REST runs fetch `attachment_url` through the **egress proxy** with the source host allow-listed for the run only [I] |
| Original | if `_wp_attachment_metadata.original_image` exists, import the **original**, not the `-scaled` copy [V audit §7]; otherwise the attached file |
| Sub-sizes | **not imported**; variants are regenerated on demand (PLAN §3: on-demand variants). Missing sub-size files therefore don't matter [V audit (d)] |
| Dedupe | content-addressed originals (`data/uploads/originals/`, sha256) — identical files across attachments become one blob with several media rows [I] |
| Processing | re-encode strips EXIF; SVGs sanitised; MIME sniffed (E5) |
| Metadata | alt (`_wp_attachment_image_alt`), title, caption (`post_excerpt`), description (`post_content`), parent post, upload date |
| Offloaded media | URLs on an offload host (S3/CDN plugins) are fetched from that host if reachable and allow-listed; otherwise reported as missing originals [I] |
| Writes | atomic: `.incoming` → fsync → rename → DB row (PLAN §14) |
| Missing files | report item per attachment; content keeps a placeholder and the alt text |

URL rewriting of media references follows §5.4.

---

## 7. Users and passwords

- WXR has no password hashes [M per audit §9]. Hashes come from a **DB dump** (`users.user_pass`) or a **CSV**.
- Roles: the five default roles map to our default permission sets; custom roles from `{prefix}user_roles` are listed in the mapping plan for the user to map. Capabilities are read from `{prefix}capabilities` with the safe unserializer [V audit §4]. `user_level` is ignored (deferred) [V PLAN §3].
- **Not migrated:** sessions (`session_tokens`), application passwords (users re-create tokens), `user_activation_key` reset keys [I].
- Imported hashes are stored in a `legacy_hash` column with its format, never logged, and **deleted after the first successful login rehash** [I].

### 7.1 Verification algorithms

All comparisons are constant-time. Inputs over 4096 bytes are rejected (WordPress returns `'*'` for these when hashing [I: verify in fixtures]). Each verifier is ~60 lines of our own Rust (PLAN §4) and is tested against **real hashes generated in the oracle** (E2).

**A. `$wp$2y$…` — WordPress 6.8+** [V audit §5, `pluggable.php:2764–2827`]

```
stored = "$wp" + bcrypt_hash( base64( HMAC-SHA384(key = "wp-sha384", msg = password) ) )

verify(password, stored):
  assert stored.starts_with("$wp")
  inner   = stored[3..]                               # "$2y$10$…"
  mac     = HMAC_SHA384(key = b"wp-sha384", msg = password_bytes)   # 48 raw bytes
  prehash = base64_standard_with_padding(mac)         # 64 ASCII chars (< bcrypt's 72-byte limit)
  return bcrypt_verify(prehash, inner)                # rust `bcrypt` 0.19 accepts $2y$
```

- `password_bytes` are the exact bytes submitted. Whether core trims the password before hashing is checked against fixture hashes; if it does, the verifier tries the trimmed form too [I].
- If a site changed the algorithm via `wp_hash_password_algorithm` (e.g. Argon2), the stored value is a plain `password_hash` string with no `$wp` prefix [V audit §5]; `$argon2id$`/`$argon2i$` are verified with the `argon2` crate [I].

**B. `$P$…` — phpass portable (pre-6.8)** [V audit §5: `PasswordHash(8, true)`]

```
itoa64 = "./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"

verify(password, stored):                      # stored is 34 chars
  assert stored[0..3] == "$P$"
  count_log2 = itoa64.index_of(stored[3])      # must be 7..=30, else fail
  count      = 1 << count_log2
  salt       = stored[4..12]                   # 8 chars
  h = md5(salt + password)                     # raw 16 bytes
  repeat count times: h = md5(h + password)
  return stored[0..12] + encode64(h, 16) == stored      (constant-time)

encode64(input, n):                            # phpass little-endian 6-bit packing
  out = ""; i = 0
  loop:
    v = input[i]; i += 1
    out += itoa64[v & 0x3f]
    if i < n: v |= input[i] << 8
    out += itoa64[(v >> 6) & 0x3f]
    if i >= n: break;  i += 1
    if i < n: v |= input[i] << 16
    out += itoa64[(v >> 12) & 0x3f]
    if i >= n: break;  i += 1
    out += itoa64[(v >> 18) & 0x3f]
    if i >= n: break
  return out                                   # 22 chars for n = 16
```

(The `$H$` prefix used by phpBB-style phpass is the same algorithm; accept it only if it appears in the inventory [I].)

**C. `$2y$…` (and `$2a$`/`$2b$`) — plain bcrypt** [V audit §5]

```
verify(password, stored) = bcrypt_verify(password_bytes, stored)    # note: bcrypt uses only the first 72 bytes
```

**After a successful verification:** rehash with **argon2id** (our parameters, PLAN §4), clear `legacy_hash`, write an audit event `auth.legacy_hash_upgraded` with the format only [I]. Mirrors `wp_password_needs_rehash()` [V].

### 7.2 Reset fallback

Used when there is no hash (WXR/REST imports), the format is unrecognised (e.g. unsalted 32-char MD5 from very old installs [I]), or the admin chooses it.

- Account is created with `password_state = reset_required` [I]; login shows "set a new password" and sends a reset link on request.
- **Bulk reset email is opt-in** (PLAN §12.1) and, because it sends to real recipients, requires approval (PLAN §10.7). It is sent at cutover, not during dry runs, through the email queue with rate limits [I].
- Reset tokens are single-use, hashed at rest, and expire (default 24 h [I]).
- Username or email collisions (multisite networks, duplicates) are resolved in the mapping plan before import; the report lists each one [V audit (d)].

---

## 8. Safe PHP unserializer

Vendored fork of `php_serde` in `cms-migrate` (PLAN §12.1). PHP-serialized data appears in meta, options, `wp_user_roles`, `{prefix}capabilities`, `_wp_attachment_metadata`, `_application_passwords`, `session_tokens`, `cron`, widgets [V audit (d)].

Rules:

| Rule | Behaviour |
|---|---|
| **Allowed** | `N;` null, `b:` bool, `i:` int (i64; overflow → error), `d:` float (incl. `INF`, `-INF`, `NAN` → tagged values [I]), `s:N:"…";` byte string, `a:N:{…}` array (int and string keys, order preserved), `O:8:"stdClass":N:{…}` → map |
| **Never** | any other `O:` class, `C:` custom-serialized objects, `E:` enums — return `Unsupported{class}` and **never instantiate**. The value is kept as an opaque, non-renderable string and reported [I] |
| **References** | `r:` / `R:` → error (reported); not resolved [I] |
| **Lengths** | `s:N:` is a **byte** count and must match exactly. A mismatch (from naive search-replace) fails strict mode; an optional *repair* mode re-scans for the closing `";` and records the fix in the report [I] |
| **Limits** | max input 16 MB, max depth 64, max elements 1 M per value [I]; exceeding → error |
| **Strings** | output keeps bytes; UTF-8 validation happens later in the transform step, so mojibake repair is a separate, visible step |
| **Detection** | a value is treated as serialized only if it parses completely with no trailing bytes (mirrors `is_serialized` intent) [I] |
| **Output** | `serde_json::Value`-like tree, with a marker for byte strings that are not UTF-8 [I] |
| **Assurance** | cargo-fuzz target in CI; corpus seeded from real WordPress dumps and fixtures; no `unsafe`; never `eval` or call into PHP |

---

## 9. Parity test suite

Runs in the sandbox against the **old site** (live, or the oracle restored from the dump) and the **staging** new site. The URL set is the union of: the WordPress sitemap, every published object's permalink, term archives, author archives, date archives (if linked), feeds, attachment pages (if public), and known redirect sources [I].

| Check | Method | Pass condition [I unless from PLAN] |
|---|---|---|
| Status | HTTP GET both sides, no redirects followed | old 200 → new 200 or 301 to the mapped URL; old 301 → new 301 to the same target; old 404 stays 404 |
| Title | `<title>` text, whitespace-normalised | equal |
| Canonical | `link[rel=canonical]` resolved against the new base | equal after base mapping |
| Meta description | `meta[name=description]` | equal |
| H1 | text of all `h1` | equal set |
| Links | all internal `a[href]` | every target returns 200/301 on the new site (**0 broken internal links**, PLAN) |
| Images | all `img[src]`/`srcset` | every image resolves; alt text equal |
| Redirects | every imported redirect rule | source → expected target and status |
| Forms | every imported form | renders, submits in staging (email to a sink), validation messages present |
| Accessibility | axe-core on both sides | no *new* serious/critical violations on the new side ("axe diff") |
| Performance | Lighthouse on a sample (e.g. home + 1 per template) | delta reported; the new score is not lower than the old [I] |
| Visual (optional) | Playwright screenshots at 3 breakpoints, pixel diff | reported only, never a blocker (pixel-perfect classic conversion is a non-goal, PLAN §2) |
| Content | text extracted from main content, normalised | similarity ≥ 0.98 [I]; lower is flagged |

The crawler respects a concurrency limit against the live old site (default 2 req/s [I]) and identifies itself with a user agent.

---

## 10. Report format

Generated per run as `report.json` plus an HTML view in the wizard (and attached to the change request for schema/approval steps).

```jsonc
{
  "run": "mr_01J…", "kind": "dry-run|cutover-delta", "source": {"site_url": "…", "wp": "7.1.3"},
  "summary": {
    "objects": {"post": {"found": 812, "imported": 812, "skipped": 0, "errors": 0}, "…": {}},
    "urls": {"total": 1043, "ok_200": 990, "ok_301": 53, "fail": 0},
    "media": {"found": 2210, "imported": 2207, "missing": 3, "deduped": 41},
    "users": {"imported": 34, "hash": {"wp2y": 20, "phpass": 12, "bcrypt": 0, "none": 2}},
    "unsupported": {"blocks": {"acme/slider": 14}, "shortcodes": {"vc_row": 230}},
    "acceptance": {"stage": "basic-editorial", "passed": false, "failing": ["meta-desc mismatch: 2"]}
  },
  "urls": [
    {"old": "https://example.com/2024/05/hello/", "new": "/2024/05/hello/", "status": [200, 200],
     "checks": {"title": "pass", "canonical": "pass", "meta_desc": "fail", "h1": "pass",
                "links": {"broken": 0}, "images": {"missing": 0}, "axe": {"new_serious": 0},
                "lighthouse_delta": +6, "visual_diff": 0.04},
     "notes": [{"level": "warn", "code": "shortcode.unmapped", "detail": "[vc_row] ×3"}]}
  ],
  "items": [{"level": "error|warn|info", "code": "media.missing_original", "object": "attachment:551", "detail": "…"}]
}
```

[I: exact field names.] Levels: **error** blocks the acceptance criterion for its stage; **warn** needs acknowledgement before cutover; **info** is listed only. Every unsupported block and shortcode appears in `unsupported` (PLAN acceptance).

---

## 11. Cutover plan

1. **Final dry run** passes the stage acceptance criteria (§12). Warnings are acknowledged in the wizard.
2. **Approve** the import change request (schemas, permission-set mapping, redirect table). Step-up auth (PLAN §10.7).
3. **Content freeze** on the old site (recommended, optional) [I].
4. **Delta import:** re-run with the same plan, importing only objects with `post_modified_gmt` (or comment/user/order timestamps) newer than the last run, plus deletions detected by ID set difference [I]. The ID map makes it idempotent.
5. **Rename the old site to `legacy.<domain>`** (it stays running) and update its `siteurl`/`home` there if needed [I].
6. **Enable the strangler** for paths that are not migrated (forums, member areas, unconverted plugins) — they proxy to `legacy.<domain>`.
7. **DNS switch** (lower TTL to ≤ 300 s a day before [I]). Caddy issues the certificate.
8. **Post-cutover parity run** against production; send opt-in reset emails if chosen.
9. Keep `legacy.<domain>` until the strangler list is empty and a rollback period has passed (recommended ≥ 30 days [I]).

### 11.1 Strangler config

Unmigrated paths are recorded as routes of `kind = "legacy-proxy"` [I] and rendered into the Caddy `proxy` service (PLAN §14). Example output:

```caddyfile
example.com, www.example.com {
	# Unmigrated paths → legacy WordPress (generated from routes where kind = legacy-proxy)
	@legacy path /forums/* /members/* /wp-json/acme-booking/* /booking/*
	handle @legacy {
		reverse_proxy https://legacy.example.com {
			header_up Host legacy.example.com
			header_up X-Forwarded-Host {host}
		}
	}

	# Never proxy admin or login to legacy from the public domain
	@wpadmin path /wp-admin/* /wp-login.php
	redir @wpadmin https://legacy.example.com{uri} 302

	# Everything else → wordrust
	handle {
		reverse_proxy cms:8080
	}
}
```

- Proxied responses keep the legacy site's caching headers; our full-page cache does not store them [I].
- Each strangled path appears in the admin as "still on WordPress" with request counts, so the list can shrink over time [I].
- Without the `proxy` service, `cms` serves the same rules itself [I].

### 11.2 Cut-back

- **Cut-back = DNS revert** to the legacy host (PLAN). `legacy.<domain>` was never modified beyond its URL, so it is a working site.
- **Data written on the new site after cutover** (new posts, comments, orders, users) is **not** synced back automatically. The cut-back runbook exports it as WXR / CSV for manual re-entry, and the UI says so before cutover [I].
- Rollback inside wordrust (bad import) uses backups: a `pg_dump` is taken before the cutover import (PLAN §14 pre-flight) [I].

---

## 12. Acceptance criteria by stage

Staging follows the brief §12: basic editorial → block/theme → CPTs → representative plugins → e-commerce.

| Stage | Milestone | Criteria |
|---|---|---|
| **1. Basic editorial** | M5 | 100% of published posts, pages and attachments imported · 100% of URLs return 200 or 301 · titles and meta descriptions match · 0 broken internal links · every unsupported block or shortcode is listed in the report (PLAN §12.1) · a 50-page / 200-post WXR site imports with its media · the parity report is generated · users log in with their WordPress passwords (M5 DoD) |
| **2. Block / theme** | M7 | stage 1, plus: Twenty Twenty-Five converts with ≥ 90% of templates mapped · Twenty Twenty-One converts via render-capture with a gap report · design-from-URL output contains no remote assets or verbatim copy (M7 DoD) · ≥ 95% of core-block instances map to native nodes/sections rather than `legacy-html` on the fixture corpus [I] · axe diff shows no new serious issues |
| **3. Custom post types** | M5–M8 [I] | stage 1 for every CPT · 100% of CPT records imported with every meta key either mapped to a field or listed as skipped · taxonomy assignments and parent/child relations preserved · CPT archive and single URLs return 200/301 [I] |
| **4. Representative plugins** | M8 | T0 importers bring over 100% of fixture data · T1 conversions pass ≥ 95% of goldens · T2 conversions pass ≥ 80% · the licensing gate blocks proprietary plugins unless spec-only mode is chosen (M8 DoD) — see [plugins.md](plugins.md) |
| **5. E-commerce** | M9 | Woo import works from both HPOS and legacy storage · golden totals match on 50 carts · webhook replay is idempotent · checkout meets the dynamic-page perf target (M9 DoD) — see [commerce.md](commerce.md) |
| **Final demo** | after M9 | blog + CPT + ACF + Yoast + CF7 + small WooCommerce store: content and URLs 100%, T0 plugin data 100%, commerce data with matching totals, unsupported features listed, runs with the AI provider disconnected (PLAN §18) |

---

## 13. Unsupported (explicit)

| Case | What happens |
|---|---|
| Running WordPress plugins or themes unchanged | not supported (PLAN §2); convert ([plugins.md](plugins.md)) or strangle |
| Multisite network as a whole | import **one site** at a time; network admin, `sunrise.php` domain mapping and `ms-files` paths are reported [V audit (d)] |
| Classic PHP template hierarchy, pixel-perfect | render-capture produces an original theme, not a replica ([themes.md](themes.md)) |
| Widgets, Customizer settings | not migrated (deferred, PLAN §3); listed in the theme compatibility report |
| Links manager, trackbacks/pingbacks, XML-RPC, post formats | not migrated (deferred) |
| Page builders (Elementor, Divi, WPBakery) | T3: layout data is reported; content text is extracted where possible [I]; feature parity only through native modules |
| Multilingual (WPML/Polylang) | T3, M10 (multilingual) |
| Sessions, application passwords, reset keys, cron events | not migrated; plugin cron behaviour becomes jobs only through conversion |
| Comments | counted and reported in M5; import when comments/moderation lands (M10) [I] |
| Plugin custom tables without an importer | reported; T2 conversion can migrate them |
| Unrecognised password hashes | reset fallback (§7.2) |
| Serialized PHP objects other than `stdClass` | kept opaque and reported (§8) |
| Content behind authentication on a live source | only via DB dump or an owner-supplied application password |

---

## 14. Edge-case checklist

From [research/wordpress-audit.md (d)](../research/wordpress-audit.md#d-migration-edge-cases) and PLAN §3. Each item needs a fixture in the E14 test corpus.

**Data encoding**

- [ ] Serialized PHP in meta, options, `wp_user_roles`, `{prefix}capabilities`, `_wp_attachment_metadata`, `_application_passwords`, `session_tokens`, `cron`, widgets → §8
- [ ] Search-replace-broken `s:N:` lengths → §8 repair mode
- [ ] PHP object payloads (injection risk) → §8 "never"
- [ ] utf8 vs utf8mb4 tables, double-encoded mojibake → §5.6
- [ ] `post_date` in local time with `post_date_gmt = 0000-00-00` → §5.6
- [ ] Mixed autoload values (`on/off/auto/auto-on/auto-off/yes/no`) — irrelevant to us, but the options importer must not depend on them [I]

**URLs and IDs**

- [ ] Absolute URLs in content, block attributes, meta and options in http, https and www variants → §5.4
- [ ] `guid` kept immutable (attachment `guid` holds the file URL) → §5.4
- [ ] Synced pattern (`core/block`) and navigation (`wp_navigation`) ID references → §5.5
- [ ] `menu_order` and the `sticky_posts` option → §5.5

**Content markup**

- [ ] Shortcodes, including nested and escaped → §5.2
- [ ] oEmbed URLs on their own line → §5.3
- [ ] `wpautop` on classic content → §5.3
- [ ] Mixed freeform and block content in one post → §5.1
- [ ] Blocks from plugins that are no longer installed → `legacy-html` + report
- [ ] Dynamic blocks with empty saved HTML → declared queries / placeholder

**Plugin data**

- [ ] Elementor `_elementor_data` JSON; Divi and WPBakery shortcodes → T3 report
- [ ] ACF field-key pointer rows and serialized repeaters → [plugins.md §6.1](plugins.md#61-acf-advanced-custom-fields)
- [ ] Yoast and RankMath SEO meta → [plugins.md §6.3](plugins.md#63-yoast-seo-and-rank-math)
- [ ] WooCommerce HPOS vs postmeta orders → [commerce.md §6](commerce.md#6-woocommerce-importer)

**Media**

- [ ] `-scaled` originals with `original_image` → §6
- [ ] Missing sub-size files → §6 (regenerated)
- [ ] Media offloaded to S3/CDN → §6

**Site level**

- [ ] Multisite `wp_N_` prefixes; global users with per-site capability keys; username/email collisions → §2, §7.2
- [ ] `sunrise.php` domain mapping; legacy `ms-files` paths → report
- [ ] All three password hash formats (+ other algorithms) → §7.1

**Leftovers and legacy terms**

- [ ] Trash meta, revision and auto-draft bloat → §5.6
- [ ] `term_group` aliases; shared-term splitting in pre-4.2 data; `term_relationships` pointing at non-post objects → mapped where the target kind is imported, otherwise reported [I]
