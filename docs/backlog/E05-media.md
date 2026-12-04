# E05 Media

- **Goal.** A media library with safe uploads: re-encoding strips EXIF, on-demand variants with srcset, alt text, private media, and SVG sanitising.
- **Milestone.** M1.
- **Dependencies.**
  - E03 (the `media` table)
  - E09d-05 (atomic upload write and integrity job)
  - E07 (admin UI)
- **Effort.** 1–2 wk (PLAN §16). Task sum 7.5–8 d (≈ 1.5–1.6 wk).

---

### E05-01 Upload endpoint with sniffing and limits
**Description:** Multipart upload. Content-type sniffing (magic bytes), size limit, allow-listed types. Atomic write via E09d-05. Content-addressed original under `data/uploads/originals/`. Dedupe by hash.
**Acceptance criteria:**
- A `.php` renamed `.jpg` is rejected.
- Uploading the same file twice gives 1 stored original.
- An over-limit upload gets a 413.
**Test plan:** Integration tests with a fixture set (polyglot files [I]).
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** Default max upload is 64 MB [I].
**Status:** done 2026-10-14. Limit raised from 25 to 64 MB; an over-limit multipart body is a 413 (it was a 400). Polyglot fixtures (JPEG/GIF with PHP or script appended, JPEG header + PHP, HTML as `.svg`) in `crates/cms-core/tests/media.rs` and `media::ingest` unit tests. See [ops/media.md §1](../ops/media.md#1-upload-pipeline).

### E05-02 Re-encode on ingest (strip EXIF/metadata)
**Description:** Raster images are decoded and re-encoded with the `image` crate, dropping EXIF, GPS and other metadata. The orientation is applied first.
**Acceptance criteria:**
- A fixture with GPS EXIF has no EXIF in the stored derivative.
- Orientation is preserved visually.
**Test plan:** Unit test inspecting the output with an EXIF reader.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** Whether the original is stored unmodified or only re-encoded is a setting [I]. The default is re-encoded only.
**Status:** done 2026-10-14 (`media::ingest`). JPEG/PNG/still WebP are re-encoded with orientation applied; GIF is re-encoded losslessly; animated WebP keeps image chunks only. AVIF uploads are refused (no pure-Rust decoder). Setting `media.keep_unmodified` keeps the raw upload in `uploads/sources/`. The EXIF test parses the output with the `image` crate's EXIF reader rather than a separate EXIF crate. Security review fix 2026-10-16: animated WebP `ANMF` frames now keep only `ALPH`/`VP8 `/`VP8L` sub-chunks (unit test). Known gaps: PDF, MP4, WebM and MP3 are stored as uploaded **with their metadata** (only images are cleaned). Known risk: ingest holds the whole upload (64 MB) plus decoded frames in memory per slot (one per core); there is no global memory budget yet.

### E05-03 On-demand variants, AVIF/WebP, srcset
**Description:** Generate variants (width presets from theme tokens/breakpoints) on first request, using `fast_image_resize`, `ravif` and `webp`. Cache them under `data/uploads/variants/`. A template helper emits `srcset`/`sizes`.
**Acceptance criteria:**
- The first request generates the variant; later requests serve from disk.
- Deleting `variants/` loses nothing (they regenerate).
- `srcset` is present in the theme output.
**Test plan:** Integration test. A perf check that a variant generates in ≤ 500 ms for a 4000 px JPEG [I].
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** Variant generation is rate-limited to prevent abuse [I].
**Status:** done 2026-10-14 for WebP + the original's format (`media::variants`, `picture()` in cms-theme, default theme featured images). Abuse is bounded by an allow-list of widths and formats plus a generation semaphore (503 when saturated). AVIF works (ravif) but is behind the off-by-default `avif` feature because rav1e fails cargo-deny (unmaintained `paste`, NCSA `libfuzzer-sys`); enabling it needs a deny.toml exception (ADR). Perf: JPEG/WebP variants of a 4000 px JPEG take 190–420 ms under load [V]. Rich-text images don't use variants yet.

### E05-04 Alt text, captions, media fields
**Description:** Media metadata: alt, caption, title, focal point [I]. A `media` field type in schemas. Admin library grid + picker.
**Acceptance criteria:**
- An image inserted without alt shows an a11y warning in the editor.
- The alt text renders in the theme output.
**Test plan:** e2e `media/library.spec`. An axe check.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** AI alt-text suggestion is out of scope [I].
**Status:** done 2026-10-14. Focal point (`focal_x`/`focal_y`, API `focal`, `object-position` in `picture()`). Missing-alt warnings in the library grid and details, on editor image nodes, and on featured images. axe checks in admin vitest and `e2e/tests/media/library.spec.ts`. Gallery images inside the editor don't show the warning yet.

### E05-05 Private media
**Description:** A private flag. Files are served via an authenticated, permission-checked handler with signed short-lived URLs. Never via the public static path.
**Acceptance criteria:**
- The anonymous direct path gets a 403/404.
- A signed URL works until expiry.
- Private files are excluded from the sitemap.
**Test plan:** Integration tests.
**Priority:** P1 · **Effort:** 1 d
**Assumptions:** —
**Status:** done 2026-10-14; sitemap criterion 2026-10-16: sitemaps and feeds list no media URLs, and a private file used as a published article's featured image appears in neither (`crates/cms-core/tests/media.rs` `private_media_is_left_out_of_the_sitemap_and_feeds`). If image sitemaps are added, they must filter `media.private`. Public paths and variants 404; session access via `/api/v1/media/{id}/file`; HMAC signed URLs (`/media/private/{id}`) that expire. Security review fixes 2026-10-16: (1) a variant generated across the privacy toggle is deleted, not served (per-original lock shared with the toggle + post-write row re-check; deterministic test); (2) concurrent identical uploads: only the real inserter gets `created` (RETURNING), so the loser isn't treated as the row's owner; (3) a private upload of bytes already stored publicly returns `already_public: true` + `warning`, shown in the admin; (4) making a public file private can't recall cached copies (served immutable for a year): documented in ops/media.md §3 and warned in the admin when ticking "Private".

### E05-06 SVG sanitising
**Description:** Sanitise SVG on upload: strip scripts, event handlers, `foreignObject` and external refs. Serve with `Content-Security-Policy: sandbox`.
**Acceptance criteria:** An OWASP SVG XSS fixture set is fully neutralised.
**Test plan:** A unit-test fixture corpus.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** An allow-list sanitiser built on html5ever/ammonia-style rules [I].
**Status:** done 2026-10-14 (`media::svg`, built on quick-xml instead: SVG is XML). A 31-vector OWASP-style corpus plus 3 000 random hostile splices; served with a `sandbox` CSP and `nosniff`. Security review fix 2026-10-16: a nested `<style>` smuggled CSS past the filter (text after the inner one closed went out unchecked); elements inside `<style>` are now dropped and the whole sheet is checked once. `image-set(`/`src(` are refused like external `url(`. Corpus now 48 vectors.
