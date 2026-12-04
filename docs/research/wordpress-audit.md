# WordPress core source audit

**Reviewed on 2026-10-13** over HTTP (raw.githubusercontent.com and `gh api`). Nothing was cloned.

| Ref | Value |
|---|---|
| Repository | https://github.com/WordPress/wordpress-develop |
| Trunk | commit `f1364daecff7433cdbffdbe625c6c4009a179b6e` (2026-10-12T21:56Z). `src/wp-includes/version.php`: `$wp_version = '7.2-alpha-63166-src'`, `$wp_db_version = 61833`, `$required_php_version = '7.4'`, `$required_mysql_version = '5.5.5'` |
| Latest stable | tag `7.1.3`, commit `ab1bc858a3f02a99c175d9e93c019254a4d5692c` (2026-10-06). Same `db_version`, so the schema matches trunk |
| Recent tags | 7.1.0–7.1.3, 7.0.4–7.0.7 |
| Tools | WP-CLI v2.12.0 (2025-05-07); WordPress Importer 0.9.6 (2026-08-27) |
| Licence | `src/license.txt`: GPLv2 or any later version |

**Tags:**

- **[V]** read in the source.
- **[M]** from memory or general knowledge, not re-checked.

Line numbers refer to trunk as fetched.

---

## 1. Bootstrap and request lifecycle [V]

**`src/wp-blog-header.php`**

1. Loads `wp-load.php` (line 13).
2. Calls `wp()` (16).
3. Includes `template-loader.php` (19).

**`src/wp-load.php`**

- Defines `ABSPATH` and locates `wp-config.php`, also checking the parent directory.
- If there is no config, it redirects to `setup-config.php`.

**`src/wp-settings.php`** runs in this order:

| Line | Step |
|---|---|
| 40 | `wp_check_php_mysql_versions()` |
| 79 | `wp_maintenance()` |
| 98 | `advanced-cache.php` drop-in, if `WP_CACHE` is set |
| 117 | `functions.php` |
| 136 | `db.php` drop-in, then `wpdb` |
| 152 | `wp_start_object_cache()` |
| 162 | multisite only: `ms-settings.php` |
| 169 | `SHORTINIT` exit point |
| 510 | must-use plugins loop, firing `mu_plugin_loaded` |
| 528 | network plugins, firing `network_plugin_loaded` |
| **563** | **`muplugins_loaded`** |
| 570 | `wp_cookie_constants()` |
| 581 | `create_initial_post_types()` |
| 594 | active plugins via `wp_get_active_and_valid_plugins()`, firing `plugin_loaded` |
| 624 | **`pluggable.php`**. It loads *after* plugins, which is how plugins override `wp_hash_password`, `wp_mail` and similar |
| **642** | **`plugins_loaded`** |
| 655 | `sanitize_comment_cookies` |
| 710 | `$wp_roles = new WP_Roles()` |
| **717** | **`setup_theme`** |
| 724 | `load_default_textdomain()` |
| 753–759 | theme `functions.php`, child before parent |
| **769** | **`after_setup_theme`** |
| **791** | **`init`** |
| **813** | **`wp_loaded`** |

**`src/wp-includes/class-wp.php`**

- `$public_query_vars` (18): about 45 query vars that can be set from the URL (`m`, `p`, `s`, `cat`, `tag`, `name`, `pagename`, `post_type`, `feed`, `paged`, …).
- `$private_query_vars` (28): settable only from code.
- `parse_request()` (136) exposes these extension points:
  - `do_parse_request` short-circuit (148)
  - `query_vars` filter (309)
  - `request` filter (407)
  - `parse_request` action (416)
- `main()` (817) runs init → parse_request → query_posts → handle_404 → register_globals, then fires `wp` (837).
- `send_headers` passes headers through the `wp_headers` filter.

**`src/wp-includes/template-loader.php`**

- Fires `template_redirect` (23). HEAD requests exit early (36).
- Then checks a fixed sequence of conditional tags (68–84). The first match picks the template:
  - embed → 404 → search → front_page → home → privacy_policy
  - → post_type_archive → tax → attachment → single → page → singular
  - → category → tag → author → date → archive
