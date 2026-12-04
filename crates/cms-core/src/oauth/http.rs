//! The authorization server's HTTP endpoints (E13-09), thin over
//! [`AuthorizationServer`](super::AuthorizationServer) at `AppState::oauth`.
//!
//! - `GET /.well-known/oauth-authorization-server`: RFC 8414 metadata.
//! - `GET /oauth/authorize`: validates the request. A client or redirect URI
//!   that can't be trusted gets an error page, never a redirect; other errors
//!   go back to the client (with `iss`, RFC 9207); a valid request goes to the
//!   admin's consent screen with the query unchanged.
//! - `POST /oauth/token`, `POST /oauth/revoke`: form in, JSON out, `no-store`.
//!   HTTP Basic client credentials become `client_id`/`client_secret`.
//! - `POST /oauth/register`: RFC 7591 dynamic registration (E13-11), for
//!   clients without CIMD. JSON in, `201` and the client information out.
//!   Throttled per address and overall, since every registration is a row
//!   that stays.
//! - `/api/v1/oauth/consent` (session + CSRF, staff only): what the consent
//!   screen shows (`GET`), the user's approval with the scopes they chose
//!   (`POST`), and `/api/v1/oauth/deny`. The original query is validated
//!   again on every call; nothing else the screen sends is trusted.
//! - `/api/v1/oauth/grants` (session): the user's connected apps (`GET`), and
//!   `POST /api/v1/oauth/grants/revoke {client_id}` to disconnect one (E13-14).
//! - `/oauth/token` is limited per address
//!   ([`crate::auth::rate`]): 429 `slow_down` with `Retry-After`.

use axum::Router;
use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Json, Redirect, Response};
use axum::routing::{get, post};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{AuthorizeError, OAuthError};
use crate::audit;
use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::mcp::tokens::Scope;
use crate::state::AppState;

/// Where `/oauth/authorize` sends a valid request (the admin SPA's route).
pub const CONSENT_PATH: &str = "/admin/oauth/consent";

/// The public protocol endpoints. Mounted by [`crate::server::app`].
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/.well-known/oauth-authorization-server", get(metadata))
        .route("/oauth/authorize", get(authorize))
        .route("/oauth/token", post(token))
        .route("/oauth/revoke", post(revoke))
        .route("/oauth/register", post(register))
}

/// Registrations per address, and from everyone, per 15-minute window.
const REGISTER_PER_IP: u32 = 10;
const REGISTER_TOTAL: u32 = 200;

async fn register(
    State(state): State<AppState>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    body: Bytes,
) -> Response {
    let limiter = &state.account_limiter;
    let per_ip = limiter.ip_limit().is_none()
        || peer.is_none_or(|axum::Extension(axum::extract::ConnectInfo(a))| {
            limiter.try_begin(&format!("oauth-register-ip:{}", a.ip()), REGISTER_PER_IP)
        });
    if !per_ip || !limiter.try_begin("oauth-register", REGISTER_TOTAL) {
        let mut res = oauth_error(&OAuthError::new(
            429,
            "slow_down",
            "Too many registrations. Try again in 15 minutes.",
        ));
        res.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("900"));
        return res;
    }
    let Ok(metadata) = serde_json::from_slice::<Value>(&body) else {
        return oauth_error(&OAuthError::new(
            400,
            "invalid_client_metadata",
            "The registration must be a JSON object.",
        ));
    };
    match state.oauth.register(&metadata).await {
        Ok(info) => {
            let client = info["client_id"].as_str().unwrap_or_default().to_string();
            if let Err(e) = audit::record(
                &state.pool,
                None,
                "oauth.client_registered",
                Some(&client),
                json!({
                    "client_id": client,
                    "client_name": info["client_name"],
                    "redirect_uris": info["redirect_uris"],
                    "via": "dcr",
                }),
            )
            .await
            {
                tracing::warn!(error = %e, "auditing a client registration");
            }
            no_store((StatusCode::CREATED, Json(info)).into_response())
        }
        Err(e) => oauth_error(&e),
    }
}

/// The consent API, nested under `/api/v1`.
pub fn api_router() -> Router<AppState> {
    Router::new()
        .route("/oauth/consent", get(consent).post(approve))
        .route("/oauth/deny", post(deny))
        .route("/oauth/grants", get(grants))
        .route("/oauth/grants/revoke", post(revoke_grant))
}

