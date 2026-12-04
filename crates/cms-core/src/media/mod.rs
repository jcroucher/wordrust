//! Media storage: content-addressed originals under `<data>/uploads/originals`,
//! written atomically (temp file, fsync, rename), with one `media` row per file.
//!
//! - [`ingest`]: sniffing, re-encoding (metadata stripped) and the type allow-list.
//! - [`svg`]: the SVG sanitiser.
//! - [`variants`]: on-demand resized variants and `srcset`.
//! - [`integrity`]: the nightly rows-vs-files reconciliation.
//!
//! Private media (E05-05) is never served on the public `/media/` path: only to
//! a signed-in user who may see it (`/api/v1/media/{id}/file`) or through a
//! signed, short-lived URL (`/media/private/{id}?expires=…&sig=…`).
//!
//! See `docs/ops/media.md`.

pub mod ingest;
pub mod integrity;
pub mod svg;
pub mod variants;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use hmac::{KeyInit, Mac};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::sync::Semaphore;
use tower::ServiceExt;
use tower_http::services::ServeFile;
use uuid::Uuid;

use crate::audit;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Largest upload, in bytes (E05-01: 64 MB). Images are further limited by
/// [`ingest::MAX_PIXELS`], SVGs by [`svg::MAX_BYTES`].
pub const MAX_BYTES: usize = 64 * 1024 * 1024;

/// Setting: also keep the bytes exactly as uploaded (EXIF and all) under
/// `uploads/sources/`, never served. Off by default (E05-02).
pub const KEEP_UNMODIFIED_SETTING: &str = "media.keep_unmodified";

/// CSP for served SVGs: no scripts, no network, no plugins, even when opened
/// directly (E05-06).
pub const SVG_CSP: &str = "default-src 'none'; img-src data:; style-src 'unsafe-inline'; sandbox";

/// Signed private URLs: default and longest lifetime.
pub const SIGNED_URL_TTL: i64 = 15 * 60;
pub const SIGNED_URL_MAX_TTL: i64 = 24 * 3600;

/// The columns of [`Media`], for `SELECT`s and `RETURNING`.
macro_rules! columns {
    () => {
        "id, sha256, filename, mime, bytes, width, height, alt, caption, title, author_id, created_at, private, focal_x, focal_y"
    };
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Media {
    pub id: Uuid,
    pub sha256: String,
    pub filename: String,
    pub mime: String,
    pub bytes: i64,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub alt: String,
    pub caption: String,
    pub title: String,
    pub author_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub private: bool,
    #[serde(skip)]
    pub focal_x: Option<f32>,
    #[serde(skip)]
    pub focal_y: Option<f32>,
}

impl Media {
    /// Site-relative URL, e.g. `/media/ab12…/photo.jpg`. Private files have no
    /// public URL; this is then the signed-in API path.
    pub fn path(&self) -> String {
        if self.private {
            format!("/api/v1/media/{}/file", self.id)
        } else {
            self.public_path()
        }
    }

    /// The public path, whether or not the file is private.
    pub fn public_path(&self) -> String {
        format!("/media/{}/{}", self.sha256, self.filename)
    }

    /// The focal point as `(x, y)` fractions, when set.
    /// Rounded to 4 decimals: the column is `real`, and 0.3 shouldn't come back
    /// as 0.30000001192092896.
    pub fn focal(&self) -> Option<(f64, f64)> {
        let round = |v: f32| (f64::from(v) * 10_000.0).round() / 10_000.0;
        self.focal_x
            .zip(self.focal_y)
            .map(|(x, y)| (round(x), round(y)))
    }

    /// The API shape: the row plus `path`, absolute `url` and `focal`.
    pub fn to_api(&self, base: &str) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        v["path"] = self.path().into();
        v["url"] = format!("{base}{}", self.path()).into();
        v["focal"] = match self.focal() {
            Some((x, y)) => serde_json::json!({ "x": x, "y": y }),
            None => serde_json::Value::Null,
        };
        v
    }
}