- Falls back to `get_index_template()`.
- Applies the `template_include` filter (114), then fires `wp_before_include_template` (130).

**Implication for us:** this lifecycle is global, implicit and order-dependent, and it cannot be reproduced faithfully outside WordPress. We replace it with an explicit request pipeline (route → auth → declared query plan → section render) and explicit module lifecycle phases.

## 2. Hooks [V]

**Globals** (`src/wp-includes/plugin.php` 29–55):

| Global | Holds |
|---|---|
| `$wp_filter` | hook name → `WP_Hook` |
| `$wp_actions` / `$wp_filters` | counters (`did_action`, `did_filter`) |
| `$wp_current_filter` | stack of hooks currently running (`current_filter`, `doing_filter`) |

**Registration**

- `add_filter($hook, $cb, $priority = 10, $accepted_args = 1)` is at line 122.
- `add_action` is an alias for it (457).

**`src/wp-includes/class-wp-hook.php`**

- **Priority ordering.** Callbacks sit in integer priority buckets, sorted by `ksort(SORT_NUMERIC)` (110). Within a bucket they run in insertion order.
- **Callback identity.** `_wp_filter_build_unique_id` derives the ID from the function name or `spl_object_hash`. This makes closures and object instances hard to remove.
- **Argument passing.** `apply_filters` (339) slices arguments to `accepted_args` (366–371). With `accepted_args = 0`, the callback gets no arguments at all.
- **Nested firing.** `$nesting_level`, `$iterations[]` and `$current_priority[]` let a hook fire again while it is already running.
- **Changing callbacks mid-run.** Adding or removing a callback during iteration triggers `resort_active_iterations()` (115, 223, 322).
- **`do_action` is `apply_filters` with `doing_action = true`.** Its return value is thrown away (391).
- **`all` hook.** Handled by `do_all_hook`, which runs on every hook firing.

### Pain points (analysis)

1. Arguments and return values are untyped. A filter can return any type and break every downstream callback.
2. Ordering is negotiated through magic numbers (`PHP_INT_MAX`, 9999), which leads to "priority wars".
3. `accepted_args` counting is error-prone.
4. All hook state is global and mutable.
5. Nothing separates pure filters from side effects. Filters commonly run queries or make HTTP requests.
6. Actions frequently `echo` output, so callers need output buffering. Core even registers `wp_ob_end_flush_all` on `shutdown` (`default-filters.php:448`).
7. Dynamic hook names (`"save_post_{$post_type}"`) defeat static analysis.
8. There is no record of which plugin registered a callback.
9. Removing a callback needs the identical callable and priority.

## 3. Data model: `src/wp-admin/includes/schema.php` [V]

`$max_index_length = 191` (53) is the utf8mb4 workaround for prefix indexes.

### Per-site tables (`$blog_tables`)

| Table | Line | Key columns / indexes |
|---|---|---|
| `termmeta` | 56 | `meta_id`, `term_id`, `meta_key`, `meta_value longtext`. Indexes: `term_id`, `meta_key(191)` |
| `terms` | 65 | `term_id`, `name`, `slug`, `term_group`. Indexes: `slug(191)`, `name(191)` |
| `term_taxonomy` | 74 | `term_taxonomy_id`, `term_id`, `taxonomy`, `description`, `parent`, `count`. UNIQUE(`term_id`, `taxonomy`) |
| `term_relationships` | 85 | PK(`object_id`, `term_taxonomy_id`), `term_order`. Polymorphic: `object_id` can point at different object kinds |
| `commentmeta` | 92 | meta pattern |
| `comments` | 101 | `comment_type` default `'comment'` (114). Indexes: `post_ID`, (`approved`, `date_gmt`), `date_gmt`, `parent`, `author_email(10)` |
| `links` | 124 | legacy |
| `options` | 141 | `option_value longtext NOT NULL`, `autoload varchar(20) DEFAULT 'yes'`. UNIQUE `option_name`, plus an `autoload` index |
| `postmeta` | 150 | `post_id`, `meta_key(191)` |
| `posts` | 159 | `post_status` default `'publish'`, `post_content_filtered`, `guid varchar(255)`, `post_type varchar(20)` default `'post'`. Indexes: `post_name(191)`, `type_status_date(post_type, post_status, post_date, ID)`, `post_parent`, `post_author`, `type_status_author` |

