//! On-demand image variants (E05-03).
//!
//! `GET /media/<sha256>/v/<width>.<ext>` returns the image resized to `width`
//! pixels in that format. The first request generates the file under
//! `uploads/variants/<sha[0..2]>/<sha>/`; every later request is a plain static
//! file serve with no database query. Variants are derived data: deleting
//! `variants/` loses nothing, and they are not backed up.
//!
//! Abuse limits:
//! - **Bounded set.** Only allow-listed widths ([`WIDTHS`]) below the original's
//!   width, plus the original width in the other formats, and only the formats
//!   in [`formats_for`]. Anything else is a 404, so a client can't make the
//!   server resize to arbitrary sizes. At most ~30 variants exist per image.
//! - **Bounded work.** Generation runs on the blocking pool, at most
//!   [`max_concurrent`] at a time. A request that can't get a slot within
//!   [`QUEUE_WAIT`] gets a 503 with `Retry-After`.
//! - **Once per variant.** Concurrent requests for the same variant wait for one
//!   generation (per-process lock). Across processes the write is atomic (temp
//!   file + rename), so the worst case is two identical generations.
//!
//! Privacy: the fast path serves whatever is on disk, so a file made private
//! must never have a variant there afterwards. Generation can start while the
//! file is public and finish after it was made private, so:
//! - generation holds the original's [`privacy_lock`] shared, and making a file
//!   private ([`revoke`]) takes it exclusively *after* the row is updated, then
//!   deletes the variants. A generation already running finishes first and its
//!   output is deleted; one that starts later sees the new row (below);
//! - after writing, a generation re-reads the row and, if the file is now
//!   private (or gone), deletes what it wrote and answers 404. This also covers
//!   a second process, which doesn't share the lock: the toggle's delete runs
//!   after its UPDATE, and the generator's re-check after its write, so one of
//!   the two always removes the file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;

use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
#[cfg(feature = "avif")]
use image::codecs::avif::AvifEncoder;
use image::{DynamicImage, ImageFormat, RgbImage, RgbaImage};
#[cfg(feature = "avif")]
use image::{ExtendedColorType, ImageEncoder};
use tokio::sync::Semaphore;

use super::{Cache, Media, ingest, serve_path};
use crate::state::AppState;

/// Widths a variant may have. Themes build `srcset` from these.
pub const WIDTHS: [u32; 9] = [320, 480, 640, 768, 960, 1280, 1600, 1920, 2560];

/// How long a request waits for a generation slot before a 503.
pub const QUEUE_WAIT: Duration = Duration::from_secs(10);

/// Variant encode settings.
const JPEG_QUALITY: u8 = 82;
const WEBP_QUALITY: f32 = 80.0;
/// libwebp method 2: about twice as fast as the default 4, slightly larger.
const WEBP_METHOD: i32 = 2;
#[cfg(feature = "avif")]
const AVIF_QUALITY: u8 = 60;
/// rav1e speed (1 slowest … 10 fastest). 10 keeps a 1280 px variant well
/// under a second without assembly; see docs/ops/media.md for timings.
#[cfg(feature = "avif")]
const AVIF_SPEED: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Avif,
    Webp,
    Jpeg,
    Png,
}

impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Format::Avif => "avif",
            Format::Webp => "webp",
            Format::Jpeg => "jpg",
            Format::Png => "png",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Format::Avif => "image/avif",
            Format::Webp => "image/webp",
            Format::Jpeg => "image/jpeg",
            Format::Png => "image/png",
        }
    }

    fn parse(ext: &str) -> Option<Self> {
        Some(match ext {
            "avif" => Format::Avif,
            "webp" => Format::Webp,
            "jpg" => Format::Jpeg,
            "png" => Format::Png,
            _ => return None,
        })
    }

    /// The format a stored original of `mime` is in, if variants can be made.
    pub fn native(mime: &str) -> Option<Self> {
        Some(match mime {
            "image/jpeg" => Format::Jpeg,
            "image/png" => Format::Png,
            "image/webp" => Format::Webp,
            _ => return None,
        })
    }
}

