//! Change-request previews (E11-06).
//!
//! The builder writes a candidate build for a change request to
//! `data/releases/previews/<cr>/` (modules, schemas, theme) and provisions a
//! preview schema with synthetic data (E11-05). `cms` serves it at
//! `/preview/<cr>/…` from a separate [`AppState`] on that schema, so production
//! data is never visible in a preview.
//!
//! Access is gated twice: the viewer needs an editor or admin session, and a
//! short-lived preview token minted by `POST /preview/<cr>` (CSRF-checked). The
//! token arrives once as `?t=` and is swapped for a cookie scoped to the
//! preview's path. Responses are `noindex`, never cached, and sandboxed by CSP
//! into an opaque origin (preview pages are unreviewed code on the admin's
//! origin). A separate preview origin would be stronger still; it needs its own
//! sign-in hand-off and is left for later.
//!
//! Core can't build the preview state itself (the theme and the module host
//! depend on core), so the binary supplies a [`PreviewFactory`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as UrlPath, Query, RawQuery, State};
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use chrono::Utc;
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;

use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::extension::RuntimeFuture;
use crate::public::{self, PublicParams};
use crate::state::AppState;

/// How long a minted preview token (and the cookie it becomes) stays valid.
pub const PREVIEW_TTL: Duration = Duration::from_secs(15 * 60);

const COOKIE: &str = "cms_preview";

/// Builds the [`AppState`] that serves one change request's preview.
pub trait PreviewFactory: Send + Sync + 'static {
    /// Opens the preview of `change_request` from its build in `bundle`: the
    /// preview schema, the bundle's types, theme and modules.
    fn open<'a>(
        &'a self,
        main: &'a AppState,
        change_request: &'a str,
        bundle: &'a Path,
    ) -> RuntimeFuture<'a, anyhow::Result<AppState>>;
}

/// Where the builder puts a change request's preview build.
pub fn bundle_dir(releases: &Path, change_request: &str) -> PathBuf {
    releases.join("previews").join(change_request)
}

/// Change-request ids are used in paths, branch names and schema names, so only
/// a conservative alphabet is accepted.
pub fn valid_change_request_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The Postgres schema holding a change request's preview data.
pub fn schema_name(change_request: &str) -> String {
    let safe: String = change_request
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("preview_{safe}")
}

/// A pool on the preview database whose `search_path` is the change request's
/// preview schema.
pub async fn connect_schema(url: &str, change_request: &str) -> anyhow::Result<sqlx::PgPool> {
    use std::str::FromStr;
    let mut options = sqlx::postgres::PgConnectOptions::from_str(url)?;
    let has_user = url
        .split_once("://")
        .is_some_and(|(_, rest)| rest.split(['/', '?']).next().unwrap_or("").contains('@'));
    if !has_user && let Ok(user) = std::env::var("PGUSER").or_else(|_| std::env::var("USER")) {
        options = options.username(&user);
    }
    let schema = schema_name(change_request);
    Ok(sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options.options([("search_path", schema.as_str())]))
        .await?)
}