### Global and multisite tables

- **`users`:** `user_pass varchar(255)`, `user_activation_key varchar(255)`. The multisite variant adds `spam` and `deleted`.
- **`usermeta`:** indexes on `user_id` and `meta_key`.
- **Multisite (`$ms_global_tables`, 248+):** `blogs`, `blogmeta`, `registration_log`, `site`, `sitemeta`, `signups`. Each site also gets its own per-site tables named `wp_N_*` [M].

### Autoload values

- Modern values: `on`, `off`, `auto`, `auto-on`, `auto-off` (`option.php` 954, 1287–1337).
- Legacy values: `yes`, `no`. The schema default is still `'yes'`.
- `wp_determine_option_autoload_value()` turns off autoload for large values. The threshold is about 150 KB [M].

### Serialization

- `meta.php` `add_metadata`/`update_metadata` call `maybe_serialize()` (106, 271).
- Arrays and objects are stored as PHP-serialized strings.

### Core post types and statuses

- **Post types** (`post.php` `create_initial_post_types()`):
  - `post`, `page`, `attachment`, `revision`, `nav_menu_item`
  - `custom_css`, `customize_changeset`, `oembed_cache`, `user_request`
  - `wp_block`, `wp_template`, `wp_template_part`, `wp_global_styles`, `wp_navigation`
  - `wp_font_family` (597), `wp_font_face` (629)
- **Statuses:** `publish`, `future`, `draft`, `pending`, `private`, `trash`, `auto-draft`, `inherit`, plus privacy-request statuses.
- **Taxonomies** (`taxonomy.php` 63–227): `category`, `post_tag`, `nav_menu`, `link_category`, `post_format`, `wp_theme`, `wp_template_part_area`, `wp_pattern_category`.

### Trash and revisions

- **Trash** is a status change plus three meta keys: `_wp_trash_meta_status`, `_wp_trash_meta_time` and `_wp_trash_meta_comments_status` (`post.php` 4250–4421). Trashed items are deleted after `EMPTY_TRASH_DAYS`.
- **Revisions** are rows with `post_type = revision`, status `inherit` and `post_parent` set to the original. Retention is controlled by `WP_POST_REVISIONS` and the `wp_revisions_to_keep` filter (`revision.php` 816).

### EAV problems (analysis)

- `meta_value` is untyped longtext, and only `meta_key(191)` is prefix-indexed.
- Querying by value needs full scans and casts.
- A key can have multiple rows.
- `meta_query` turns into a chain of self-JOINs.
- One `posts` table is overloaded with templates, menus, CSS, changesets, fonts and the oEmbed cache.

### Runtime-only registration [M]

- `register_post_type`, `register_taxonomy` and `register_meta` exist only at runtime and are not persisted.
- If the plugin that registered them is deactivated, its rows are left orphaned.

## 4. Roles and capabilities [V]

**Role storage** (`class-wp-roles.php`)

- All roles are saved in one option, `{prefix}user_roles`, via `update_option` (190, 214, 239).
- The `$wp_user_roles` global can override it (87–89).

**User capabilities** (`class-wp-user.php`)

- Stored in usermeta `{prefix}capabilities` as a serialized `role => true` array.
- The legacy `{prefix}user_level` is still kept (143, 484).

**Meta capabilities**

- `capabilities.php` `map_meta_cap()` (45) is an ~800-line `switch`.
- It covers edit/delete/read/publish post, `*_meta`, `edit_term`, `unfiltered_html`, `install_plugins`, network and privacy capabilities.

**Problems**

- Role definitions live in the DB.
- Capabilities added by a removed plugin linger.
- Capability names are untyped strings.
- There is no resource-scoped ACL beyond the post-author check.

## 5. Auth and security [V]

### Passwords

**Hashing (WP 6.8+).** `pluggable.php` `wp_hash_password()` (2764):

- The algorithm defaults to `PASSWORD_BCRYPT`. It can be changed with the `wp_hash_password_algorithm` / `wp_hash_password_options` filters (2800, 2816).
- The password is first pre-hashed: `base64(hmac-sha384(password, 'wp-sha384'))` (2824).
- The stored value is `'$wp' . password_hash(...)`, i.e. `$wp$2y$…` (2827).