/// Where an original lives: `originals/<sha[0..2]>/<sha>.<ext>`.
pub fn original_path(uploads: &Path, sha256: &str, mime: &str) -> PathBuf {
    let ext = extension(mime);
    uploads
        .join("originals")
        .join(&sha256[..2])
        .join(format!("{sha256}.{ext}"))
}

/// Where a kept unmodified upload lives: `sources/<sha[0..2]>/<sha>.<ext>`.
pub fn source_path(uploads: &Path, source_sha256: &str, mime: &str) -> PathBuf {
    uploads
        .join("sources")
        .join(&source_sha256[..2])
        .join(format!("{source_sha256}.{}", extension(mime)))
}

pub(crate) fn extension(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/svg+xml" => "svg",
        "application/pdf" => "pdf",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "audio/mpeg" => "mp3",
        _ => "bin",
    }
}

pub(crate) fn valid_sha(sha: &str) -> bool {
    sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A safe display filename: the base name with anything unusual replaced by `-`.
pub fn clean_filename(name: &str, mime: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let mut out: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    out = out.trim_matches(['.', '-']).to_string();
    out.truncate(100);
    if out.is_empty() {
        out = format!("file.{}", extension(mime));
    }
    out
}

/// Upload processing slots (re-encoding is CPU-bound).
static INGEST_SLOTS: LazyLock<Semaphore> =
    LazyLock::new(|| Semaphore::new(std::thread::available_parallelism().map_or(1, |n| n.get())));

/// Stores a public file and returns its row; `false` when an identical file
/// already existed.
pub async fn store(
    state: &AppState,
    data: &[u8],
    filename: &str,
    author: Option<Uuid>,
) -> ApiResult<(Media, bool)> {
    store_with(state, data, filename, author, false).await
}

/// Like [`store`], choosing whether a new file is private. An existing
/// identical file keeps its own flag (so a "private" upload of bytes already
/// stored publicly comes back public; the upload API flags that as
/// `already_public`).
pub async fn store_with(
    state: &AppState,
    data: &[u8],
    filename: &str,
    author: Option<Uuid>,
    private: bool,
) -> ApiResult<(Media, bool)> {
    if data.len() > MAX_BYTES {
        return Err(too_large());
    }
    let source_sha = hex::encode(Sha256::digest(data));
    if let Some(existing) = find_by_source(&state.pool, &source_sha).await? {
        return Ok((existing, false));
    }
    let processed = {
        let _slot = INGEST_SLOTS.acquire().await.map_err(ApiError::internal)?;
        let owned = data.to_vec();
        tokio::task::spawn_blocking(move || ingest::process(&owned))
            .await
            .map_err(ApiError::internal)?
    };
    let processed = processed.map_err(|e| match e {
        ingest::Rejected::Unsupported(m) => {
            ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_type", m)
        }
        ingest::Rejected::Invalid(m) => {
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_file", m)
        }
    })?;
    let mime = processed.mime;
    let sha = hex::encode(Sha256::digest(&processed.bytes));
    if let Some(existing) = find_by_sha(&state.pool, &sha).await? {
        return Ok((existing, false));
    }
    let uploads = state.config.uploads_dir();
    let incoming = uploads.join(".incoming");
    write_atomically(
        &incoming,
        &original_path(&uploads, &sha, mime),
        &processed.bytes,
    )
    .await
    .map_err(ApiError::internal)?;
    let keep = crate::settings::get(&state.pool, KEEP_UNMODIFIED_SETTING)
        .await?
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if keep && source_sha != sha {
        write_atomically(&incoming, &source_path(&uploads, &source_sha, mime), data)
            .await
            .map_err(ApiError::internal)?;
    }
    let dim = |v: Option<u32>| v.and_then(|n| i32::try_from(n).ok());
    let name = clean_filename(filename, mime);
    let name = with_extension(&name, mime);
    // Two identical uploads can race to here; only the one whose row went in
    // made the file (and owns it). The other gets the existing row, `false`.
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO media (id, sha256, filename, mime, bytes, width, height, author_id, source_sha256, private)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) ON CONFLICT (sha256) DO NOTHING RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(&sha)
    .bind(&name)
    .bind(mime)
    .bind(i64::try_from(processed.bytes.len()).unwrap_or(i64::MAX))
    .bind(dim(processed.width))
    .bind(dim(processed.height))
    .bind(author)
    .bind(&source_sha)
    .bind(private)
    .fetch_optional(&state.pool)
    .await?;
    let media = find_by_sha(&state.pool, &sha)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if inserted != Some(media.id) {
        return Ok((media, false));
    }
    audit::record(
        &state.pool,
        author,
        "media.upload",
        Some(&format!("media/{}", media.id)),
        serde_json::json!({ "bytes": media.bytes, "mime": media.mime, "private": media.private }),
    )
    .await?;
    Ok((media, true))
}

