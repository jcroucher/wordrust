# WordPress plugin conversion

Expands [PLAN §12.4](../PLAN.md) and brief §5. Milestone **M8** (T0 importers, Playground oracle harness, T1/T2 pipeline, licensing gate). See also [site.md](site.md), [commerce.md](commerce.md) (T3 WooCommerce), [extension-api.md](../extension-api.md) (WordPress hook map, PLAN §8.4), [ADR-006](../adr/0006-no-production-php.md), [ADR-007](../adr/0007-licence.md), [research/licensing.md](../research/licensing.md), [UX: plugin converter](../ux/plugin-converter.md).

Tags: **[V]** verified · **[S]** secondary · **[I]** inference or detail added here. Licensing content is **not legal advice** ([licensing.md](../research/licensing.md)).

Goal (brief §5): **AI-assisted reimplementation of the plugin's functionality**, not source or binary compatibility. No arbitrary-plugin promise: tiers and measurable goldens (§5).

---

## As built (M8, 2026-10-27)

- **T0 importers** (§6): `crates/cms-core/src/import/plugins/` read the site's SQL dump during an import or a migration; every item is mapped or reported. CPT UI types arrive through one change request (`POST /migrations/{id}/plugin-schemas`). Forms are a first-party feature (`crates/cms-core/src/forms.rs`); Contact Form 7 shortcodes become form sections.
- **Intake and the licensing gate** (§1 step 1, §4): `crates/cms-plugconv` (zip read in memory, licence evidence, static inventory with every hook mapped or a gap, tier); `/api/v1/plugin-conversions`, the admin's Plugins screen.
- **Oracle** (§3): Docker WordPress, not Playground (M8's decision); `tools/oracle` (recorder mu-plugin, runner, JSON scenarios, self-test), normalisers in `cms_plugconv::goldens`.
- **Goldens gate** (§3.4): `cms_plugconv::replay`, `test-host --goldens`, the `goldens` checks step.
- **Pipeline** (§1 steps 4–9): `POST /plugin-conversions/{id}/convert`; the agent reads the plugin with `plugin_source` (source-informed only); the builder writes the module's licence, origin, goldens and `CONVERSION.md` (§7); the `conversion` checks step.
- **Not yet:** the two-agent clean room of §4.1 (one agent works from the brief without the code), `cms plugins eval`, and the live runs DoD 8.2/8.3 need.

## 1. Workflow

Mapped to brief §5 steps 1–9. Every step runs in the `sandbox` or the builder; plugin PHP runs **only** inside the oracle, on fixture data, with no egress (PLAN §11).

| # | Brief step | What we do | Output |
|---|---|---|---|
| 0 | (intake) | upload zip / git URL / "an installed plugin" from a migration run. Zip-slip and size limits. **Licensing gate first** (§4) | gate decision |
| 1 | **Inspect** source, deps, DB usage, hooks, shortcodes, blocks, settings, admin screens, assets, APIs, licence | static scan (tree-sitter PHP [I]): plugin header (`Requires Plugins`, `Requires PHP` [V audit §8]); `add_action`/`add_filter` calls with hook names, priorities and dynamic names; `add_shortcode`; `register_block_type` + `block.json`; `register_post_type`/`register_taxonomy`/`register_meta`; `register_setting`/options names; `$wpdb` queries and `dbDelta` tables; `register_rest_route`; `wp_schedule_event`; `wp_mail`; `wp_remote_*` hosts; admin pages; enqueued assets; activation/uninstall hooks. Source is read by a **quarantined reader** (untrusted input, PLAN §10.6) | `inventory.json` |
| 2 | **Spec + plan** | functional spec (features, inputs, outputs, data, permissions) + migration plan; tier proposed | `spec.md`, `plan.json` |
| 3 | **Externals, licence checks, secrets, gaps** | list remote hosts, API keys/settings that are secrets, licence-key/update-server code (**never reimplemented**, §4), unmappable hooks (PLAN §8.4 "cannot be mapped faithfully") | gap list |
| 4 | **Map** data + integration points | CPTs/meta/custom tables → object types (TOML); options → typed module settings; hooks → events/interceptors/filters/commands/queries per the hook map; shortcodes → section/block or shortcode mapper; REST routes → commands/queries; cron → jobs | mapping table |
| 5 | **Generate** module code + tests in the sandbox | normal change-request implement loop (PLAN §10.1): schema-only where possible (C16), Rust → `wasm32-wasip2` for behaviour; tests include the oracle goldens | worktree `cr/<id>` |
| 6 | **Import** settings + data | T0 importer if one exists (§6); otherwise a generated data step in the module's migration (PLAN §6.3) | data step |
| 7 | **Compare** against reference WordPress | oracle harness (§3): goldens recorded from Playground, replayed against the test host | goldens report |
| 8 | **Review + approve** | change-request card: diff, capability diff, goldens score, licence of output, step-up approval (PLAN §10.7) | approval token |
| 9 | **Report** | conversion report (§7): complete / partial / unsupported / risks / manual steps | `conversion-report.md` |

---

## 2. Output module

```toml
# modules/toc-plus/module.toml   (example, T1)
id = "toc-plus"
version = "0.1.0"
contract = "cms@1"
license = "GPL-2.0-or-later"            # source-informed conversion of a GPL plugin (§4)
capabilities = ["objects:core.article:r", "settings"]
provides = { queries = ["toc-plus.outline@1"] }
subscribes = { filters = [{ name = "render.content.transform@1", after = ["core.richtext"] }] }
origin = { kind = "wp-conversion", source = "table-of-contents-plus@2408.1", mode = "source-informed",
           change_request = "cr_01J…", attribution = "Based on Table of Contents Plus by its authors (GPL-2.0-or-later)" }
```

- Converted modules live in the user's site repo and are **never bundled into core** (ADR-007).
- `origin.mode` is `source-informed` or `spec-only` [I: field].
- The plugin's name and trademarks are stripped from the module id, labels and UI (§4) — the example id above would be renamed if the name is a mark [I].

---

## 3. Oracle harness

PLAN §12.4: Playground CLI runs in the sandbox with a Blueprint fixture, records HTTP responses, DB diffs, emails and cron effects as goldens, and the generated module must pass the goldens. Playground / `@php-wasm/node` 3.1.58 [V], GPL-2.0-or-later, run as a separate tool and never linked [V licensing].

### 3.1 Blueprint fixture (example)

```json
{
  "$schema": "https://playground.wordpress.net/blueprint-schema.json",
  "preferredVersions": { "php": "8.3", "wp": "7.1.3" },
  "features": { "networking": false },
  "login": true,
  "steps": [
    { "step": "writeFile", "path": "/wordpress/wp-content/mu-plugins/oracle-recorder.php",
      "data": { "resource": "vfs", "path": "/fixtures/oracle-recorder.php" } },
    { "step": "installPlugin",
      "pluginData": { "resource": "vfs", "path": "/fixtures/plugin.zip" },
      "options": { "activate": true } },
    { "step": "setSiteOptions", "options": { "blogname": "Oracle", "permalink_structure": "/%postname%/", "timezone_string": "UTC" } },
    { "step": "importWxr", "file": { "resource": "vfs", "path": "/fixtures/content.xml" } },
    { "step": "wp-cli", "command": "wp option update toc_plus_options --format=json < /fixtures/settings.json" },
    { "step": "runPHP", "code": "<?php require '/wordpress/wp-load.php'; update_option('oracle_seed', 42);" }
  ]
}
```

Step names and fields follow the Blueprint schema of the pinned Playground version and are validated against its `$schema` in CI [I: exact fields to verify against 3.1.58]. The fixture set is `fixtures/<plugin>/{blueprint.json, plugin.zip, content.xml, settings.json, scenarios.yaml}` [I].

`oracle-recorder.php` is our own small mu-plugin, used only inside the oracle (GPL, part of sandbox tooling, never shipped in core or modules) [I]. It:

- captures `wp_mail` via the `pre_wp_mail` filter (short-circuits delivery);
- logs and blocks outgoing HTTP via `pre_http_request`;
- fixes time and randomness where possible (seeded `mt_srand`, a frozen clock option) [I];
- dumps cron state after each scenario.

### 3.2 Scenarios

```yaml
# scenarios.yaml  [I: format]
- id: toc-on-long-post
  as: anonymous
  request: { method: GET, path: /long-post/ }
  record: [http]
- id: settings-save
  as: administrator
  request: { method: POST, path: /wp-admin/options-general.php?page=toc, form: { heading_levels: [2, 3] } }
  record: [http, db]
- id: weekly-digest
  cron: { run_due: true, advance: 7d }
  record: [cron, email, db]
- id: rest-outline
  as: editor
  request: { method: GET, path: /wp-json/toc/v1/outline/123 }
  record: [http]
```

Scenarios are proposed by the agent from the spec (§1 step 2), then **reviewed by the user** in the converter's "Oracle scenarios" step. Admin-screen scenarios assert **effects** (DB diffs), not admin HTML, since our admin is schema-generated [I].

### 3.3 What gets recorded

| Kind | Captured | Mapped for comparison to |
|---|---|---|
| **HTTP** | status, allow-listed headers (`Content-Type`, `Location`, `Cache-Control`, `Set-Cookie` names only), body | same request against the test host with the converted module; path mapped through the URL map |
| **DB diff** | before/after snapshot of `posts`, `postmeta`, `options` (non-transient), `terms*`, `users`/`usermeta`, `comments*` and every plugin table found in the inventory; rows added/changed/removed | native objects/settings via the mapping table (§1 step 4) — compared **semantically**, not by table |
| **Email** | to, subject, text body, HTML body, headers subset, attachments (name + hash) | our `email` interface calls / delivery log in the test host |
| **Cron** | events scheduled/unscheduled (hook, schedule, args) and effects of running due events | jobs enqueued (name, payload, run-at) and their effects |
| **Outgoing HTTP** | blocked attempts (method, host, path) | declared `http-egress` capabilities (must be a subset, and need approval) |
| **Logs** | PHP notices/warnings | informational |

### 3.4 Normalisation and comparison

Normalisers run on both sides before comparison [I]:

| Normaliser | Rule |
|---|---|
| Time | ISO timestamps, `Date` headers, `post_date*`, relative strings → `<T+n>` relative to scenario start |
| IDs | auto-increment IDs and UUIDs → symbolic `<id:post:1>` by first appearance |
| Secrets/randomness | nonces (`_wpnonce`, `wp_rest`), CSRF tokens, session cookies, `wp_fast_hash` values → `<nonce>` |
| URLs | origin → `<site>`; mapped permalinks → canonical path |
| HTML | parse with html5ever; drop comments and `<script>`/`<style>` from WordPress core and other plugins; collapse whitespace; sort attributes and class lists; remove WordPress-only wrapper classes listed per plugin (e.g. `wp-block-*`) [I] |
| JSON | key order sorted; numbers compared numerically |
| Email | line endings, `Message-ID`, `Date`, boundary strings |
| DB | ignore `_edit_lock`, `_edit_last`, transients, `cron` option bookkeeping, `post_modified*` |

Comparison modes, chosen per golden [I]:

- **exact** after normalisation (JSON APIs, emails, DB diffs);
- **structural** (HTML): a selector-level assertion set is derived from the golden (text and attributes of elements the plugin produced) and must hold on our output; layout markup may differ;
- **effect** (admin flows): only DB/email/cron effects are compared.

**Score** = passing goldens / total goldens. A golden may be **waived** only by the user with a reason; waivers are listed in the report and do not count as passes [I]. Goldens are committed under `modules/<id>/tests/goldens/` and run in the checks gate on every later change [I].

---

## 4. Licensing gate

Runs before any source is read by a model.

```
                    ┌──────────────────────────────┐
                    │ Detect licence               │  plugin header "License:", license.txt,
                    │ (header, files, SPDX, repo)  │  composer.json, wordpress.org listing [I]
                    └──────────────┬───────────────┘
                                   │
                    ┌──────────────▼───────────────┐
                    │ User attests rights           │  "I legitimately obtained this copy and
                    │ (always required)             │   may modify it for my own site" [I: wording]
                    └──────────────┬───────────────┘
                no ◄───────────────┤ yes
                 │                 │
             DECLINE    ┌──────────▼───────────┐
                        │ GPL / GPL-compatible? │
                        └──┬──────────────┬─────┘
                       yes │              │ no / unknown / proprietary
                           │              │
          ┌────────────────▼───┐   ┌──────▼─────────────────────┐
          │ SOURCE-INFORMED     │   │ Offer SPEC-ONLY clean room │──── user declines ──► DECLINE
          │ output GPL-2.0+     │   │ (§4.1) or decline           │
          │ + attribution       │   └──────┬─────────────────────┘
          └────────┬────────────┘          │ accepts
                   │                       │
                   └──────────┬────────────┘
                              ▼
          ┌──────────────────────────────────────────────────┐
          │ Always: strip licence-key checks, update servers,│
          │ paid-service access (never reimplement); strip   │
          │ trademarks; exclude separately licensed assets   │
          │ unless their licence permits; no vendor endpoints│
          └──────────────────────────────────────────────────┘
```

Rules (PLAN §12.4, [licensing.md](../research/licensing.md)):

- **GPL plugins:** source-informed conversion; output under **GPL-2.0-or-later with attribution**. A conversion that keeps structure, logic or comments is very likely a derivative [I licensing].
- **Premium GPL plugins:** the PHP is GPL, so a legitimately obtained copy can be converted; the GPL does not grant trademarks, separately licensed images/CSS/JS, licence-key and update servers, or remote SaaS APIs [I licensing]. Conversion is something the user does to their own copy; **we never redistribute** converted premium plugins.
- **Unknown or proprietary:** spec-only clean room, or decline. M8 DoD: the gate **blocks proprietary plugins unless spec-only mode is chosen**.
- **Never** reimplement licence checks or paid-service access. Plugins that front a paid SaaS keep calling it only through a user-supplied account, as a declared `http-egress` host, with the user's own key as a secret [I].
- **Trademarks** are stripped; no implied endorsement.
- The gate decision, the attestation and the detected licence are written to the audit log and to `origin` in `module.toml` [I].

### 4.1 Clean-room spec-only mode

PLAN: agent A writes a spec from docs and black-box behaviour; agent B implements without source access; logs retained.

| | Agent A — spec writer | Agent B — implementer |
|---|---|---|
| Sees | public docs, the plugin's admin UI and public output **in the oracle**, recorded goldens (HTTP/DB/email/cron) | the spec, the goldens, our SDK docs and the site repo |
| Never sees | plugin source (the oracle runs it, but A's tools can't read files) [I] | plugin source, A's conversation, the plugin zip |
| Produces | `spec.md`: features, data shapes, behaviours, edge cases — no code, no identifiers copied from source beyond public option/meta keys and interoperability formats [I] | module code and tests |
| Separation | separate agent runs, separate contexts, separate tool sets; the builder enforces that B's context contains no artefact derived from source [I] |

- Black-box recordings from an oracle are **stronger** clean-room evidence than an LLM that read the source [I licensing]. A model's training data may still include the source — this is disclosed in the report [I].
- **Logs retained:** both agents' runs (prompts, tool calls, artefacts) are kept with the change request as evidence (retention ≥ the module's lifetime [I]).
- Interoperability formats (meta keys, table layouts, shortcode syntax, REST paths) may be matched so existing data and links keep working [V licensing (c)].
- Output licence: the user's choice (default Apache-2.0 [I]), recorded as `mode = "spec-only"`.