**Verifying.** `wp_check_password()` (2854):

- Accepts phpass `$P$` via `new PasswordHash(8, true)` (2875–2878), and plain `$2y$`.
- `wp_password_needs_rehash()` (2922) upgrades old hashes on login.

**`wp_fast_hash()`** (`functions.php` 9512):

- A Sodium generichash keyed `'wp_fast_hash_6.8+'`, with a `$generic$` prefix.
- Used for:
  - Reset keys, stored as `time:hash` in `user_activation_key` (`user.php` 3177). They expire after 1 day (`password_reset_expiration`, 3235).
  - Application passwords (`class-wp-application-passwords.php` 488).
  - Privacy request keys (`user.php` 5108).

### Application passwords

- Stored as a serialized array in usermeta `_application_passwords`, 24 characters each.
- The `using_application_passwords` option records that the feature is in use.

### Cookies and sessions

- `wp_generate_auth_cookie` (957) builds `user|expiration|token|hmac`.
- The HMAC is sha256, keyed with a fragment of the password hash, so changing the password invalidates cookies (861, 968).
- Cookies last 14 days with "remember me", otherwise 2 days (1088, 1097).
- Sessions are stored in usermeta `session_tokens`, keyed by sha256(token) (`class-wp-session-tokens.php` 70–71, `class-wp-user-meta-session-tokens.php` 27).

### Nonces

- `wp_create_nonce` / `wp_verify_nonce` (2546, 2481) are time-tick HMACs.
- `nonce_life` is 1 day, and a tick is half of that (2461–2463).
- They are **not single-use**. They are really CSRF tokens.

**Migration implication:** we can verify `$wp$2y$`, `$2y$` and `$P$` hashes natively in Rust and rehash to argon2id on first login, so imported users keep their passwords.

## 6. Block editor and themes [V]

### Serialization

- Blocks are stored in `post_content` as `<!-- wp:ns/name {json} -->…<!-- /wp:ns/name -->`, or self-closing `/-->`.
- The tokenizer regex is at `class-wp-block-parser.php` line 251. Content outside any block becomes a "freeform" block (314).
- `blocks.php` functions:

| Function | Line |
|---|---|
| `parse_blocks` | 2551 |
| `serialize_block(s)` | 1795 / 1837 |
| `get_comment_delimited_block_content` | 1750 |
| `render_block` | 2413 |
| `do_blocks` | 2573 |
| `register_block_type_from_metadata` (reads `block.json`) | 520 |
| `apply_block_hooks_to_content` | 1162 |

### Static and dynamic blocks

- Static blocks store their rendered HTML.
- Dynamic blocks render through `render_callback` or `render.php` [M on `render.php`].

### Block themes

- `block-template-utils.php` maps `wp_template` → `templates/` and `wp_template_part` → `parts/` (46–47). Templates are `.html` files containing block markup.
- When a user edits a template, the edit is stored as a post that overrides the file, linked by the `wp_theme` taxonomy. The `wp_template_part_area` taxonomy records the part's area (897).

### theme.json

- `class-wp-theme-json.php` `LATEST_SCHEMA = 3` (1095).
- Top-level keys: `blockTypes`, `customTemplates`, `description`, `patterns`, `settings`, `slug`, `styles`, `templateParts`, `title`, `version` (395).
- User style changes are stored in `wp_global_styles` posts.

### Classic themes

- Use the PHP template hierarchy (§1).

## 7. REST, cron, media, rewrite [V]

### REST

- `src/wp-includes/rest-api/` contains:
  - `class-wp-rest-server.php` and the request/response classes.
  - About 45 controllers: posts, terms, users, comments, attachments, revisions, autosaves, templates, global-styles, menus, navigation, fonts, plugins, themes, settings, widgets, block-types, patterns, site-health, application-passwords, and others.

### AI features in core (the parity bar)

- **Abilities API** (since 6.9):
  - `wp_register_ability()` (`abilities-api.php` 298).
  - Each ability has an `input_schema` and `output_schema` (JSON Schema), an `execute_callback`, a `permission_callback` and `meta`.
  - Exposed over REST under `wp-abilities/v1`.