fn too_large() -> ApiError {
    ApiError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "too_large",
        format!("Files can be at most {} MB.", MAX_BYTES / 1024 / 1024),
    )
}

/// The 413 for a multipart body that ran past the limit.
pub fn too_large_error() -> ApiError {
    too_large()
}

/// A display name whose extension matches what is stored (a `.png` upload
/// that was really a JPEG is named `.jpg`; the name is cosmetic, but browsers
/// use it when saving).
fn with_extension(name: &str, mime: &str) -> String {
    let ext = extension(mime);
    let stem = match name.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() => {
            let same =
                e.eq_ignore_ascii_case(ext) || (ext == "jpg" && e.eq_ignore_ascii_case("jpeg"));
            if same {
                return name.to_string();
            }
            stem
        }
        _ => name,
    };
    format!("{stem}.{ext}")
}

/// Writes `data` to a temp file in `incoming`, fsyncs it, renames it into place and
/// fsyncs the directory, so a crash never leaves a half-written original.
async fn write_atomically(incoming: &Path, target: &Path, data: &[u8]) -> std::io::Result<()> {
    let incoming = incoming.to_path_buf();
    let target = target.to_path_buf();
    let data = data.to_vec();
    tokio::task::spawn_blocking(move || write_atomically_blocking(&incoming, &target, &data, true))
        .await
        .map_err(std::io::Error::other)?
}

/// The blocking half of [`write_atomically`]. `sync_dir` also fsyncs the target
/// directory (needed for originals; variants are regenerable).
pub(crate) fn write_atomically_blocking(
    incoming: &Path,
    target: &Path,
    data: &[u8],
    sync_dir: bool,
) -> std::io::Result<()> {
    std::fs::create_dir_all(incoming)?;
    let dir = target.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let tmp = incoming.join(Uuid::now_v7().to_string());
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, target)?;
        if sync_dir {
            std::fs::File::open(dir)?.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub async fn find_by_sha(pool: &PgPool, sha: &str) -> sqlx::Result<Option<Media>> {
    sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM media WHERE sha256 = $1"
    ))
    .bind(sha)
    .fetch_optional(pool)
    .await
}

/// The row for an upload of these exact bytes (before or after re-encoding).
async fn find_by_source(pool: &PgPool, sha: &str) -> sqlx::Result<Option<Media>> {
    sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM media WHERE source_sha256 = $1 OR sha256 = $1 ORDER BY created_at LIMIT 1"
    ))
    .bind(sha)
    .fetch_optional(pool)
    .await
}