/// The apps the signed-in user has connected (E13-14).
async fn grants(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    let items = super::store::PgStore::new(state.pool.clone())
        .grants(&user.id.to_string())
        .await
        .map_err(|e| ApiError::internal(format!("listing OAuth grants: {e}")))?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
struct GrantRevocation {
    client_id: String,
}

/// Disconnects one app: the user's tokens for it stop working at the next
/// request. Audited as `oauth.grant_revoked`.
async fn revoke_grant(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<GrantRevocation>,
) -> ApiResult<Json<Value>> {
    let client = body.client_id.trim();
    if client.is_empty() {
        return Err(ApiError::field("client_id", "Say which app to disconnect."));
    }
    let n = super::store::PgStore::new(state.pool.clone())
        .revoke_grant(&user.id.to_string(), client)
        .await
        .map_err(|e| ApiError::internal(format!("revoking an OAuth grant: {e}")))?;
    audit::record(
        &state.pool,
        Some(user.id),
        "oauth.grant_revoked",
        Some(client),
        json!({ "client_id": client, "removed": n }),
    )
    .await?;
    Ok(Json(json!({ "revoked": n })))
}

fn pairs(raw: &str) -> Vec<(String, String)> {
    url::form_urlencoded::parse(raw.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn no_store(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res
}

fn oauth_error(e: &OAuthError) -> Response {
    let status = StatusCode::from_u16(e.status).unwrap_or(StatusCode::BAD_REQUEST);
    no_store((status, Json(e.body())).into_response())
}

async fn metadata(State(state): State<AppState>) -> Json<Value> {
    Json(state.oauth.metadata())
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The page for a request that can't be sent back to its client.
fn error_page(e: &OAuthError) -> Response {
    let status = StatusCode::from_u16(e.status).unwrap_or(StatusCode::BAD_REQUEST);
    let detail = e.error_description.as_deref().unwrap_or(&e.error);
    let body = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
         <title>Authorization request refused</title>\
         <main><h1>This app's request can't be completed</h1>\
         <p>{}</p><p>Error: <code>{}</code></p></main></html>",
        escape(detail),
        escape(&e.error)
    );
    no_store((status, Html(body)).into_response())
}

async fn authorize(State(state): State<AppState>, RawQuery(raw): RawQuery) -> Response {
    let raw = raw.unwrap_or_default();
    match state.oauth.authorize(&pairs(&raw)).await {
        Ok(_) => no_store(Redirect::to(&format!("{CONSENT_PATH}?{raw}")).into_response()),
        Err(AuthorizeError::Redirect(location)) => {
            no_store(Redirect::to(&location).into_response())
        }
        Err(AuthorizeError::Direct(e)) => error_page(&e),
    }
}

/// The form, with HTTP Basic client credentials (RFC 6749 §2.3.1) moved into
/// it. Credentials sent both ways are refused.
fn form_with_client(headers: &HeaderMap, body: &[u8]) -> Result<Vec<(String, String)>, OAuthError> {
    let mut form: Vec<(String, String)> = url::form_urlencoded::parse(body)
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return Ok(form);
    };
    let Some((scheme, value)) = auth.split_once(' ') else {
        return Err(invalid_client());
    };
    if !scheme.eq_ignore_ascii_case("basic") {
        return Err(invalid_client());
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or_else(invalid_client)?;
    let (id, secret) = decoded.split_once(':').ok_or_else(invalid_client)?;
    let decode = |s: &str| {
        url::form_urlencoded::parse(format!("x={s}").as_bytes())
            .next()
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    };
    if form.iter().any(|(k, _)| k == "client_secret") {
        return Err(OAuthError::invalid_request(
            "Send the client's credentials one way, not both.",
        ));
    }
    let id = decode(id);
    if let Some((_, form_id)) = form.iter().find(|(k, _)| k == "client_id")
        && *form_id != id
    {
        return Err(invalid_client());
    }
    form.retain(|(k, _)| k != "client_id");
    form.push(("client_id".into(), id));
    form.push(("client_secret".into(), decode(secret)));
    Ok(form)
}

fn invalid_client() -> OAuthError {
    OAuthError::new(401, "invalid_client", "Client authentication failed.")
}

fn with_basic_challenge(e: &OAuthError, headers: &HeaderMap) -> Response {
    let mut res = oauth_error(e);
    if e.status == 401 && headers.contains_key(header::AUTHORIZATION) {
        res.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Basic realm=\"wordrust\""),
        );
    }
    res
}

async fn token(
    State(state): State<AppState>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let form = match form_with_client(&headers, &body) {
        Ok(f) => f,
        Err(e) => return with_basic_challenge(&e, &headers),
    };
    // Per address (E13-14), in its own limiter. Behind a
    // proxy that hides addresses (`CMS_LOGIN_IP_LIMIT=0`) every request would
    // share one key, so anyone could block every client: it's off there.
    if state.login_limiter.ip_limit().is_some()
        && let Some(axum::Extension(axum::extract::ConnectInfo(addr))) = peer
    {
        let key = crate::auth::rate::address_key(addr.ip());
        let limit = state.rate_limiter.limits().oauth_token;
        if let Err(retry) = state.token_rate_limiter.check(&key, limit) {
            return too_many(retry, "Too many token requests. Try again shortly.");
        }
    }
    match state.oauth.token(&form).await {
        Ok(v) => no_store(Json(v).into_response()),
        Err(e) => with_basic_challenge(&e, &headers),
    }
}

async fn revoke(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let form = match form_with_client(&headers, &body) {
        Ok(f) => f,
        Err(e) => return with_basic_challenge(&e, &headers),
    };
    match state.oauth.revoke(&form).await {
        Ok(()) => no_store(StatusCode::OK.into_response()),
        Err(e) => with_basic_challenge(&e, &headers),
    }
}

/// 429 `slow_down` with `Retry-After`, `no-store` like every token response.
fn too_many(retry_after: u64, message: &str) -> Response {
    let mut res = oauth_error(&OAuthError::new(429, "slow_down", message));
    res.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(retry_after));
    res
}