/// The build id of a preview bundle (`preview.json`), so a rebuilt preview is
/// reopened instead of served from the cache.
fn build_id(bundle: &Path) -> Option<String> {
    let text = std::fs::read_to_string(bundle.join("preview.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("build_id")?.as_str().map(str::to_string)
}

struct Previews {
    main: AppState,
    factory: Arc<dyn PreviewFactory>,
    key: [u8; 32],
    open: Mutex<HashMap<String, (String, AppState)>>,
}

/// The preview routes, to merge into the app: `POST /preview/<cr>` mints a
/// token, `GET /preview/<cr>/…` serves the preview.
pub fn router(main: AppState, factory: Arc<dyn PreviewFactory>) -> anyhow::Result<Router> {
    let key = load_or_create_key(&main.config.data_root().secrets().join("preview.key"))?;
    let previews = Arc::new(Previews {
        main: main.clone(),
        factory,
        key,
        open: Mutex::new(HashMap::new()),
    });
    // `AuthUser` extracts from the main state; the previews ride along as an extension.
    let routes = Router::new()
        .route("/preview/{cr}", get(serve_root).post(mint))
        .route("/preview/{cr}/", get(serve_root))
        .route("/preview/{cr}/{*rest}", get(serve_path))
        .layer(Extension(previews))
        .with_state(main);
    Ok(routes)
}

async fn mint(
    Extension(p): Extension<Arc<Previews>>,
    UrlPath(cr): UrlPath<String>,
    user: AuthUser,
) -> ApiResult<Json<serde_json::Value>> {
    if !user.role.can_manage_terms() {
        return Err(ApiError::forbidden(
            "Only editors and admins can open previews.",
        ));
    }
    check_id(&cr)?;
    let bundle = bundle_dir(&p.main.config.data_root().releases(), &cr);
    if build_id(&bundle).is_none() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_preview",
            "There's no preview build for this change request yet.",
        ));
    }
    let expires =
        Utc::now() + chrono::Duration::from_std(PREVIEW_TTL).map_err(ApiError::internal)?;
    let token = sign(&p.key, &cr, expires.timestamp());
    Ok(Json(json!({
        "url": format!("/preview/{cr}/?t={token}"),
        "expires_at": expires,
    })))
}

#[derive(Debug, Deserialize)]
struct TokenParam {
    t: Option<String>,
}

async fn serve_root(
    state: Extension<Arc<Previews>>,
    UrlPath(cr): UrlPath<String>,
    user: Result<AuthUser, ApiError>,
    headers: axum::http::HeaderMap,
    query: RawQuery,
    token: Query<TokenParam>,
) -> Response {
    serve(state, cr, String::new(), user, headers, query, token).await
}

async fn serve_path(
    state: Extension<Arc<Previews>>,
    UrlPath((cr, rest)): UrlPath<(String, String)>,
    user: Result<AuthUser, ApiError>,
    headers: axum::http::HeaderMap,
    query: RawQuery,
    token: Query<TokenParam>,
) -> Response {
    serve(state, cr, rest, user, headers, query, token).await
}

async fn serve(
    Extension(p): Extension<Arc<Previews>>,
    cr: String,
    rest: String,
    user: Result<AuthUser, ApiError>,
    headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
    Query(token): Query<TokenParam>,
) -> Response {
    let result = async {
        check_id(&cr)?;
        let user = user?;
        if !user.role.can_manage_terms() {
            return Err(ApiError::forbidden("Only editors and admins can open previews."));
        }
        // A fresh token from the change-request card: swap it for a path-scoped
        // cookie and redirect to the clean URL, so the token doesn't linger in
        // history or referrers.
        if let Some(t) = token.t.as_deref() {
            let exp = verify(&p.key, &cr, t)
                .ok_or_else(|| ApiError::forbidden("This preview link has expired."))?;
            let max_age = (exp - Utc::now().timestamp()).max(0);
            let secure = if p.main.config.secure_cookies() { "; Secure" } else { "" };
            let cookie = format!(
                "{COOKIE}={t}; Path=/preview/{cr}/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
            );
            let clean = strip_token(query.as_deref().unwrap_or(""));
            let location = format!("/preview/{cr}/{rest}{clean}");
            let mut res = (StatusCode::SEE_OTHER, [(header::LOCATION, location)]).into_response();
            res.headers_mut().insert(
                header::SET_COOKIE,
                HeaderValue::from_str(&cookie).map_err(ApiError::internal)?,
            );
            return Ok(res);
        }
        let cookie = headers
            .get(header::COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|h| cookie_value(h, COOKIE))
            .ok_or_else(|| ApiError::forbidden("Open this preview from its change request."))?;
        verify(&p.key, &cr, cookie)
            .ok_or_else(|| ApiError::forbidden("This preview has expired. Open it again from its change request."))?;

        let preview = p.state_for(&cr).await?;
        let inner = format!(
            "/{rest}{}",
            query.as_deref().map(|q| format!("?{q}")).unwrap_or_default()
        );
        let uri: Uri = inner.parse().map_err(|_| ApiError::bad_request("Bad preview path."))?;
        let params: PublicParams = Query::try_from_uri(&uri)
            .map(|Query(q)| q)
            .unwrap_or_default();
        let res = public::handler(State(preview), uri, Query(params)).await;
        Ok(rewrite_links(res, &cr).await)
    }
    .await;
    let mut res = result.unwrap_or_else(IntoResponse::into_response);
    let h = res.headers_mut();
    h.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // Previews render unreviewed templates and module output on this origin
    // while an editor is signed in. The sandbox (without `allow-same-origin`)
    // runs the page in an opaque origin, so its scripts can't use the editor's
    // session or read same-origin responses. Replaces any policy the page set.
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(PREVIEW_CSP),
    );
    res
}