---

## 5. Compatibility tiers

| Tier | Strategy | Representative plugins | Success metric |
|---|---|---|---|
| **T0 data** | deterministic importer (native Rust) | ACF, CPT UI, Yoast / RankMath, Redirection, CF7 (+ Flamingo) | 100% mapped or reported |
| **T1 simple** | AI conversion | Hello Dolly, a shortcode plugin (e.g. Table of Contents Plus), Simple Custom Post Order | ≥ 95% goldens, ≤ 1 manual fix |
| **T2 medium** | AI + oracle | Redirection behaviour, an SMTP-settings plugin, a small custom-table plugin, a REST plugin | ≥ 80% goldens + gaps reported |
| **T3 complex** | native module + data importer | WooCommerce, Elementor, WPML / Polylang, The Events Calendar | data parity; features via native modules |

(PLAN §12.4.) Additional metrics [I]:

- **Agent budget:** the implement loop stays within PLAN's ≤ 8 build-fix iterations per round; cost is shown on the card (PLAN §10.5).
- **Static gap accuracy:** every hook in the inventory is either mapped or listed as a gap (100%).
- **Capability minimality:** the module's declared capabilities ⊆ what the goldens exercise, plus any listed in the plan.
- **Acceptance suite:** each representative plugin above has a committed fixture set; the M8 suite runs all of them and publishes per-tier scores (M8 DoD).