/// Variant formats for an original of `mime`, best first (the order of
/// `<source>` elements). Empty for GIF (animation), SVG and non-images.
pub fn formats_for(mime: &str) -> &'static [Format] {
    let all: &'static [Format] = match mime {
        "image/jpeg" => &[Format::Avif, Format::Webp, Format::Jpeg],
        "image/png" => &[Format::Avif, Format::Webp, Format::Png],
        "image/webp" => &[Format::Avif, Format::Webp],
        _ => &[],
    };
    if AVIF {
        all
    } else {
        all.strip_prefix(&[Format::Avif]).unwrap_or(all)
    }
}

/// Whether this build can encode AVIF: the `avif` cargo feature, off by default
/// because its encoder (rav1e) doesn't pass cargo-deny as configured. See
/// docs/ops/media.md.
pub const AVIF: bool = cfg!(feature = "avif");

/// Allow-listed widths offered for an image `width` pixels wide.
pub fn widths_below(width: u32) -> impl Iterator<Item = u32> {
    WIDTHS.into_iter().filter(move |w| *w < width)
}

/// Whether `(width, format)` is a variant `m` may have.
pub fn allowed(m: &Media, width: u32, format: Format) -> bool {
    let Some(orig) = m.width.and_then(|w| u32::try_from(w).ok()) else {
        return false;
    };
    if !formats_for(&m.mime).contains(&format) {
        return false;
    }
    // The original width in its own format is the original itself.
    (WIDTHS.contains(&width) && width < orig)
        || (width == orig && Format::native(&m.mime) != Some(format))
}

/// `/media/<sha>/v/<width>.<ext>`.
pub fn url(sha256: &str, width: u32, format: Format) -> String {
    format!("/media/{sha256}/v/{width}.{}", format.ext())
}

/// All variants of one original live in one directory, so they can be dropped
/// together (e.g. when the file is made private).
pub fn dir(uploads: &Path, sha256: &str) -> PathBuf {
    uploads.join("variants").join(&sha256[..2]).join(sha256)
}

pub fn path(uploads: &Path, sha256: &str, width: u32, format: Format) -> PathBuf {
    dir(uploads, sha256).join(format!("{width}.{}", format.ext()))
}

/// One `srcset` candidate list: every allowed width in `format`, then the
/// full-size image (the original itself when `format` is its own).
pub fn srcset(sha256: &str, mime: &str, width: u32, original_url: &str, format: Format) -> String {
    let mut parts: Vec<String> = widths_below(width)
        .map(|w| format!("{} {w}w", url(sha256, w, format)))
        .collect();
    if Format::native(mime) == Some(format) {
        parts.push(format!("{original_url} {width}w"));
    } else {
        parts.push(format!("{} {width}w", url(sha256, width, format)));
    }
    parts.join(", ")
}

/// Removes every variant of `sha256` (they regenerate on demand).
pub async fn remove_all(uploads: &Path, sha256: &str) -> std::io::Result<()> {
    match tokio::fs::remove_dir_all(dir(uploads, sha256)).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Generation slots: half the cores, at least one. AVIF encoding is itself
/// multi-threaded.
pub fn max_concurrent() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1))
}

static SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(max_concurrent()));
static GENERATED: AtomicU64 = AtomicU64::new(0);
static INFLIGHT: LazyLock<Mutex<HashMap<PathBuf, Weak<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Mutex::default);
static PRIVACY: LazyLock<Mutex<HashMap<PathBuf, Weak<tokio::sync::RwLock<()>>>>> =
    LazyLock::new(Mutex::default);

/// Variants generated by this process (tests and metrics).
pub fn generated() -> u64 {
    GENERATED.load(Ordering::Relaxed)
}

/// The live lock for `key` in `map`, creating it if needed; dropped entries
/// are pruned on the way.
fn shared_lock<T: Default>(map: &Mutex<HashMap<PathBuf, Weak<T>>>, key: &Path) -> Arc<T> {
    let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, w| w.strong_count() > 0);
    if let Some(lock) = map.get(key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(T::default());
    map.insert(key.to_path_buf(), Arc::downgrade(&lock));
    lock
}

