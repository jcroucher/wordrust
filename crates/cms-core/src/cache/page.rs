//! The anonymous full-page cache (E15-03), in front of [`public::handler`].
//!
//! Only these are cached: `GET` requests without a session cookie or an
//! `Authorization` header, that aren't a search (user input, `noindex`),
//! answered `200` with HTML, no `Set-Cookie`, no `Cache-Control: no-store` or
//! `private`, no CSP `'nonce-…'` (a per-request nonce must not be shared),
//! and nothing in the render calling [`super::no_store`]. Stored responses
//! replay their headers (CSP included) byte for byte; only `Cache-Control`,
//! `ETag` and `X-Cache` are set by the cache. The key is
//! the path and the raw query string. Entries carry the tags of everything the
//! render read and die with them (see [`super::tags`]); they also expire after
//! `CMS_PAGE_CACHE_TTL`, and for `CMS_PAGE_CACHE_SWR` after that are served
//! while a background render replaces them.
//!
//! Responses say `X-Cache: HIT|MISS|STALE|BYPASS`, carry an `ETag` (and answer
//! `If-None-Match` with 304), `Cache-Control` and `Surrogate-Key` (the tags,
//! for a CDN that purges by key). A signed-in visitor's page is
//! `Cache-Control: private, no-store`.

use std::hash::{Hash, Hasher};
use std::sync::atomic::Ordering;

use axum::body::{Body, Bytes};
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use super::{Viewer, as_viewer, collect, tags};
use crate::auth::Role;
use crate::auth::session::{token_from_cookie_header, token_id};
use crate::public::{self, PublicParams};
use crate::routes;
use crate::state::AppState;

/// Bodies larger than this are never cached.
const MAX_BODY: usize = 2 * 1024 * 1024;

pub const X_CACHE: &str = "x-cache";

/// A stored response.
pub struct CachedPage {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub etag: HeaderValue,
}

/// The fallback handler: the page cache around [`public::handler`].
pub async fn handler(State(state): State<AppState>, req: Request) -> Response {
    let (parts, _body) = req.into_parts();
    let uri = parts.uri.clone();
    let Query(params) = match Query::<PublicParams>::try_from_uri(&uri) {
        Ok(q) => q,
        Err(rejection) => return rejection.into_response(),
    };
    let session = parts
        .headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(token_from_cookie_header)
        .map(str::to_string);
    let caches = &state.cache;
    caches.check_release(&state);
    caches.check_due();
    let viewer = match &session {
        Some(token) => resolve_viewer(&state, token).await,
        None => Viewer::Anonymous,
    };
    let cacheable = caches.page_active()
        && matches!(parts.method, Method::GET | Method::HEAD)
        && session.is_none()
        && !parts.headers.contains_key(header::AUTHORIZATION)
        && !is_search(&uri, &params);
    let key = page_key(&uri);
    if cacheable && let Some(hit) = caches.pages.get(&caches.inv, &key) {
        let age = hit.created.elapsed();
        if age <= caches.config.page_ttl {
            return respond(
                &hit.value,
                &parts.headers,
                "HIT",
                caches.config.page_max_age,
            );
        }
        if age <= caches.config.page_ttl + caches.config.page_swr {
            if !hit.refreshing.swap(true, Ordering::SeqCst) {
                let state = state.clone();
                let uri = uri.clone();
                let key = key.clone();
                tokio::spawn(async move {
                    let _ = render_and_store(&state, uri, key).await;
                });
            }
            return respond(
                &hit.value,
                &parts.headers,
                "STALE",
                caches.config.page_max_age,
            );
        }
    }
    if cacheable && parts.method == Method::GET {
        return match render_and_store(&state, uri, key).await {
            Ok(page) => respond(&page, &parts.headers, "MISS", caches.config.page_max_age),
            Err(response) => *response,
        };
    }
    // Collected (and dropped) so the renderer can see what resolution read.
    let (mut response, _) = collect(as_viewer(
        viewer,
        public::handler(State(state.clone()), uri, Query(params)),
    ))
    .await;
    let headers = response.headers_mut();
    if session.is_some() {
        // Never let a browser or CDN keep a signed-in visitor's page.
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
    }
    headers.insert(X_CACHE, HeaderValue::from_static("BYPASS"));
    response
}

/// Renders the page for an anonymous visitor and caches it when allowed.
/// Returns the stored page, or the response as-is when it can't be cached.
async fn render_and_store(
    state: &AppState,
    uri: Uri,
    key: String,
) -> Result<std::sync::Arc<CachedPage>, Box<Response>> {
    let caches = &state.cache;
    let Ok(Query(params)) = Query::<PublicParams>::try_from_uri(&uri) else {
        return Err(Box::new(StatusCode::BAD_REQUEST.into_response()));
    };
    let path = routes::normalize(uri.path());
    let start = caches.inv.begin();
    let (response, mut collected) = collect(async {
        // A route added at this path (or removed) changes what it shows.
        tags::tag(format!("path:{path}"));
        as_viewer(
            Viewer::Anonymous,
            public::handler(State(state.clone()), uri, Query(params)),
        )
        .await
    })
    .await;
    if !storable(&response) {
        collected.no_store = true;
    }
    if collected.no_store {
        let mut response = response;
        response
            .headers_mut()
            .insert(X_CACHE, HeaderValue::from_static("BYPASS"));
        return Err(Box::new(response));
    }
    let (mut parts, body) = response.into_parts();
    let body = match axum::body::to_bytes(body, MAX_BODY).await {
        Ok(b) => b,
        Err(_) => return Err(Box::new(StatusCode::INTERNAL_SERVER_ERROR.into_response())),
    };
    let etag = etag_of(&body);
    let surrogate: Vec<&str> = collected
        .tags
        .iter()
        .map(String::as_str)
        .filter(|t| t.bytes().all(|b| b.is_ascii_graphic()))
        .collect();
    if let Ok(v) = HeaderValue::from_str(&surrogate.join(" ")) {
        parts.headers.insert("surrogate-key", v);
    }
    let page = std::sync::Arc::new(CachedPage {
        status: parts.status,
        headers: parts.headers,
        body,
        etag,
    });
    caches
        .pages
        .insert(&caches.inv, key, page.clone(), start, &collected);
    Ok(page)
}