- **AI Client** (since 7.0):
  - `wp_supports_ai()` (can be disabled with `WP_AI_SUPPORT`).
  - `wp_ai_client_prompt()` returns `WP_AI_Client_Prompt_Builder`, which wraps the bundled `php-ai-client`.
  - It integrates with Abilities as tools (`class-wp-ai-client-ability-function-resolver.php`).

### WP-Cron (`cron.php`)

- The whole schedule is one autoloaded `cron` option (1272, 1314).
- `spawn_cron` (911):
  - Takes a lock with the `doing_cron` transient and `WP_CRON_LOCK_TIMEOUT`.
  - Then sends a non-blocking loopback `wp_remote_post` (1002–1010).
- Since 6.9, `wp_cron()` (1031) defers spawning to `shutdown`, unless `ALTERNATE_WP_CRON` is set. `DISABLE_WP_CRON` turns it off for external cron.
- **Limitations:**
  - Depends on site traffic.
  - No retries and no dead-letter handling.
  - Every change rewrites the whole option.
  - Jobs can run twice or be skipped.

### Media

- Uploads go to `wp_upload_dir()` (`functions.php` 2434), under `uploads/YYYY/MM`.
- Each file gets an `attachment` post with two meta keys:
  - `_wp_attached_file`.
  - A serialized `_wp_attachment_metadata`: sizes, `image_meta`, `original_image`.
- `wp_create_image_subsizes` (`image.php` 240) generates the sub-sizes.
- `big_image_size_threshold` (default 2560, line 285) scales large originals down to a `-scaled` copy.

### Rewrite

- `rewrite_rules` is a regex → query map stored as an option (`class-wp-rewrite.php` 1497/1525).
- It is driven by `permalink_structure`.
- WordPress also writes `.htaccess` or IIS rules.
- `flush_rules` is expensive and often forgotten.
- Requests are matched by trying each regex in turn.

## 8. Plugin lifecycle [V]

- **Lifecycle hooks:** `register_activation_hook`, `register_deactivation_hook`, `register_uninstall_hook` (`plugin.php` 900, 923, 954).
- **Uninstall:** callbacks are stored in the `uninstall_plugins` option. Alternatively, a plugin ships `uninstall.php`, which runs with `WP_UNINSTALL_PLUGIN` defined (`wp-admin/includes/plugin.php` 1313–1335).
- **Headers:** `Requires at least`, `Requires PHP`, `Update URI`, and **`Requires Plugins` (6.5)**, which takes wordpress.org slugs (86–89). `class-wp-plugin-dependencies.php` detects circular dependencies.
- **No migration framework.**
  - `dbDelta()` (`upgrade.php` 2928) diffs CREATE TABLE text and is fragile.
  - Core uses `upgrade_NNN()` functions gated on `db_version`, the latest being `upgrade_700`.
  - Plugins hand-roll version checks against an option.

## 9. Export, import, CLI

- **WXR 1.2** (`export.php` 16) is RSS 2.0 plus the `wp:` namespace (526–541).
  - **Included [V]:**
    - authors, categories, tags, terms + termmeta, nav menus
    - posts + postmeta (raw serialized CDATA), `wp:attachment_url`, `is_sticky`, comments
    - `_edit_lock` is skipped (497)
  - **Not included [M]:**
    - options, password hashes, plugin tables
    - media binaries (the importer re-downloads them by URL and remaps IDs)
    - theme settings, widgets
- **WordPress Importer 0.9.6** [V] is a separate plugin.
- **WP-CLI v2.12.0:**
  - `wp search-replace` understands serialization.
  - Also `wp export/import`, `wp db`, `wp eval` [M].

## 10. Licensing

- **Core and bundled themes and plugins** are GPLv2-or-later. This includes the Gutenberg JS packages, some of which are also MPL; check before vendoring.
- **What creates a derivative work.** Copying or translating WordPress PHP into our code does. For example: `map_meta_cap`, the block-parser regex, the template hierarchy code.
- **What doesn't.** Implementing the observed behaviour clean-room does not, and neither does reading interoperability formats (WXR, block markup, DB schema).

