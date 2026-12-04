# cms-wp

Pure WordPress import logic for the content slice ([docs/slices/content-slice.md](../../docs/slices/content-slice.md#importer-cms-wp--cms-coreimport)). No database, no network.

- `parse_wxr` / `WxrReader`: streaming WXR 1.0–1.2 parser (quick-xml). DOCTYPEs are rejected; only XML's predefined entities and character references are resolved.
  - **Bounded memory.** `WxrReader` holds one entry at a time. A single XML event is capped at 32 MiB in the byte source, before quick-xml buffers it, and one entry at 64 MiB of text. `tests/wxr_memory.rs` streams a generated 200 MB file at a peak RSS under 100 MB.
  - **Positioned errors.** Malformed XML (end-tag names are checked), truncation (EOF inside any element) and oversized input give a line, column and byte offset.
  - **Fuzzing.** `fuzz/` has a cargo-fuzz target on a pinned nightly: `cd crates/cms-wp/fuzz && cargo fuzz run wxr corpus/wxr ../../../fixtures/wp-site -- -dict=wxr.dict` (likewise `unserialize`). CI runs both nightly.
- `blocks::parse_blocks`: port of `WP_Block_Parser`, including its error recovery.
- `convert_content`: post content (blocks or classic) → Tiptap JSON plus per-item warnings (unsupported blocks, shortcodes, HTML).
- `wpautop::wpautop`, `shortcodes::{find_shortcodes, parse_atts}`: classic-content helpers.
- `AttachmentIndex`: attachments by id, parent and any size-variant URL.
- `parse_upload_url`, `rewrite_html_urls`, `rewrite_doc_urls`, `for_each_image_mut`: URL matching and rewriting.
- `inventory::Inventory::from_wxr`: what an export contains, for the migration wizard and the mapping plan. `tests/inventory.rs` snapshots it for `fixtures/wp-site/`.
- `block_support` / `shortcode_support`: what `convert_content` does with each block or shortcode (converted, kept as HTML, dropped, unsupported).
- `php::{unserialize, maybe_unserialize}`: safe subset: scalars, arrays and `stdClass`. Every other object is refused, naming its class, and so are references. Depth and element counts are bounded. `tests/php_goldens.rs` checks it against PHP's own results for every serialized value in `fixtures/wp-site/`; the `unserialize` fuzz target runs nightly.
- `verify_wp_password`: `$wp$2y$`, phpass `$P$`/`$H$`, bcrypt, legacy MD5.

The ports are checked against WordPress 7.1.3's own functions: `tests/wp_vectors.rs` replays `fixtures/wp/wp-vectors.json` (wpautop, parse_blocks, shortcode_parse_atts), `tests/fixture.rs` runs the whole real export in `fixtures/wp/`, and `tests/wxr_site.rs` counts every record of the M5 fixture site in `fixtures/wp-site/`.
