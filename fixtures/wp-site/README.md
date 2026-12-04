# M5 fixture WordPress site (E14-01)

The WordPress site the M5 import cards (E14-02 onwards) and E02-10 test against. The DoD's 5.1 "50-page / 200-post site". It's bigger and nastier than [`../wp/`](../wp/README.md), the content-slice fixture. That fixture stays as it is for the slice tests.

| File | What |
|---|---|
| `site.xml` | WXR 1.2 export ("All content") |
| `site.sql` | `mysqldump` of the whole database: the source for users with hashes (WXR has none), options and spam comments |
| `uploads/` | `wp-content/uploads`, minus the files deliberately deleted (see below) |
| `users.json` | each user's login, role, **plaintext password** and hash format |
| `wpautop.json` | WordPress's own `wpautop()` output for every classic-editor item and 35 edge strings (with and without `br`): the oracle for `cms-wp`'s port |
| `serialized.json` | every serialized value WordPress stored (options and all meta tables), with PHP's own verdict: `json_encode(unserialize($v, ['allowed_classes' => ['stdClass']]))`, or `refused` (another class) or `malformed`. The oracle for `cms-wp`'s unserializer |
| `generate.sh`, `compose.yml`, `build-site.php` | how all of the above are made |
| `assert-fixture.php` | checks that every edge case is present |

## Regenerate

One command. Needs Docker; nothing else is installed on the host:

```sh
fixtures/wp-site/generate.sh          # build, export, assert, then replace the committed files
KEEP=1 fixtures/wp-site/generate.sh   # also leave WordPress running on 127.0.0.1:8089
```

It brings up `mysql:8.4.11` and `wordpress:7.1.3-php8.3-apache`, installs the site with `wordpress:cli-2.12.0-php8.3`, runs `build-site.php` with `wp eval-file`, exports with `export_wp()` and dumps with `mysqldump`. The committed files are replaced only if `assert-fixture.php` passes. WordPress runs only here, never in production (C6). CI regenerates it nightly ([`nightly.yml`](../../.github/workflows/nightly.yml)) and checks the committed copy on every PR (`php fixtures/wp-site/assert-fixture.php`).

Content is deterministic: fixed dates, a seeded generator and a fresh install every time. Password hashes are salted, so they change on every run, and so does anything derived from them.

## Contents

- **Counts:** 200 published posts and 50 published pages. On top of those: a draft, pending, scheduled, private and trashed post, a draft page and a private page, a reusable block, and 10 attachments.
- **Users and hashes:** six users, one per role, including a contributor and two subscribers. Their hashes cover every format WordPress 7.1 accepts at login:
  - `$wp$2y$` (6.8+)
  - `$P$` phpass (pre-6.8)
  - `$2y$` plain bcrypt (bcrypt plugins)
  - a bare MD5 (pre-2.5; WordPress still accepts it and rehashes on login)
- **Site settings:**
  - Table prefix `wpfx_`.
  - Timezone `Australia/Sydney`, not UTC.
  - Date permalinks `/%year%/%monthnum%/%postname%/`.
  - A static front page (Home) and a posts page (Blog).
- **Terms:** categories nested three deep, `Café Culture` (slug `cafe-culture`), and a tag `漢字` with a percent-encoded slug.
- **Pages:** nested three deep (About → Team → History), a page with a custom template, a Cyrillic page with a percent-encoded slug, and 38 location pages under Locations.
- **Menus:** two classic menus (Main with nested items, a category item and a custom link; Footer). `export_wp()` writes each `nav_menu` term twice, so parsers must dedupe.

PLAN §3 edge cases, each checked by `assert-fixture.php`:

| Edge case | Where |
|---|---|
| Serialized meta | post `serialized-meta`: an array with multibyte strings, a `stdClass`, a foreign object `O:11:"Acme_Widget"` (must be refused), double-serialized meta, a wrong byte length left by a naive search-replace |
| UTF-8 mojibake | post `mojibake-post` (title and content: `CafÃ©`, `â€œ`); `unicode-post` is the correct UTF-8 counterpart |
| Zero `post_date_gmt` | the draft and pending posts, the draft page, and the published post `zero-gmt-published` |
| http/https/www URL variants | post `url-variants`: https, http, https+www, http+www, protocol-relative and root-relative links, plus `?p=`, `?page_id=`, category, tag, date archive, author, attachment page, an http upload URL, the feed, search, a fragment and query, the Cyrillic page and an external link; generated posts link back to earlier posts, every 7th over http |
| `-scaled` images | `harbour.jpg` (2600 px) and `skyline.jpg` (3000 px): both the original and `-scaled` are on disk, and `skyline` is linked by its `-scaled` URL |
| Missing sub-sizes | `team.jpg`: the metadata lists `-300x200` and `-768x512`, but those files are deleted; page `media-library` links the missing `-300x200` |
| Missing original | `lost.jpg`: the attachment row and metadata exist, but no file does |
| `sticky_posts` | three sticky posts (`is_sticky` in the WXR, the option in the dump) |
| Shortcodes | `[gallery]`, `[caption]` (with and without a link), `[embed]`, `[audio]`, `[video]`, self-closing `[acme_button /]`, escaped `[[gallery]]`, nested `[acme_tabs][acme_tab]`, enclosing `[unknown_widget]`, `[contact-form-7]`, `[acme_map]` |
| oEmbed lines | post `oembed-lines`: YouTube, youtu.be, Vimeo, Twitter and WordPress.tv URLs alone on a line (one padded with spaces), plus an inline URL that must stay a link |
| Dynamic blocks with empty saved HTML | page `archive-hub`: `latest-posts`, `archives`, `categories`, `calendar`, `tag-cloud`, `rss`, an empty paired `latest-comments`, and a reusable-block reference; post `dynamic-blocks` |
| Missing-plugin blocks | `acme/pricing-table` (with saved HTML) and `acme/newsletter-signup`, `acme/events-list` (void) |

There's more for later cards:
- a custom HTML block with a `<script>`
- `<!--more-->` and `<!--nextpage-->`
- a password-protected post
- comments: approved, a threaded reply, pending, spam (dump only) and a pingback
- Yoast and Rank Math meta
- a PDF attachment and an image without alt text

## Provenance

Generated by `generate.sh` on the images above. `users.json` records the WordPress and PHP versions of the run.
