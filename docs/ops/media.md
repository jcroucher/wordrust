# Media

How uploads are checked, cleaned, stored, resized and served (E05, M1). Storage and crash safety are in [`persistence.md`](persistence.md#44-atomic-uploads-and-the-integrity-job). Code: `crates/cms-core/src/media/`.

Evidence tags: **[V]** verified by a test or measurement, **[I]** inference or proposed default.

## 1. Upload pipeline

`POST /api/v1/media` (multipart: `file`, optional `alt`, `caption`, `title`, `private`).

1. **Size.** At most **64 MB** (`media::MAX_BYTES`, the card's default). A larger body gets **413** `too_large` [V].
2. **Dedupe on the raw bytes.** The upload's sha256 is looked up as `source_sha256` (or `sha256`). A repeat upload returns the existing row with 200 and stores nothing [V]. The existing row keeps its own `private` flag: a **private upload of bytes that are already stored publicly comes back public**, and the response says so with `already_public: true` and a `warning`, which the admin upload form shows [V]. Two identical uploads racing each other: only the one whose `INSERT … ON CONFLICT DO NOTHING RETURNING` returned a row gets 201 and owns the row; the other gets the existing row with 200 [V].
3. **Sniff by content**, never by name or `Content-Type` (`infer`, plus an SVG check). A `.php` renamed `.jpg` gets **415** [V]. A file that claims an image type but doesn't decode gets **422** `invalid_file` [V].
4. **Clean** (`media::ingest`, on the blocking pool, at most one job per core):

| Type | What is stored |
|---|---|
| JPEG | Decoded and re-encoded (quality 88). EXIF (GPS, camera serial, …), XMP, IPTC, comments and trailing bytes are dropped. The EXIF orientation is applied to the pixels first. The ICC profile is kept [V]. |
| PNG | Re-encoded with only `IHDR`/`IDAT`/`IEND` (+ `iCCP`). Text chunks and trailers dropped [V]. |
| WebP (still) | Decoded, orientation applied, re-encoded by libwebp: lossless if the source was VP8L, else quality 90 [V]. |
| WebP (animated) | Rebuilt from `VP8X`/`ANIM`/`ANMF` only, metadata flags cleared, after every frame decodes. Inside each `ANMF` frame only the 16-byte frame header and the `ALPH`, `VP8 ` and `VP8L` sub-chunks are kept; anything else is dropped, and a malformed frame is refused (422) [V: unit test on a constructed RIFF buffer]. |
| GIF | Re-encoded losslessly from its palette indices: same frames, delays, loop count. Comments, application blocks and trailers dropped [V]. |
| SVG | Allow-list rebuild (§4) [V]. |
| AVIF | **Refused (415).** Decoding AVIF needs dav1d (C); without a pure-Rust decoder the file can't be cleaned. |
| PDF, MP4, WebM, MP3 | Stored **as uploaded, metadata included** (PDF author/XMP, MP4/MP3 tags, possibly GPS from phones). Only images are cleaned. Served with `nosniff` and their sniffed type. |

   Decoder limits: 16 384 px per side, 50 MP, 512 MB of decoder allocation, 2 000 frames / 256 MB of frame data for animations.
5. **Store** the cleaned bytes content-addressed under `uploads/originals/<sha[0..2]>/<sha>.<ext>`: temp file in `.incoming/`, fsync, rename, fsync the directory, **then** insert the row.
6. The display filename gets the stored type's extension (`avatar.php.png` holding a JPEG becomes `avatar.php.jpg`).

**Originals policy (E05-02).** By default only the cleaned file is kept. Setting `media.keep_unmodified = true` (the `settings` table) also keeps the bytes exactly as uploaded under `uploads/sources/<sha[0..2]>/<source_sha>.<ext>` (0700). These are never served, and they are backed up with uploads.

## 2. Variants and `srcset` (E05-03)

`GET /media/<sha256>/v/<width>.<ext>`, generated on the first request and served as a static file afterwards.

- **Where:** `uploads/variants/<sha[0..2]>/<sha>/<width>.<ext>`. Derived data: safe to delete (they regenerate) [V], not backed up.
- **Fast path:** if the file exists it is served straight from disk with `Cache-Control: public, max-age=31536000, immutable`. No database query.
- **Allow-list (no resize DoS):**
  - widths `320, 480, 640, 768, 960, 1280, 1600, 1920, 2560` below the original's width;
  - plus the original width in the *other* formats;
  - formats: JPEG → `webp`, `jpg`; PNG → `webp`, `png`; WebP → `webp`; (+ `avif` first when built with the `avif` feature). GIF and SVG get no variants.
  - Anything else is 404, so there are at most ~20 variants per image [V].
- **Bounded work:** generation runs on the blocking pool with at most `cores / 2` at once. A request that waits more than 10 s for a slot gets **503** with `Retry-After: 5`. Concurrent requests for one variant wait for a single generation (per-process lock) [V: 12 parallel requests → 1 generation]. Writes are temp file + fsync + rename, so two processes can't serve a half-written file.
- **Private files** never get variants. Making a file private deletes its variants directory.
- **Generation vs. making a file private.** The fast path serves whatever is on disk, and a generation can start while a file is public and finish after it was made private. Two guards, so no variant outlives the change [V: deterministic test that parks a generator after its row check, makes the row private, then releases it]:
  1. Generation holds a per-original lock shared (`variants::privacy_lock`); making a file private takes it exclusively **after** the row update, then deletes the variants (`variants::revoke`). A generation already running finishes first and its file is deleted.
  2. After writing, a generation re-reads the row. If the file is now private (or gone), it deletes what it wrote and answers 404. This also covers a second app process, which doesn't share the lock: the toggle deletes after its UPDATE and the generator re-checks after its write, so one of them always removes the file.

  Remaining window [I]: a crash after the row is made private but before the delete (or between a generator's write and its re-check) can leave variants on disk, served by the fast path. Fix by toggling the file public and private again, or clearing `variants/`. Not swept by the integrity job yet.
- **Encoders:** Lanczos3 resize (`fast_image_resize`; super-sampling when shrinking more than 4×), JPEG q82, WebP q80 (libwebp method 2), PNG.

**Perf check (card: ≤ 500 ms for a variant of a 4000 px JPEG)** [V]: `cargo test --release -p cms-core --lib variant_perf -- --ignored --nocapture`. Measured on an Apple-silicon dev machine **under heavy parallel load** (load average ~240), with a worst-case synthetic 4000×3000 image (decode + resize + encode):

| Variant | Time | Size |
|---|---|---|
| 1280 px JPEG | 197–237 ms | 450 KB |
| 1280 px WebP | 186–276 ms | 171 KB |
| 1920 px WebP | 192–417 ms | 291 KB |
| 1280 px AVIF (`avif` feature) | 314–558 ms | 195 KB |
| 640 px AVIF (`avif` feature) | 172–219 ms | 69 KB |

On an idle machine: decode 45 ms, resize 38 ms, encode JPEG 17 ms / WebP 77 ms / AVIF 253 ms. Not yet measured on the §7 reference box [I].

### The `picture()` template function

```jinja
{{ picture(page.featured_image, sizes="(min-width: 48rem) 45rem, calc(100vw - 3rem)", loading="eager", fetchpriority="high") }}
```

Emits `<picture>` with a `<source>` per extra format and an `<img>` whose `srcset` lists the allowed widths in the original's format, ending with the original at full width. `width`/`height` are always set (no layout shift). The focal point becomes `object-position`. Keyword arguments: `sizes` (default `100vw`), `alt` (default: the library's alt text), `class`, `loading` (`lazy`/`eager`), `fetchpriority`. GIF/SVG get a plain `<img>`. The default theme uses it for featured images (`sections/article-header.jinja`). Images inside rich text don't use variants yet [I: follow-up].

### AVIF: built, but off by default

`ravif`/`rav1e` work in pure Rust without assembly (timings above). They are behind cms-core's **`avif` cargo feature, off by default**, because rav1e fails `cargo deny check` as configured:

- `paste` 1.0.15 is unmaintained (RUSTSEC-2024-0436; a proc-macro with no known vulnerability, no fixed version);
- `libfuzzer-sys` (NCSA licence, not on the allow-list) is a `cfg(fuzzing)` dependency that is never built.

Turning it on needs an explicit `deny.toml` exception for both, which is a supply-chain decision for an ADR. With the feature on, `<source type="image/avif">` comes first and `.avif` variants are allowed.

### WebP needs a C compiler

Lossy WebP encoding uses libwebp (`webp` → `libwebp-sys`, BSD-3-Clause, compiled with `cc`). The build already needs a C toolchain for vendored libgit2, so this adds no new build requirement. libwebp is only used to **encode** pixels we decoded ourselves; untrusted WebP files are **decoded** by the pure-Rust `image-webp`.

## 3. Private media (E05-05)

- Set with the `private` upload field or `PATCH /api/v1/media/{id}` `{"private": true}` (audited as `media.make_private`/`media.make_public`).
- The public path `/media/<sha>/<name>` and variants return **404** for a private file [V]. It never appears on public pages; the theme skips a private featured image [V].
- **Signed in:** `GET /api/v1/media/{id}/file` for the uploader, editors and admins (the same rule as editing it). Others get 404. Responses are `Cache-Control: private, no-store` and `X-Robots-Tag: noindex`.
- **Signed URL:** `POST /api/v1/media/{id}/signed-url` `{"ttl_seconds"?}` (default 15 min, max 24 h) returns `/media/private/{id}?expires=…&sig=…`. HMAC-SHA256 with `data/secrets/media.key` (created on first use, 0600). Expired, tampered or missing signatures get **403** [V].
- **Making a public file private does not recall copies already out there.** Public originals and variants are served `public, max-age=31536000, immutable`, so browsers, CDNs and proxies that fetched them may keep serving them for up to a year, and anyone who saved the URL from a cache keeps it. Making the file private only stops *this server* serving it (and deletes its variants). If the content must not be seen, also purge the URL from your CDN; a cached copy elsewhere can't be revoked. The admin shows this warning when "Private" is ticked on a file that is public.
- **Sitemap:** there is no sitemap yet. When one is added it must list only `private = false` media [I].

## 4. SVG sanitising (E05-06)

An allow-list rebuild with `quick-xml` (`media::svg`):

- Kept: drawing, text, gradient, pattern, marker, mask, clip and filter elements, `<style>`, `<image>`, `<use>`. `<a>` is unwrapped. Everything else is dropped **with its contents**: `script`, `foreignObject`, `animate`/`set`/`animate*`, `feImage`, `handler`, `iframe`, metadata, foreign namespaces.
- Attributes: an allow-list. Never `on*`. `href`/`xlink:href` only as `#fragment` (or a raster `data:image/png|jpeg|gif|webp;base64` on `<image>`). Values containing `javascript:`, `vbscript:`, `data:` or a non-fragment `url(…)` are dropped.
- CSS (`<style>` text and `style=""`): dropped if it has `@import`, `@font-face`, a non-fragment `url(…)`, `image-set(…)` (incl. `-webkit-`), `src(…)`, `expression(`, `behavior`, `-moz-binding`, escapes or `<`. Attribute values with `image-set(`/`src(` are dropped too.
- A `<style>` keeps only its text. Any element inside it, **a nested `<style>` included**, is dropped with its contents, and all the text of the outer `<style>` is checked as one sheet when it closes. (Before this fix, a nested `<style>` replaced the buffer and text after it went to the output unchecked, so `@import` and external `url()` survived.)
- DOCTYPEs, processing instructions (`<?xml-stylesheet?>`) and comments are dropped. Custom entities are refused, so XXE and entity expansion fail (422).
- Limits: 5 MB, depth 256, 200 000 elements.
- Served with `Content-Security-Policy: default-src 'none'; img-src data:; style-src 'unsafe-inline'; sandbox` and `nosniff` [V].
- Tests: a 48-vector OWASP-style corpus (incl. nested-`<style>` and `image-set`/`src` variants), entity attacks, 3 000 random splices of hostile fragments (no banned construct survives; the output is idempotent) [V].

## 5. Focal point and alt text (E05-04)

- `PATCH /api/v1/media/{id}` `{"focal": {"x": 0–1, "y": 0–1}}` or `null` to clear. Shown as `focal` in the API and as `object-position` by `picture()`.
- The admin flags missing alt text: a "No alt text" badge in the library grid, a warning linked to the alt field (`aria-describedby`), a warning on an image node in the rich-text editor, and on a featured image in the edit form. Empty alt is still allowed (decorative images).
- The library sets the focal point by clicking the preview or with two number inputs (keyboard).

## 6. Integrity job (E09d-05)

`core.media.integrity`, nightly at 03:17 UTC through the job queue, or on demand by an admin (`POST /api/v1/media/integrity`; `GET` returns the latest report). It:

- lists **missing** files (a row whose original isn't on disk: restore from backup);
- lists **orphans** (files under `originals/` or `sources/` with no row; expected after a crash between the file write and the row insert, or while an upload is in flight);
- deletes temp files in `uploads/.incoming/` older than 24 h. It never deletes uploads.

Reports go to `media_integrity_reports` (lists capped at 1 000 entries; counts exact) and the log (error on missing, warning on orphans). Fault-injection test: a DB trigger makes the row insert fail after the file is written. The upload fails with 500, no row exists, the report lists the orphan, and a retry adopts the file [V].

## 7. Routes

| Route | Auth | Notes |
|---|---|---|
| `POST /api/v1/media` | session + CSRF | upload |
| `GET /api/v1/media`, `GET/PATCH /api/v1/media/{id}` | session | list, read, update (alt, caption, title, focal, private) |
| `GET /api/v1/media/{id}/file` | session | the file, private ones included |
| `POST /api/v1/media/{id}/signed-url` | session + CSRF | signed private URL |
| `GET/POST /api/v1/media/integrity` | admin | latest report / run now |
| `GET /media/{sha}/{name}` | public | original (404 if private) |
| `GET /media/{sha}/v/{width}.{ext}` | public | variant |
| `GET /media/private/{id}?expires&sig` | signature | private file |