/// The policy on every preview response.
pub const PREVIEW_CSP: &str = "sandbox allow-scripts allow-forms allow-popups";

impl Previews {
    /// The preview state for `cr`, reopened when the builder has rebuilt it.
    async fn state_for(&self, cr: &str) -> ApiResult<AppState> {
        let bundle = bundle_dir(&self.main.config.data_root().releases(), cr);
        let id = build_id(&bundle).ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "no_preview",
                "There's no preview build for this change request yet.",
            )
        })?;
        if let Some((built, state)) = self.lock().get(cr)
            && *built == id
        {
            return Ok(state.clone());
        }
        let state = self
            .factory
            .open(&self.main, cr, &bundle)
            .await
            .map_err(|e| {
                tracing::warn!(change_request = cr, error = %format!("{e:#}"), "preview failed to open");
                ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "preview_unavailable",
                    "The preview couldn't be opened. Rebuild it from the change request.",
                )
            })?;
        // A preview never delivers email, whatever the factory built (E09b-05).
        state.force_email_capture();
        self.lock().insert(cr.to_string(), (id, state.clone()));
        Ok(state)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (String, AppState)>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn check_id(cr: &str) -> ApiResult<()> {
    if valid_change_request_id(cr) {
        Ok(())
    } else {
        Err(ApiError::not_found())
    }
}

type HmacSha256 = Hmac<Sha256>;

fn mac(key: &[u8; 32], cr: &str, exp: i64) -> String {
    let mut m = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    m.update(b"preview\0");
    m.update(cr.as_bytes());
    m.update(b"\0");
    m.update(exp.to_string().as_bytes());
    hex::encode(m.finalize().into_bytes())
}

/// A token for `cr` that expires at `exp` (unix seconds): `<exp>.<hmac>`.
fn sign(key: &[u8; 32], cr: &str, exp: i64) -> String {
    format!("{exp}.{}", mac(key, cr, exp))
}

/// The token's expiry when it's valid for `cr` and not expired.
fn verify(key: &[u8; 32], cr: &str, token: &str) -> Option<i64> {
    let (exp, sig) = token.split_once('.')?;
    let exp: i64 = exp.parse().ok()?;
    if exp < Utc::now().timestamp() {
        return None;
    }
    let mut m = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    m.update(b"preview\0");
    m.update(cr.as_bytes());
    m.update(b"\0");
    m.update(exp.to_string().as_bytes());
    m.verify_slice(&hex::decode(sig).ok()?).ok()?;
    Some(exp)
}

fn cookie_value<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header
        .split(';')
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
        .filter(|v| !v.is_empty())
}

/// The query string without `t=`, with a leading `?` when anything is left.
fn strip_token(query: &str) -> String {
    let kept: Vec<&str> = query
        .split('&')
        .filter(|kv| !kv.is_empty() && !kv.starts_with("t="))
        .collect();
    if kept.is_empty() {
        String::new()
    } else {
        format!("?{}", kept.join("&"))
    }
}

/// Keeps navigation inside the preview: root-relative links and redirects in
/// the preview's HTML are prefixed with `/preview/<cr>`. Media, the admin and
/// the API stay where they are.
async fn rewrite_links(res: Response, cr: &str) -> Response {
    let prefix = format!("/preview/{cr}");
    let (mut parts, body) = res.into_parts();
    if let Some(loc) = parts
        .headers
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        && let Some(new) = prefixed(loc, &prefix)
        && let Ok(v) = HeaderValue::from_str(&new)
    {
        parts.headers.insert(header::LOCATION, v);
    }
    let is_html = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/html"));
    if !is_html {
        return Response::from_parts(parts, body);
    }
    let Ok(bytes) = axum::body::to_bytes(body, 16 * 1024 * 1024).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let html = match rewrite_html(&bytes, &prefix) {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!(error = %e, "preview link rewrite failed");
            bytes.to_vec()
        }
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, axum::body::Body::from(html))
}