/// The lock for one variant path.
fn key_lock(path: &Path) -> Arc<tokio::sync::Mutex<()>> {
    shared_lock(&INFLIGHT, path)
}

/// The lock between generating variants of `sha256` (shared) and making it
/// private (exclusive). See the module docs.
pub fn privacy_lock(uploads: &Path, sha256: &str) -> Arc<tokio::sync::RwLock<()>> {
    shared_lock(&PRIVACY, &dir(uploads, sha256))
}

/// Call after `sha256`'s row was made private: waits for generations in flight,
/// then deletes every variant, so none outlives the change.
pub async fn revoke(uploads: &Path, sha256: &str) -> std::io::Result<()> {
    let lock = privacy_lock(uploads, sha256);
    let _exclusive = lock.write().await;
    remove_all(uploads, sha256).await
}

/// `<width>.<ext>` → (width, format).
fn parse_file(file: &str) -> Option<(u32, Format)> {
    let (w, ext) = file.split_once('.')?;
    if w.is_empty() || w.len() > 5 || !w.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((w.parse().ok()?, Format::parse(ext)?))
}

/// `GET /media/{sha}/v/{file}`.
pub async fn serve(state: &AppState, sha: &str, file: &str, req: Request) -> Response {
    let (Some((width, format)), true) = (parse_file(file), super::valid_sha(sha)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let uploads = state.config.uploads_dir();
    let target = path(&uploads, sha, width, format);
    // Fast path: already generated. No database query.
    if !tokio::fs::try_exists(&target).await.unwrap_or(false) {
        let row = match super::find_by_sha(&state.pool, sha).await {
            Ok(Some(m)) if !m.private && allowed(&m, width, format) => m,
            Ok(_) => return StatusCode::NOT_FOUND.into_response(),
            Err(e) => return crate::ApiError::from(e).into_response(),
        };
        if let Err(res) = ensure(state, &row, width, format, &target).await {
            return *res;
        }
    }
    serve_path(target, format.mime(), req, Cache::Immutable).await
}

/// Generates `target` unless another request just did.
async fn ensure(
    state: &AppState,
    m: &Media,
    width: u32,
    format: Format,
    target: &Path,
) -> Result<(), Box<Response>> {
    let uploads = state.config.uploads_dir();
    let lock = key_lock(target);
    let _guard = lock.lock().await;
    let privacy = privacy_lock(&uploads, &m.sha256);
    let _shared = privacy.read().await;
    if tokio::fs::try_exists(target).await.unwrap_or(false) {
        return Ok(());
    }
    let Ok(Ok(_permit)) = tokio::time::timeout(QUEUE_WAIT, SLOTS.acquire()).await else {
        let mut res = (
            StatusCode::SERVICE_UNAVAILABLE,
            "Busy generating images; try again.",
        )
            .into_response();
        res.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
        return Err(Box::new(res));
    };
    let original = super::original_path(&uploads, &m.sha256, &m.mime);
    let incoming = uploads.join(".incoming");
    let (mime, path) = (m.mime.clone(), target.to_path_buf());
    let result = tokio::task::spawn_blocking(move || {
        let bytes = generate(&original, &mime, width, format)?;
        super::write_atomically_blocking(&incoming, &path, &bytes, false).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    if let Err(e) = result {
        tracing::error!(sha = %m.sha256, width, ext = format.ext(), error = %e, "variant generation failed");
        return Err(Box::new(crate::ApiError::internal(e).into_response()));
    }
    GENERATED.fetch_add(1, Ordering::Relaxed);
    // The row was read before the wait for the locks and the slot: if the file
    // was made private (or deleted) since, what was just written must go.
    match super::find_by_sha(&state.pool, &m.sha256).await {
        Ok(Some(now)) if !now.private => Ok(()),
        found => {
            if let Err(e) = tokio::fs::remove_file(target).await {
                tracing::error!(sha = %m.sha256, error = %e, "removing a variant of a private file failed");
            }
            Err(Box::new(match found {
                Err(e) => crate::ApiError::from(e).into_response(),
                Ok(_) => StatusCode::NOT_FOUND.into_response(),
            }))
        }
    }
}

/// Reads the original, resizes it to `width` and encodes it. Blocking.
pub fn generate(
    original: &Path,
    mime: &str,
    width: u32,
    format: Format,
) -> Result<Vec<u8>, String> {
    let data =
        std::fs::read(original).map_err(|e| format!("reading {}: {e}", original.display()))?;
    let source = match Format::native(mime) {
        Some(Format::Jpeg) => ImageFormat::Jpeg,
        Some(Format::Png) => ImageFormat::Png,
        Some(Format::Webp) => ImageFormat::WebP,
        _ => return Err(format!("no variants for {mime}")),
    };
    let decoded = ingest::decode(&data, source).map_err(|e| e.to_string())?;
    let image = resize(&decoded.image, width)?;
    encode(&image, format, decoded.icc)
}

/// Resizes to `width` (keeping the aspect ratio) with Lanczos3; alpha is
/// premultiplied during the resize so edges don't darken.
pub fn resize(img: &DynamicImage, width: u32) -> Result<DynamicImage, String> {
    let (w, h) = (img.width(), img.height());
    if width == w {
        return Ok(img.clone());
    }
    let height =
        ((u64::from(h) * u64::from(width) + u64::from(w) / 2) / u64::from(w)).max(1) as u32;
    let alpha = img.color().has_alpha();
    let (buf, pixel) = if alpha {
        (img.to_rgba8().into_raw(), PixelType::U8x4)
    } else {
        (img.to_rgb8().into_raw(), PixelType::U8x3)
    };
    let src = Image::from_vec_u8(w, h, buf, pixel).map_err(|e| e.to_string())?;
    let mut dst = Image::new(width, height, pixel);
    // For large downscales, super-sampling (a cheap pre-shrink to ~3× the
    // target, then Lanczos3) is several times faster and looks the same.
    let alg = if w > width.saturating_mul(4) {
        ResizeAlg::SuperSampling(FilterType::Lanczos3, 3)
    } else {
        ResizeAlg::Convolution(FilterType::Lanczos3)
    };
    let options = ResizeOptions::new().resize_alg(alg);
    Resizer::new()
        .resize(&src, &mut dst, &options)
        .map_err(|e| e.to_string())?;
    let raw = dst.into_vec();
    Ok(if alpha {
        DynamicImage::ImageRgba8(RgbaImage::from_raw(width, height, raw).ok_or("bad buffer")?)
    } else {
        DynamicImage::ImageRgb8(RgbImage::from_raw(width, height, raw).ok_or("bad buffer")?)
    })
}

fn encode(img: &DynamicImage, format: Format, icc: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    let e = |e: image::ImageError| e.to_string();
    match format {
        Format::Jpeg => ingest::encode_jpeg(img, icc, JPEG_QUALITY).map_err(e),
        Format::Png => ingest::encode_png(img, icc).map_err(e),
        Format::Webp => Ok(ingest::encode_webp(img, Some(WEBP_QUALITY), WEBP_METHOD)),
        #[cfg(not(feature = "avif"))]
        Format::Avif => Err("this build has no AVIF encoder (cargo feature `avif`)".into()),
        #[cfg(feature = "avif")]
        Format::Avif => {
            let mut out = Vec::new();
            let enc = AvifEncoder::new_with_speed_quality(&mut out, AVIF_SPEED, AVIF_QUALITY);
            let (w, h) = (img.width(), img.height());
            if img.color().has_alpha() {
                enc.write_image(img.to_rgba8().as_raw(), w, h, ExtendedColorType::Rgba8)
                    .map_err(e)?;
            } else {
                enc.write_image(img.to_rgb8().as_raw(), w, h, ExtendedColorType::Rgb8)
                    .map_err(e)?;
            }
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(mime: &str, width: i32) -> Media {
        Media {
            id: uuid::Uuid::nil(),
            sha256: "ab".repeat(32),
            filename: "x".into(),
            mime: mime.into(),
            bytes: 1,
            width: Some(width),
            height: Some(width / 2),
            alt: String::new(),
            caption: String::new(),
            title: String::new(),
            author_id: None,
            created_at: chrono::Utc::now(),
            private: false,
            focal_x: None,
            focal_y: None,
        }
    }

    #[test]
    fn only_allow_listed_variants_exist() {
        let m = media("image/jpeg", 1000);
        assert!(allowed(&m, 640, Format::Webp));
        assert!(allowed(&m, 960, Format::Jpeg));
        assert!(!allowed(&m, 1280, Format::Webp), "wider than the original");
        assert!(!allowed(&m, 641, Format::Webp), "not on the list");
        assert!(
            allowed(&m, 1000, Format::Webp),
            "full size in another format"
        );
        assert_eq!(allowed(&m, 640, Format::Avif), AVIF);
        assert!(!allowed(&m, 1000, Format::Jpeg), "that is the original");
        assert!(!allowed(&m, 640, Format::Png), "not a format for JPEG");
        assert!(!allowed(&media("image/gif", 1000), 640, Format::Webp));
    }

    #[test]
    fn file_names_parse_strictly() {
        assert_eq!(parse_file("640.webp"), Some((640, Format::Webp)));
        assert_eq!(parse_file("640.WEBP"), None);
        assert_eq!(parse_file("+640.webp"), None);
        assert_eq!(parse_file("640.webp.php"), None);
        assert_eq!(parse_file("999999.jpg"), None);
    }

    #[test]
    fn srcset_ends_with_the_full_size() {
        let s = srcset("ab", "image/jpeg", 700, "/media/ab/x.jpg", Format::Jpeg);
        assert_eq!(
            s,
            "/media/ab/v/320.jpg 320w, /media/ab/v/480.jpg 480w, /media/ab/v/640.jpg 640w, /media/ab/x.jpg 700w"
        );
        let s = srcset("ab", "image/jpeg", 400, "/media/ab/x.jpg", Format::Webp);
        assert_eq!(s, "/media/ab/v/320.webp 320w, /media/ab/v/400.webp 400w");
    }

    /// E05-03 perf check: a variant of a 4000 px JPEG in ≤ 500 ms. Run in
    /// release: `cargo test --release -p cms-core --lib variant_perf -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing; run in release"]
    fn variant_perf_4000px_jpeg() {
        let img = RgbImage::from_fn(4000, 3000, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x ^ y) % 239) as u8])
        });
        let jpeg = ingest::encode_jpeg(&DynamicImage::ImageRgb8(img), None, 88).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.jpg");
        std::fs::write(&src, &jpeg).unwrap();
        let t = std::time::Instant::now();
        let decoded = ingest::decode(&jpeg, ImageFormat::Jpeg).unwrap();
        println!("decode 4000×3000: {} ms", t.elapsed().as_millis());
        let t = std::time::Instant::now();
        let small = resize(&decoded.image, 1280).unwrap();
        println!("resize to 1280: {} ms", t.elapsed().as_millis());
        for format in [Format::Jpeg, Format::Webp, Format::Avif] {
            if format == Format::Avif && !AVIF {
                continue;
            }
            let t = std::time::Instant::now();
            encode(&small, format, None).unwrap();
            println!(
                "encode 1280 {}: {} ms",
                format.ext(),
                t.elapsed().as_millis()
            );
        }
        for (width, format) in [
            (1280, Format::Jpeg),
            (1280, Format::Webp),
            (1280, Format::Avif),
            (640, Format::Avif),
            (1920, Format::Webp),
        ] {
            if format == Format::Avif && !AVIF {
                continue;
            }
            let t = std::time::Instant::now();
            let out = generate(&src, "image/jpeg", width, format).unwrap();
            println!(
                "{width} px {:>4}: {:>5} ms, {} KB",
                format.ext(),
                t.elapsed().as_millis(),
                out.len() / 1024
            );
        }
    }

    #[test]
    fn resize_keeps_the_aspect_ratio() {
        let img =
            DynamicImage::ImageRgb8(RgbImage::from_pixel(400, 300, image::Rgb([200, 10, 10])));
        let out = resize(&img, 320).unwrap();
        assert_eq!((out.width(), out.height()), (320, 240));
        let px = out.to_rgb8().get_pixel(10, 10).0;
        assert!(px[0] > 190 && px[1] < 20, "{px:?}");
    }
}