Tier assignment comes from the inventory: no behaviour beyond data → T0 (if an importer exists); a few hooks/shortcodes, no custom tables → T1; custom tables, REST, cron, email, settings screens → T2; page builders, commerce, multilingual, large plugins → T3 [I: heuristics].

Hook fidelity uses the PLAN §8.4 map; hooks that **cannot be mapped faithfully** (`all`, pluggable overrides, raw-SQL filters like `posts_where`/`posts_clauses`, echo/output buffering, global mutation, `shutdown` side effects, `pre_option_*`, `wp_loaded` ordering tricks, unbounded dynamic hook names) always appear as gaps.

---

## 6. T0 importer specs

Native Rust importers in `cms-migrate`, run inside a site migration ([site.md](site.md)) or standalone. Each produces mapping-plan rows ([site.md §4](site.md#4-mapping-plan-ui-model)) and report items. Source key names below are from general knowledge of these plugins and must be confirmed against fixture installs in M8 [I].

### 6.1 ACF (Advanced Custom Fields)

**Source data** [I]

| Item | Storage |
|---|---|
| Field groups | `acf-field-group` posts: `post_title` = label, `post_excerpt` = key-ish slug, `post_name` = `group_…` key, `post_content` = serialized settings incl. **location rules** |
| Fields | `acf-field` posts: `post_parent` = group (or parent field), `post_excerpt` = field **name**, `post_name` = `field_…` key, `post_content` = serialized settings (type, choices, required, return format, sub-fields) |
| Local JSON / PHP | `acf-json/*.json` in the theme; groups registered in PHP (`acf_add_local_field_group`) exist only at runtime → captured from the **oracle** (`acf_get_field_groups()` dump) [I] |
| Values | postmeta / termmeta / usermeta: `name` → value, `_name` → `field_…` key (pointer row) [V audit (d)]; options pages → `options_<name>` / `_options_<name>` options |
| Repeater | `name` = row count; `name_{i}_{sub}` per row (+ pointer rows) |
| Flexible content | `name` = serialized array of layout names; `name_{i}_{sub}` per row |
| Group | `name_{sub}` |
| Relationship / post object / gallery / checkbox | serialized arrays of IDs or values |

**Native mapping**

| ACF type | Native field (`schemas/*.toml`) |
|---|---|
| `text`, `textarea`, `password`→(skip, reported) | `text` (`multiline` for textarea [I]) |
| `number`, `range` | `int` or `float` (from step/decimals) [I] |
| `email`, `url` | `text` + rule `email` / `url` [I] |
| `wysiwyg` | `richtext` (via `wpautop` → AST, [site.md §5.3](site.md#53-wpautop-normaliser)) |
| `image`, `file` | `ref` → `core.media` |
| `gallery` | list of `ref` → `core.media` [I] |
| `select`, `radio`, `button_group` | `enum` with choices [I] |
| `checkbox`, multi-select | list of `enum` [I] |
| `true_false` | `bool` [I] |
| `date_picker` (stored `Ymd`) | `date` [I] |
| `date_time_picker` (`Y-m-d H:i:s`, site tz) | `datetime` (converted to UTC) |
| `time_picker` | `time` [I] |
| `color_picker` | `text` + rule `color` [I] |
| `link` | `json` `{url,title,target}` |
| `post_object`, `relationship`, `page_link` | `ref` (single or list) → mapped object type, IDs remapped |
| `taxonomy` | `terms` |
| `user` | `ref` → `core.user` |
| `google_map`, `oembed` | `json` / `embed` [I] |
| `group` | flattened `<group>_<sub>` fields, or `json` [I] |
| `repeater` | child object type `<type>.<field>` with `ref` back + order, or `json` list when the user chooses [I] |
| `flexible_content` | `json` list of `{layout, fields}`; or section list when used as a page builder [I] |
| `clone` | resolved to the cloned fields |

- **Location rules** (`post_type == event`, `page_template == x`, `taxonomy == y`, `options_page`) → which type the fields attach to; complex rule sets → reported [I].
- Settings `required`, `maxlength`, `min`/`max` → schema `required`/`max`/`min`/`rules` (PLAN §6.1).
- Validation-only or conditional logic (`conditional_logic`) → admin field groups visibility [I]; unsupported conditions reported.

### 6.2 CPT UI (Custom Post Type UI)

**Source data** [I]: options `cptui_post_types` and `cptui_taxonomies` (serialized arrays keyed by slug), each with `name`, `label`, `singular_label`, `description`, `public`, `publicly_queryable`, `show_ui`, `has_archive` (+ custom archive slug), `rewrite` + `rewrite_slug` + `rewrite_withfront`, `hierarchical`, `supports[]`, `taxonomies[]`, `menu_icon`, `show_in_rest`, `exclude_from_search`; taxonomies add `object_types[]`, `hierarchical`, `show_admin_column`.

**Native mapping**

| CPT UI | Native |
|---|---|
| post type `name` | `id = "site.<name>"` schema file `schemas/<name>.toml`, `class = "editorial"` |
| `label` / `singular_label` | `label = { one, many }` |
| `supports`: title, editor, excerpt, thumbnail, author, comments, revisions, page-attributes, custom-fields | fields `title`, `body` (richtext), `excerpt`, `featured_image` (ref media), author column, revisions on, `parent` + `menu_order`; `custom-fields` → meta handled by the field importer |
| `public` / `publicly_queryable` / `rewrite_slug` / `has_archive` | `routes = { public = "/<rewrite_slug>/{slug}" }` + archive route; non-public → no public route |
| `hierarchical` | `parent` ref field + nested routes [I] |
| `exclude_from_search` | `searchable = false` on fields [I] |
| `show_in_rest` | REST is generated anyway (PLAN §8); ignored [I] |
| `menu_icon`, `show_ui` | `admin.nav` entry [I] |
| taxonomy | `core.term` taxonomy definition + `terms` field on each object type |

Schemas generated here go through normal schema approval ([site.md §4](site.md#4-mapping-plan-ui-model)). The same mapping is used for CPTs found in the inventory without CPT UI (registered in theme/plugin code) — then args come from the oracle's `get_post_types( [], 'objects' )` dump [I].

### 6.3 Yoast SEO and Rank Math

Target: the first-party `seo` module (PLAN §9) [I: field names].

**Per-object meta** [I]

| Yoast postmeta | Rank Math postmeta | Native `seo` field |
|---|---|---|
| `_yoast_wpseo_title` | `rank_math_title` | `seo.title` (template vars translated) |
| `_yoast_wpseo_metadesc` | `rank_math_description` | `seo.description` |
| `_yoast_wpseo_canonical` | `rank_math_canonical_url` | `seo.canonical` (URL rewritten) |
| `_yoast_wpseo_meta-robots-noindex` / `-nofollow` / `-adv` | `rank_math_robots` (serialized array) | `seo.robots` set |
| `_yoast_wpseo_focuskw` (+ premium related keyphrases) | `rank_math_focus_keyword` | `seo.focus_keyphrase` (editorial hint only) |
| `_yoast_wpseo_opengraph-title` / `-description` / `-image(-id)` | `rank_math_facebook_title` / `_description` / `_image(_id)` | `seo.og.{title,description,image}` |
| `_yoast_wpseo_twitter-title` / `-description` / `-image` | `rank_math_twitter_*` | `seo.twitter.*` |
| `_yoast_wpseo_primary_<taxonomy>` | `rank_math_primary_<taxonomy>` | `seo.primary_term` (remapped) |
| `_yoast_wpseo_bctitle` | `rank_math_breadcrumb_title` | `seo.breadcrumb_title` |
| `_yoast_wpseo_schema_page_type` / `_article_type` | `rank_math_rich_snippet` + schema meta | `seo.schema_type` (types we support; rest reported) |

**Site-level**

| Source | Native |
|---|---|
| Yoast `wpseo_titles` option (title/description templates per type and taxonomy, separator, `noindex-<type>`) / Rank Math `rank-math-options-titles` | `seo` settings: per-type templates and defaults |
| Yoast term meta in option `wpseo_taxonomy_meta`; Rank Math termmeta `rank_math_*` | `seo` fields on terms |
| Yoast `wpseo_social` / Rank Math social options | site social profiles, default OG image |
| Yoast Premium redirects (option `wpseo-premium-redirects-base`) / Rank Math table `{prefix}rank_math_redirections` | `routes` rows `kind = redirect` (same rules as §6.4) |
| Yoast `{prefix}yoast_indexable*` tables | **not imported** (derived caches) |
| XML sitemap settings | our sitemap settings (exclusions per type) |

**Template variables:** Yoast `%%title%%`, `%%sitename%%`, `%%sep%%`, `%%excerpt%%`, `%%category%%`, `%%page%%`, … and Rank Math `%title%`, `%sitename%`, `%sep%`, … are translated to minijinja expressions (`{{ object.title }}`, `{{ site.name }}`, …). Unknown variables are kept literally and reported [I].

Parity check: per URL, the rendered `<title>`, meta description and canonical must equal the old site ([site.md §9](site.md#9-parity-test-suite)).

### 6.4 Redirection

**Source data** [I]: tables `{prefix}redirection_items` (`url`, `match_url`, `match_data`, `regex`, `action_type`, `action_code`, `action_data`, `match_type`, `group_id`, `position`, `status`, `last_count`, `last_access`), `{prefix}redirection_groups` (`name`, `module_id`, `status`), `{prefix}redirection_404`, `{prefix}redirection_logs`; settings option `redirection_options`.

| Source | Native |
|---|---|
| enabled item, `match_type = url`, `regex = 0`, `action_type = url` | `routes (path, target, kind = redirect, status_code = action_code)`; query-string handling from `match_data` [I] |
| `regex = 1` | regex redirect rule (evaluated after exact routes, in `position` order) [I]; patterns validated for ReDoS-safe Rust `regex` syntax; incompatible patterns reported |
| `action_type = error` (404/410) | `routes kind = gone / not_found` [I] |
| `action_type = pass` / `random` / `nothing` | reported |
| `match_type` ≠ url (`login`, `role`, `referrer`, `agent`, `cookie`, `header`, `ip`, `server`, `language`, `page`, `custom`) | **T2 behaviour** — "Redirection behaviour" is a T2 representative (§5); the importer reports these and the conversion handles them as route middleware |
| disabled items / groups | imported disabled [I] |
| `redirection_404` | optional: seeds the "top 404s" report; not imported as data |
| `redirection_logs`, hit counts | not imported (counts kept as a note [I]) |
| groups with `module_id` Apache/Nginx | reported (server-config modules) |

Chained redirects are collapsed and loops rejected at import [I]. Redirect parity is checked per rule ([site.md §9](site.md#9-parity-test-suite)).

### 6.5 Contact Form 7 (+ Flamingo)

Target: the first-party `forms` module (PLAN §9) [I: field names].

**Source data** [I]

| Item | Storage |
|---|---|
| Form | `wpcf7_contact_form` post; meta `_form` (form template with form tags), `_mail` and `_mail_2` (serialized: `subject`, `sender`, `body`, `recipient`, `additional_headers`, `attachments`, `use_html`, `exclude_blank`), `_messages` (serialized map), `_additional_settings` (text: `on_sent_ok`, `skip_mail`, `demo_mode`, `acceptance_as_validation`, …), `_locale` |
| Embed | shortcode `[contact-form-7 id="…" title="…"]` (or the CF7 block) in content |
| Submissions | **not stored by CF7**; Flamingo stores them as `flamingo_inbound` posts (meta `_field_<name>`, `_meta`, channel term) and contacts as `flamingo_contact` posts |

**Form tag mapping**

| CF7 tag | Native form field |
|---|---|
| `text`, `email`, `url`, `tel`, `number`, `range`, `date`, `textarea` (`*` = required) | same-named field types with `required`, `minlength`/`maxlength`, `min`/`max`, placeholder, default |
| `select`, `checkbox`, `radio` (options, `multiple`, `include_blank`, `use_label_element`) | `select` / `checkbox-group` / `radio-group` |
| `acceptance` | `consent` (required checkbox) |
| `file` (`limit`, `filetypes`) | `file` → private media, size/type limits, upload sniffing (PLAN §11) |
| `quiz` | honeypot + time-trap replace it (PLAN §11 public abuse); quiz reported [I] |
| `submit` | submit button label |
| `recaptcha`, Turnstile / other integrations | not migrated; optional captcha module; keys are secrets to re-enter [I] |
| unknown / third-party tags | reported |

**Mail mapping:** `_mail` / `_mail_2` → two email templates on the form's `submitted` event (`forms.submission.created@1` [I]); mail-tags `[your-name]`, `[_site_title]`, `[_date]`, `[_remote_ip]` … → minijinja `{{ fields.your_name }}`, `{{ site.name }}`, … ; `use_html` → HTML template; attachments → file field refs. Recipients are validated; sending to real recipients from a converted form needs approval (PLAN §10.7). `_messages` → validation message catalogue; `_additional_settings` → mapped where equivalent, otherwise reported (JS hooks like `on_sent_ok` are always reported).

**Flamingo:** `flamingo_inbound` → `forms.submission` **business records** (append-only, PII-flagged fields, retention setting) linked to the converted form; `flamingo_contact` → reported or a contacts type if one exists [I].

**Embeds:** the shortcode mapper replaces `[contact-form-7 id=…]` with a forms block referencing the new form ([site.md §5.2](site.md#52-shortcodes)).

---

## 7. Conversion report template

`modules/<id>/CONVERSION.md`, committed with the module and shown in the converter's final step [I: location].

```markdown
# Conversion report: <plugin name> <version> → modules/<id>

| | |
|---|---|
| Change request | cr_01J… |
| Tier | T1 / T2 / T3 (T0 importer: yes/no) |
| Mode | source-informed (GPL-2.0-or-later, attribution) / spec-only clean room |
| Licence detected / attested | GPL-2.0-or-later / attested by <user> on <date> |
| Output licence | GPL-2.0-or-later |
| Model(s) | <provider/model>, iterations: n/8, cost: <amount> |
| Goldens | 47 / 50 passed (94%), 1 waived, 2 failed |
| Verdict | complete / partial / unsupported |

## Feature inventory
| Feature | Source evidence (hook/shortcode/table/route) | Native implementation | Status | Goldens |
|---|---|---|---|---|
| TOC on posts | `the_content` filter, priority 100 | `render.content.transform@1` filter | complete | 12/12 |
| Settings page | `add_options_page`, option `toc_plus_options` | module settings + generated admin | complete | 5/5 |
| Widget | `WP_Widget` subclass | — | unsupported (widgets deferred) | — |

## Data migration
| Source | Rows | Target | Mapped | Reported |

## Hooks not mapped faithfully
| Hook | Why (PLAN §8.4) | Effect | Workaround |

## External services and secrets
| Host / service | Purpose | Declared egress | Secret to re-enter |

## Removed by policy
- Licence-key check / update server (never reimplemented)
- Trademarks and branded assets: <list>

## Capability diff
+ objects:core.article:r
+ settings

## Risks
## Manual steps
1. …

## Waivers
| Golden | Reason | Approved by |

## Clean-room evidence (spec-only mode)
- Spec writer run: <id>; implementer run: <id>; logs retained at <path>
```