fn prefixed(url: &str, prefix: &str) -> Option<String> {
    let keep = url.starts_with("//")
        || !url.starts_with('/')
        || url.starts_with(prefix)
        || ["/media/", "/admin", "/api/"]
            .iter()
            .any(|p| url.starts_with(p));
    (!keep).then(|| format!("{prefix}{url}"))
}

fn rewrite_html(html: &[u8], prefix: &str) -> Result<Vec<u8>, lol_html::errors::RewritingError> {
    use lol_html::{RewriteStrSettings, element, rewrite_str};
    let text = String::from_utf8_lossy(html);
    rewrite_str(
        &text,
        RewriteStrSettings::new().append_element_content_handler(element!(
            "[href], [src], [action]",
            |el| {
                for attr in ["href", "src", "action"] {
                    if let Some(v) = el.get_attribute(attr)
                        && let Some(new) = prefixed(&v, prefix)
                    {
                        el.set_attribute(attr, &new)?;
                    }
                }
                Ok(())
            }
        )),
    )
    .map(String::into_bytes)
}

/// Reads the 32-byte preview key, creating it (0600) on first use.
fn load_or_create_key(path: &Path) -> std::io::Result<[u8; 32]> {
    use std::io::Write;
    match std::fs::read(path) {
        Ok(bytes) if bytes.len() == 32 => {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} isn't a 32-byte key", path.display()),
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let key: [u8; 32] = rand::random();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(path) {
        Ok(mut f) => {
            f.write_all(&key)?;
            f.sync_all()?;
            Ok(key)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => load_or_create_key(path),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_bind_change_request_and_expiry() {
        let key = [7u8; 32];
        let exp = Utc::now().timestamp() + 60;
        let t = sign(&key, "cr_1", exp);
        assert_eq!(verify(&key, "cr_1", &t), Some(exp));
        assert_eq!(verify(&key, "cr_2", &t), None, "another change request");
        assert_eq!(verify(&[8u8; 32], "cr_1", &t), None, "another key");
        let old = sign(&key, "cr_1", Utc::now().timestamp() - 1);
        assert_eq!(verify(&key, "cr_1", &old), None, "expired");
        let forged = format!("{}.{}", exp + 3600, t.split_once('.').unwrap().1);
        assert_eq!(verify(&key, "cr_1", &forged), None, "extended expiry");
    }

    #[test]
    fn ids_and_schema_names_are_safe() {
        assert!(valid_change_request_id("cr_01J9-x"));
        assert!(!valid_change_request_id("../etc"));
        assert!(!valid_change_request_id(""));
        assert!(!valid_change_request_id("a b"));
        assert_eq!(schema_name("cr_01J9-X"), "preview_cr_01j9_x");
    }

    #[test]
    fn links_stay_inside_the_preview() {
        let p = "/preview/cr_1";
        assert_eq!(
            prefixed("/events/x", p).as_deref(),
            Some("/preview/cr_1/events/x")
        );
        assert_eq!(prefixed("/preview/cr_1/a", p), None);
        assert_eq!(prefixed("/media/abc/x.jpg", p), None);
        assert_eq!(prefixed("https://example.com/", p), None);
        assert_eq!(prefixed("//cdn.example/x", p), None);
        let html =
            rewrite_html(br#"<a href="/about/">A</a><img src="/media/a/b.png">"#, p).unwrap();
        let html = String::from_utf8(html).unwrap();
        assert!(html.contains(r#"href="/preview/cr_1/about/""#), "{html}");
        assert!(html.contains(r#"src="/media/a/b.png""#), "{html}");
    }

    #[test]
    fn token_is_stripped_from_the_query() {
        assert_eq!(strip_token("t=1.ab"), "");
        assert_eq!(strip_token("page=2&t=1.ab"), "?page=2");
        assert_eq!(strip_token(""), "");
    }
}