---

## Capability map

The interpretive version, with a column for our design, is in [`../PLAN.md` §3](../PLAN.md).

### (a) Parity features

- **Content:**
  - posts, pages and custom types, with statuses draft / pending / private / future / trash
  - revisions and autosave
  - hierarchical and flat taxonomies
  - typed custom fields
- **Media:** library with responsive sub-sizes, srcset, alt text, scaled originals.
- **Users and auth:**
  - roles and capabilities with meta-cap mapping
  - default roles: admin, editor, author, contributor, subscriber
  - application passwords and REST auth
- **Site and routing:**
  - permalinks and redirects
  - comments with moderation
  - menus and navigation
- **Theme and editing:**
  - templates and template parts
  - patterns, synced and unsynced
  - global styles and fonts
  - block content with dynamic blocks
- **Integration and ops:**
  - a REST API roughly shaped like `wp/v2`
  - scheduled publishing
  - WXR import and export
  - privacy export and erase
  - multisite / multi-tenant
  - a hook-based extension system
  - an Abilities-style tool registry and a provider-agnostic AI client

### (b) Redesign

| Area | WordPress today | Our design |
|---|---|---|
| Hooks | priority numbers | typed, namespaced events and middleware with explicit before/after ordering, owner attribution, and a pure-filter vs effect split |
| Custom fields | EAV meta | typed columns or jsonb |
| Content tables | one overloaded `posts` table | per-type tables |
| Block content | comment-delimited HTML | a JSON AST, with HTML derived from it |
| Options | autoload heuristics | typed settings |
| Roles | stored in the DB | declared in code or config |
| Background jobs | WP-Cron | a real job queue |
| Schema changes | `dbDelta` | a migration framework |
| URL routing | regex `rewrite_rules` | a compiled router |
| CSRF | reusable "nonces" | proper CSRF tokens |
| Plugin access | full process access | capability-scoped access |

### (c) Defer

- Links manager, trackbacks and pingbacks, XML-RPC.
- Customizer, legacy widgets, post formats.
- `.htaccess` generation, oEmbed provider internals, `user_level`.
- The classic PHP template hierarchy. We import its *output* rather than emulate it.
- Multisite network admin.

### (d) Migration edge cases

- **Serialized PHP everywhere:** meta, options, `wp_user_roles`, `{prefix}capabilities`, `_wp_attachment_metadata`, `_application_passwords`, `session_tokens`, `cron`, widgets.
  - Search-and-replace breaks the `s:N:` length prefixes.
  - PHP object payloads are an injection risk. Use an allow-listed unserializer.
- **Hardcoded absolute URLs** in content, block attributes, meta and options, in http, https and www variants.
- **`guid` is a permanent identifier.** Don't rewrite it. For attachments it holds the file URL.
- **Content conversion:**
  - shortcodes; oEmbed URLs on their own line
  - `wpautop`: classic content has no `<p>` tags
  - mixed freeform and block content; blocks from plugins that are no longer installed
  - dynamic blocks with empty saved HTML
  - synced pattern and navigation references, which need ID remapping
- **Page builders and plugin data:**
  - Elementor (`_elementor_data` JSON)
  - Divi and WPBakery (shortcodes)
  - ACF (field-key pointer rows, serialized repeaters)
  - Yoast and RankMath SEO meta
  - WooCommerce: HPOS vs postmeta order storage
- **Multisite:** `wp_N_` prefixes, global users with per-site capability keys, `sunrise.php` domain mapping, legacy `ms-files` paths.
- **Encoding and dates:** a mix of autoload value styles; utf8 vs utf8mb4 tables and double-encoded mojibake; `post_date` stored in local time while `post_date_gmt` may be `0000-00-00`.
- **Leftover rows:** trash meta, revision and auto-draft bloat.
- **Media files:** missing sub-size files, `-scaled` originals, media offloaded to S3/CDN.
- **Legacy term and relationship data:** `term_group` aliases, shared-term splitting in pre-4.2 data, `term_relationships` pointing at non-post objects.
- **Other data to preserve:** `menu_order`, the `sticky_posts` option, all three password hash formats, username and email collisions across a multisite network.