pub async fn find(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Media>> {
    crate::cache::tag(format!("media:{id}"));
    sqlx::query_as(concat!("SELECT ", columns!(), " FROM media WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Newest first, keyset-paginated on (created_at, id).
/// Who is listing media: private rows are visible to their uploader, and to
/// everyone when `all` is set (editors and admins, the same rule as editing).
#[derive(Debug, Clone, Copy)]
pub struct Viewer {
    pub id: Uuid,
    pub all: bool,
}

/// Newest first, keyset-paginated on (created_at, id). Private rows the viewer
/// may not see are filtered in SQL, so pages stay full.
pub async fn list(
    pool: &PgPool,
    viewer: Viewer,
    before: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> sqlx::Result<Vec<Media>> {
    let limit = limit.clamp(1, 100);
    match before {
        Some((at, id)) => {
            sqlx::query_as(concat!(
                "SELECT ",
                columns!(),
                " FROM media WHERE (media.created_at, media.id) < ($1, $2)
                    AND (NOT media.private OR media.author_id = $4 OR $5)
                  ORDER BY media.created_at DESC, media.id DESC LIMIT $3"
            ))
            .bind(at)
            .bind(id)
            .bind(limit)
            .bind(viewer.id)
            .bind(viewer.all)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as(concat!(
                "SELECT ",
                columns!(),
                " FROM media WHERE (NOT media.private OR media.author_id = $2 OR $3)
                  ORDER BY media.created_at DESC, media.id DESC LIMIT $1"
            ))
            .bind(limit)
            .bind(viewer.id)
            .bind(viewer.all)
            .fetch_all(pool)
            .await
        }
    }
}

/// Updates the descriptive fields. `None` leaves a field unchanged.
pub async fn update_meta(
    pool: &PgPool,
    id: Uuid,
    alt: Option<&str>,
    caption: Option<&str>,
    title: Option<&str>,
) -> ApiResult<Media> {
    update(
        pool,
        id,
        MetaChange {
            alt,
            caption,
            title,
            ..MetaChange::default()
        },
    )
    .await
}

/// A partial update of a media row. `None` leaves a field unchanged.
#[derive(Debug, Default, Clone, Copy)]
pub struct MetaChange<'a> {
    pub alt: Option<&'a str>,
    pub caption: Option<&'a str>,
    pub title: Option<&'a str>,
    /// `Some(None)` clears the focal point.
    pub focal: Option<Option<(f32, f32)>>,
    pub private: Option<bool>,
}

pub async fn update(pool: &PgPool, id: Uuid, change: MetaChange<'_>) -> ApiResult<Media> {
    for (field, value, max) in [
        ("alt", change.alt, 1000),
        ("caption", change.caption, 5000),
        ("title", change.title, 300),
    ] {
        if value.is_some_and(|v| v.chars().count() > max) {
            return Err(ApiError::field(
                field,
                format!("Use at most {max} characters."),
            ));
        }
    }
    if let Some(Some((x, y))) = change.focal
        && !((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y))
    {
        return Err(ApiError::field(
            "focal",
            "The focal point must be inside the image (0 to 1).",
        ));
    }
    let (set_focal, fx, fy) = match change.focal {
        None => (false, None, None),
        Some(None) => (true, None, None),
        Some(Some((x, y))) => (true, Some(x), Some(y)),
    };
    sqlx::query_as(concat!(
        "UPDATE media SET alt = coalesce($2, alt), caption = coalesce($3, caption), title = coalesce($4, title),
                focal_x = CASE WHEN $5 THEN $6 ELSE focal_x END,
                focal_y = CASE WHEN $5 THEN $7 ELSE focal_y END,
                private = coalesce($8, private)
          WHERE id = $1
          RETURNING ",
        columns!()
    ))
    .bind(id)
    .bind(change.alt)
    .bind(change.caption)
    .bind(change.title)
    .bind(set_focal)
    .bind(fx)
    .bind(fy)
    .bind(change.private)
    .fetch_optional(pool)
    .await?
    .ok_or_else(ApiError::not_found)
}

// --- Serving -----------------------------------------------------------------

/// How a served file may be cached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cache {
    /// Content-addressed URL: cache forever.
    Immutable,
    /// Private file: never store.
    Private,
}

/// Serves `path` as `mime` (with Range and conditional-GET support), adding the
/// cache headers, and a sandbox CSP for SVG.
pub(crate) async fn serve_path(path: PathBuf, mime: &str, req: Request, cache: Cache) -> Response {
    let mut res = match ServeFile::new(path).oneshot(req).await {
        Ok(r) => r.into_response(),
        Err(e) => return ApiError::internal(e).into_response(),
    };
    let ok = res.status().is_success() || res.status() == StatusCode::NOT_MODIFIED;
    let headers = res.headers_mut();
    if ok {
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(match cache {
                Cache::Immutable => "public, max-age=31536000, immutable",
                Cache::Private => "private, no-store",
            }),
        );
        if let Ok(v) = HeaderValue::from_str(mime) {
            headers.insert(header::CONTENT_TYPE, v);
        }
    }
    if mime == "image/svg+xml" {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(SVG_CSP),
        );
    }
    if cache == Cache::Private {
        headers.insert("x-robots-tag", HeaderValue::from_static("noindex"));
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    res
}

/// `GET /media/{sha256}/{name}`: the original file, cached forever (the URL is
/// content-addressed). The name is cosmetic. Private files are a 404 here.
pub async fn serve_original(state: &AppState, sha: &str, req: Request) -> Response {
    if !valid_sha(sha) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let row = match find_by_sha(&state.pool, sha).await {
        Ok(Some(m)) if !m.private => m,
        Ok(_) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return ApiError::from(e).into_response(),
    };
    let path = original_path(&state.config.uploads_dir(), &row.sha256, &row.mime);
    serve_path(path, &row.mime, req, Cache::Immutable).await
}

/// Serves a file to someone already allowed to see it (never cached).
pub async fn serve_private(state: &AppState, m: &Media, req: Request) -> Response {
    let path = original_path(&state.config.uploads_dir(), &m.sha256, &m.mime);
    serve_path(path, &m.mime, req, Cache::Private).await
}

// --- Signed URLs (E05-05) -----------------------------------------------------

type HmacSha256 = hmac::Hmac<Sha256>;

fn signing_key(state: &AppState) -> std::io::Result<[u8; 32]> {
    crate::secrets::key(&state.config.data_root().secrets().join("media.key"))
}

fn signature(key: &[u8; 32], id: Uuid, expires: i64) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(key).expect("any key length works");
    mac.update(format!("media:{id}:{expires}").as_bytes());
    mac
}

/// A URL for `id` that works without a session until `expires` (Unix seconds).
pub fn signed_path(state: &AppState, id: Uuid, expires: i64) -> std::io::Result<String> {
    let key = signing_key(state)?;
    let sig = hex::encode(signature(&key, id, expires).finalize().into_bytes());
    Ok(format!("/media/private/{id}?expires={expires}&sig={sig}"))
}

/// Whether `sig` is a valid, unexpired signature for `id` (constant-time).
pub fn verify_signature(state: &AppState, id: Uuid, expires: i64, sig: &str) -> bool {
    if expires < Utc::now().timestamp() {
        return false;
    }
    let (Ok(key), Ok(sig)) = (signing_key(state), hex::decode(sig)) else {
        return false;
    };
    signature(&key, id, expires).verify_slice(&sig).is_ok()
}

/// `GET /media/private/{id}?expires=…&sig=…`: 403 unless the signature is valid
/// and unexpired.
pub async fn serve_signed(
    state: &AppState,
    id: &str,
    expires: Option<i64>,
    sig: Option<&str>,
    req: Request,
) -> Response {
    let Ok(id) = id.parse::<Uuid>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (Some(expires), Some(sig)) = (expires, sig) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if !verify_signature(state, id, expires, sig) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match find(&state.pool, id).await {
        Ok(Some(m)) => serve_private(state, &m, req).await,
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => ApiError::from(e).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenames_are_cleaned() {
        assert_eq!(
            clean_filename("../../etc/My Photo (1).JPG", "image/jpeg"),
            "My-Photo--1-.JPG"
        );
        assert_eq!(clean_filename("...", "image/png"), "file.png");
        assert_eq!(clean_filename("C:\\x\\a.png", "image/png"), "a.png");
    }

    #[test]
    fn names_get_the_stored_extension() {
        assert_eq!(
            with_extension("shell.php.png", "image/jpeg"),
            "shell.php.jpg"
        );
        assert_eq!(with_extension("a.JPEG", "image/jpeg"), "a.JPEG");
        assert_eq!(with_extension("a.png", "image/png"), "a.png");
        assert_eq!(with_extension("noext", "image/svg+xml"), "noext.svg");
    }

    #[test]
    fn originals_are_sharded() {
        let p = original_path(Path::new("/d"), "abcdef", "image/png");
        assert_eq!(p, PathBuf::from("/d/originals/ab/abcdef.png"));
    }
}
