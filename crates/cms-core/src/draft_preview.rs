//! Preview links for drafts and revisions (E04-06).
//!
//! An editor mints a link for an item (its current, possibly unpublished state)
//! or for one of its revisions with `POST /api/v1/objects/{type}/{id}/preview`.
//! The link is `/_preview/{type}/{id}?rev=&exp=&sig=`: an HMAC over the item,
//! revision and expiry with a key held under `data/secrets/`, so anyone holding
//! it can view that one item until it expires (24 h by default), and nothing
//! else. After expiry, or with a bad signature, it is a 404.
//!
//! Responses are `Cache-Control: no-store` (never full-page cached),
//! `X-Robots-Tag: noindex`, and send no referrer, so the link doesn't leak to
//! sites the preview links to.
//!
//! These are separate from change-request previews ([`crate::preview`]), which
//! serve a candidate *build* on synthetic data to signed-in editors.

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{Duration, Utc};
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::objects::{self, Actor};
use crate::public::Page;
use crate::secrets;
use crate::state::AppState;

/// Default lifetime of a preview link.
pub const DEFAULT_TTL: Duration = Duration::hours(24);
/// Longest lifetime a caller may ask for.
pub const MAX_TTL: Duration = Duration::days(7);

type HmacSha256 = Hmac<Sha256>;

pub fn router() -> Router<AppState> {
    Router::new().route("/_preview/{type_id}/{id}", get(serve))
}

fn key(state: &AppState) -> ApiResult<[u8; 32]> {
    secrets::key(
        &state
            .config
            .data_root()
            .secrets()
            .join("content-preview.key"),
    )
    .map_err(ApiError::internal)
}

fn mac(key: &[u8; 32], type_id: &str, id: Uuid, rev: i32, exp: i64) -> HmacSha256 {
    let mut m = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    m.update(b"content-preview\0");
    m.update(type_id.as_bytes());
    m.update(b"\0");
    m.update(id.as_bytes());
    m.update(b"\0");
    m.update(rev.to_string().as_bytes());
    m.update(b"\0");
    m.update(exp.to_string().as_bytes());
    m
}

/// The signature for a link (rev 0 = the item's current state).
fn sign(key: &[u8; 32], type_id: &str, id: Uuid, rev: i32, exp: i64) -> String {
    hex::encode(mac(key, type_id, id, rev, exp).finalize().into_bytes())
}

/// Whether `sig` is valid for the link and `exp` (unix seconds) is after `now`.
fn verify(
    key: &[u8; 32],
    type_id: &str,
    id: Uuid,
    rev: i32,
    exp: i64,
    sig: &str,
    now: i64,
) -> bool {
    if exp < now {
        return false;
    }
    let Ok(bytes) = hex::decode(sig) else {
        return false;
    };
    mac(key, type_id, id, rev, exp).verify_slice(&bytes).is_ok()
}

/// Mints a preview link for an item (`rev: None`) or one of its revisions. The
/// actor needs the right to edit the item. `ttl` defaults to 24 h and is
/// capped at 7 days. Returns `{ url, path, expires_at }`.
pub async fn mint(
    state: &AppState,
    actor: &Actor,
    type_id: &str,
    id: Uuid,
    rev: Option<i32>,
    ttl: Option<Duration>,
) -> ApiResult<Value> {
    let item = objects::get(state, type_id, id).await?;
    let owner = item
        .get("author_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok());
    if !actor.role.can_edit(actor.id, type_id, owner) {
        return Err(ApiError::forbidden("You can't preview this item."));
    }
    if let Some(rev) = rev {
        objects::get_revision(state, type_id, id, rev).await?;
    }
    let ttl = ttl
        .unwrap_or(DEFAULT_TTL)
        .clamp(Duration::minutes(1), MAX_TTL);
    let expires = Utc::now() + ttl;
    let rev = rev.unwrap_or(0);
    let sig = sign(&key(state)?, type_id, id, rev, expires.timestamp());
    let mut path = format!(
        "/_preview/{type_id}/{id}?exp={}&sig={sig}",
        expires.timestamp()
    );
    if rev > 0 {
        path.push_str(&format!("&rev={rev}"));
    }
    Ok(json!({
        "url": format!("{}{path}", state.config.base()),
        "path": path,
        "expires_at": expires,
    }))
}

#[derive(Debug, Deserialize)]
struct LinkParams {
    exp: Option<i64>,
    sig: Option<String>,
    rev: Option<i32>,
}

async fn serve(
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, String)>,
    Query(params): Query<LinkParams>,
) -> Response {
    let mut res = match render(&state, &type_id, &id, &params).await {
        Ok(Some(res)) => res,
        Ok(None) => not_found(&state).await,
        Err(e) => e.into_response(),
    };
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    res
}

/// The rendered preview, or `None` (a 404) for a bad or expired link or a
/// missing or trashed item.
async fn render(
    state: &AppState,
    type_id: &str,
    id: &str,
    params: &LinkParams,
) -> ApiResult<Option<Response>> {
    let (Ok(id), Some(exp), Some(sig)) = (id.parse::<Uuid>(), params.exp, params.sig.as_deref())
    else {
        return Ok(None);
    };
    let rev = params.rev.unwrap_or(0);
    if state.types().content(type_id).is_none()
        || !verify(
            &key(state)?,
            type_id,
            id,
            rev,
            exp,
            sig,
            Utc::now().timestamp(),
        )
    {
        return Ok(None);
    }
    let current = match objects::get(state, type_id, id).await {
        Ok(v) => v,
        Err(e) if e.status == StatusCode::NOT_FOUND => return Ok(None),
        Err(e) => return Err(e),
    };
    if current.get("status").and_then(Value::as_str) == Some("trash") {
        return Ok(None);
    }
    let object = if rev > 0 {
        match objects::get_revision(state, type_id, id, rev).await {
            Ok(v) => v,
            Err(e) if e.status == StatusCode::NOT_FOUND => return Ok(None),
            Err(e) => return Err(e),
        }
    } else {
        current
    };
    let page = Page::Object {
        type_id: type_id.to_string(),
        object,
    };
    Ok(Some(state.renderer().render(state, page).await?))
}

async fn not_found(state: &AppState) -> Response {
    let page = Page::NotFound {
        path: "/_preview".into(),
    };
    let mut res = match state.renderer().render(state, page).await {
        Ok(r) => r,
        Err(e) => e.into_response(),
    };
    *res.status_mut() = StatusCode::NOT_FOUND;
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_bind_item_revision_and_expiry() {
        let key = [3u8; 32];
        let id = Uuid::now_v7();
        let now = 1_000;
        let sig = sign(&key, "core.article", id, 0, 2_000);
        assert!(verify(&key, "core.article", id, 0, 2_000, &sig, now));
        assert!(
            !verify(&key, "core.article", id, 0, 2_000, &sig, 2_001),
            "expired"
        );
        assert!(
            !verify(&key, "core.page", id, 0, 2_000, &sig, now),
            "another type"
        );
        assert!(
            !verify(&key, "core.article", Uuid::now_v7(), 0, 2_000, &sig, now),
            "another item"
        );
        assert!(
            !verify(&key, "core.article", id, 3, 2_000, &sig, now),
            "another revision"
        );
        assert!(
            !verify(&key, "core.article", id, 0, 9_000, &sig, now),
            "extended expiry"
        );
        assert!(
            !verify(&[4u8; 32], "core.article", id, 0, 2_000, &sig, now),
            "another key"
        );
        assert!(
            !verify(&key, "core.article", id, 0, 2_000, "zz", now),
            "not hex"
        );
    }
}