/// A 200 HTML response without cookies or a no-store/private directive.
fn storable(response: &Response) -> bool {
    let h = response.headers();
    let html = h
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/html"));
    let private = h
        .get_all(header::CACHE_CONTROL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| {
            let v = v.to_ascii_lowercase();
            v.contains("no-store") || v.contains("private") || v.contains("no-cache")
        });
    // A per-request CSP nonce must never be shared between visitors (a cached
    // nonce is a known one): such pages aren't stored.
    let nonce = [
        header::CONTENT_SECURITY_POLICY,
        header::CONTENT_SECURITY_POLICY_REPORT_ONLY,
    ]
    .iter()
    .flat_map(|name| h.get_all(name).iter())
    .any(|v| {
        v.as_bytes()
            .windows(7)
            .any(|w| w.eq_ignore_ascii_case(b"'nonce-"))
    });
    response.status() == StatusCode::OK
        && html
        && !nonce
        && !private
        && !h.contains_key(header::SET_COOKIE)
        && !h.contains_key(header::VARY)
}

fn respond(page: &CachedPage, req: &HeaderMap, state: &'static str, max_age: u64) -> Response {
    let not_modified = req
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|t| t.trim().trim_start_matches("W/") == page.etag.to_str().unwrap_or(""))
        });
    let mut response = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let mut r = Response::new(Body::from(page.body.clone()));
        *r.status_mut() = page.status;
        *r.headers_mut() = page.headers.clone();
        r
    };
    let h = response.headers_mut();
    h.insert(header::ETAG, page.etag.clone());
    if let Ok(v) = HeaderValue::from_str(&format!("public, max-age={max_age}, must-revalidate")) {
        h.insert(header::CACHE_CONTROL, v);
    }
    if not_modified && let Some(k) = page.headers.get("surrogate-key") {
        h.insert("surrogate-key", k.clone());
    }
    h.insert(X_CACHE, HeaderValue::from_static(state));
    response
}

/// A strong ETag from the body (SipHash with fixed keys: the same on every node).
fn etag_of(body: &[u8]) -> HeaderValue {
    #[allow(deprecated)]
    let mut h = std::hash::SipHasher::new();
    body.hash(&mut h);
    HeaderValue::from_str(&format!("\"{:016x}-{:x}\"", h.finish(), body.len()))
        .unwrap_or_else(|_| HeaderValue::from_static("\"0\""))
}

/// The cache key: path and raw query (parameters the handler ignores get
/// their own entries, which is safe; the cache is bounded by size).
fn page_key(uri: &Uri) -> String {
    match uri.query() {
        Some(q) => format!("{}?{q}", uri.path()),
        None => uri.path().to_string(),
    }
}

/// `/search?q=` and WordPress's `/?s=`: user input, never cached.
fn is_search(uri: &Uri, params: &PublicParams) -> bool {
    let path = routes::normalize(uri.path());
    path == "/search" || (path == "/" && params.has_search())
}

/// The signed-in user behind a session cookie (an invalid cookie is anonymous).
async fn resolve_viewer(state: &AppState, token: &str) -> Viewer {
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT u.id, u.role FROM sessions s JOIN users u ON u.id = s.user_id
          WHERE s.id = $1 AND s.expires_at > now() AND u.status = 'active'",
    )
    .bind(token_id(token))
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();
    match row.and_then(|(id, role)| Role::parse(&role).map(|r| (id, r))) {
        Some((id, role)) => Viewer::User { id, role },
        None => Viewer::Anonymous,
    }
}

/// Middleware for unsafe requests: after the handler (and its commit), wait
/// until this node has handled the invalidations it caused, so the editor who
/// just published sees the new page on their next request.
pub async fn write_barrier(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let unsafe_method = !matches!(
        *req.method(),
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    );
    let response = next.run(req).await;
    if unsafe_method && state.cache.active() {
        super::listener::sync(&state).await;
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_keep_the_query() {
        assert_eq!(page_key(&"/a?page=2".parse().unwrap()), "/a?page=2");
        assert_eq!(page_key(&"/a".parse().unwrap()), "/a");
    }

    #[test]
    fn etags_are_stable() {
        assert_eq!(etag_of(b"abc"), etag_of(b"abc"));
        assert_ne!(etag_of(b"abc"), etag_of(b"abd"));
    }

    #[test]
    fn only_plain_html_200s_are_stored() {
        let ok = || {
            let mut r = axum::response::Html("x").into_response();
            *r.status_mut() = StatusCode::OK;
            r
        };
        assert!(storable(&ok()));
        let mut r = ok();
        r.headers_mut()
            .insert(header::SET_COOKIE, HeaderValue::from_static("a=b"));
        assert!(!storable(&r));
        let mut r = ok();
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        assert!(!storable(&r));
        let mut r = ok();
        *r.status_mut() = StatusCode::NOT_FOUND;
        assert!(!storable(&r));
        assert!(!storable(&"plain".into_response()));
        let mut r = ok();
        r.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("script-src 'self' 'NONCE-abc'"),
        );
        assert!(!storable(&r));
        let mut r = ok();
        r.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'self'; script-src 'self' 'sha256-x'"),
        );
        assert!(storable(&r), "a static CSP is fine");
    }
}