fn api_error(e: AuthorizeError) -> ApiResult<Json<Value>> {
    match e {
        AuthorizeError::Redirect(location) => Ok(Json(json!({ "redirect": location }))),
        AuthorizeError::Direct(e) => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "oauth_request_refused",
            e.error_description.unwrap_or(e.error),
        )),
    }
}

/// `{ "consent": {...} }` to show, or `{ "redirect": "…" }` to follow.
async fn consent(
    State(state): State<AppState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Json<Value>> {
    match state
        .oauth
        .authorize(&pairs(&raw.unwrap_or_default()))
        .await
    {
        Ok(mut c) => {
            // Offer only what the user's role can use (E13-12).
            c.scopes.retain(|s| usable(s, user.role));
            Ok(Json(json!({ "consent": c })))
        }
        Err(e) => api_error(e),
    }
}

/// Whether `role` can use the scope named `s`. Unknown names pass here; the
/// authorization server refuses them as not requested.
fn usable(s: &str, role: Role) -> bool {
    Scope::parse(s).is_none_or(|s| s.usable_by(role))
}

#[derive(Deserialize)]
struct Approval {
    /// The `/oauth/authorize` query string, as the consent screen received it.
    query: String,
    scopes: Vec<String>,
}

async fn approve(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<Approval>,
) -> ApiResult<Json<Value>> {
    let query = pairs(&body.query);
    if let Some(s) = body.scopes.iter().find(|s| !usable(s, user.role)) {
        return Err(ApiError::field(
            "scopes",
            format!("Your role can't grant {s}."),
        ));
    }
    match state.oauth.approve(&query, user.id, &body.scopes).await {
        Ok(location) => {
            let client = super::param(&query, "client_id").unwrap_or_default();
            audit::record(
                &state.pool,
                Some(user.id),
                "oauth.consent",
                Some(client),
                json!({ "client_id": client, "scopes": body.scopes }),
            )
            .await?;
            Ok(Json(json!({ "redirect": location })))
        }
        Err(e) => api_error(e),
    }
}

#[derive(Deserialize)]
struct Denial {
    query: String,
}

async fn deny(
    State(state): State<AppState>,
    _user: AuthUser,
    Json(body): Json<Denial>,
) -> ApiResult<Json<Value>> {
    match state.oauth.deny(&pairs(&body.query)).await {
        Ok(location) => Ok(Json(json!({ "redirect": location }))),
        Err(e) => api_error(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn basic(user_pass: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        let v = base64::engine::general_purpose::STANDARD.encode(user_pass);
        h.insert(header::AUTHORIZATION, format!("Basic {v}").parse().unwrap());
        h
    }

    #[test]
    fn basic_credentials_become_form_fields_once() {
        let form = form_with_client(&basic("my%20app:s%3Acret+x"), b"grant_type=x").unwrap();
        assert!(form.contains(&("client_id".into(), "my app".into())));
        assert!(form.contains(&("client_secret".into(), "s:cret x".into())));

        let both = form_with_client(&basic("a:b"), b"client_secret=c").unwrap_err();
        assert_eq!(both.error, "invalid_request");
        let mismatch = form_with_client(&basic("a:b"), b"client_id=other").unwrap_err();
        assert_eq!(mismatch.error, "invalid_client");
        let mut bearer = HeaderMap::new();
        bearer.insert(header::AUTHORIZATION, "Bearer x".parse().unwrap());
        assert_eq!(form_with_client(&bearer, b"").unwrap_err().status, 401);
        assert!(form_with_client(&HeaderMap::new(), b"client_id=a").is_ok());
    }

    #[test]
    fn the_error_page_escapes() {
        assert_eq!(
            escape("<a href=\"x\">&"),
            "&lt;a href=&quot;x&quot;&gt;&amp;"
        );
    }
}
