//! `/media` uploads and metadata.

use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::media::{self, MAX_BYTES, MetaChange, integrity};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/media",
            post(upload)
                .layer(DefaultBodyLimit::max(MAX_BYTES + 64 * 1024))
                .get(list),
        )
        .route(
            "/media/integrity",
            get(integrity_latest).post(integrity_run),
        )
        .route("/media/{id}", get(read).patch(update))
        .route("/media/{id}/file", get(file))
        .route("/media/{id}/signed-url", post(signed_url))
}

/// A multipart error, as 413 when the body ran past the limit.
fn multipart_error(e: axum::extract::multipart::MultipartError) -> ApiError {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        media::too_large_error()
    } else {
        ApiError::bad_request(e.body_text())
    }
}

/// Multipart fields: `file` (required), `alt`, `caption`, `title`, `private`
/// (`true`/`false`) (optional). 201 for a new file, 200 when an identical file
/// already existed. A private upload of a file that already exists publicly
/// stays public; the response then has `already_public: true` and a `warning`.
async fn upload(
    user: AuthUser,
    State(state): State<AppState>,
    mut form: Multipart,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let mut file: Option<(String, Vec<u8>)> = None;
    let (mut alt, mut caption, mut title) = (None, None, None);
    let mut private = false;
    while let Some(field) = form.next_field().await.map_err(multipart_error)? {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "file" => {
                let filename = field.file_name().unwrap_or("upload").to_string();
                let bytes = field.bytes().await.map_err(multipart_error)?;
                file = Some((filename, bytes.to_vec()));
            }
            "alt" | "caption" | "title" | "private" => {
                let text = field.text().await.map_err(multipart_error)?;
                match name.as_str() {
                    "alt" => alt = Some(text),
                    "caption" => caption = Some(text),
                    "private" => private = matches!(text.trim(), "true" | "1" | "on"),
                    _ => title = Some(text),
                }
            }
            _ => {}
        }
    }
    let (filename, data) =
        file.ok_or_else(|| ApiError::field("file", "Choose a file to upload."))?;
    let (mut m, created) =
        media::store_with(&state, &data, &filename, Some(user.id), private).await?;
    // A duplicate upload returns the existing record; only someone allowed to edit
    // that record may change its metadata through the upload form (or see it, if
    // it is private).
    let may_edit = created || user.role.can_edit_media(user.id, m.author_id);
    if !may_edit && m.private {
        return Err(ApiError::forbidden("You can't use this file."));
    }
    if may_edit && (alt.is_some() || caption.is_some() || title.is_some()) {
        m = media::update_meta(
            &state.pool,
            m.id,
            alt.as_deref(),
            caption.as_deref(),
            title.as_deref(),
        )
        .await?;
    }
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    let mut body = m.to_api(state.config.base());
    if private && !m.private {
        // The same bytes are already stored as a public file, which keeps its flag.
        body["already_public"] = true.into();
        body["warning"] = "This exact file is already in the library as a public file, so it is public, not private."
            .into();
    }
    Ok((status, Json(body)))
}

#[derive(Deserialize)]
struct ListParams {
    cursor: Option<String>,
    limit: Option<i64>,
}

async fn list(
    user: AuthUser,
    State(state): State<AppState>,
    Query(p): Query<ListParams>,
) -> ApiResult<Json<Value>> {
    let before = match p.cursor.as_deref() {
        Some(c) => {
            let bad = || ApiError::field("cursor", "Invalid cursor.");
            let (at, id) = c.split_once('~').ok_or_else(bad)?;
            Some((
                DateTime::parse_from_rfc3339(at)
                    .map_err(|_| bad())?
                    .to_utc(),
                id.parse::<Uuid>().map_err(|_| bad())?,
            ))
        }
        None => None,
    };
    let limit = p.limit.unwrap_or(30).clamp(1, 100);
    let viewer = media::Viewer {
        id: user.id,
        // Editors and admins may see any private file; authors only their own.
        all: user.role.can_edit_media(user.id, None),
    };
    let mut items = media::list(&state.pool, viewer, before, limit + 1).await?;
    let next = if items.len() > usize::try_from(limit).unwrap_or(30) {
        items.pop();
        items
            .last()
            .map(|m| format!("{}~{}", m.created_at.to_rfc3339(), m.id))
    } else {
        None
    };
    let base = state.config.base();
    let items: Vec<Value> = items.iter().map(|m| m.to_api(base)).collect();
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

async fn read(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let m = visible(&state, &user, id).await?;
    Ok(Json(m.to_api(state.config.base())))
}

/// A private file is visible to its uploader and to editors and admins
/// (the same rule as editing it); a public one to anyone signed in.
async fn visible(state: &AppState, user: &AuthUser, id: Uuid) -> ApiResult<media::Media> {
    let m = media::find(&state.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if m.private && !user.role.can_edit_media(user.id, m.author_id) {
        return Err(ApiError::not_found());
    }
    Ok(m)
}

/// `GET /media/{id}/file`: the file for a signed-in user (private files too).
async fn file(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    req: Request,
) -> ApiResult<Response> {
    let m = visible(&state, &user, id).await?;
    Ok(media::serve_private(&state, &m, req).await)
}

/// `POST /media/{id}/signed-url` `{ "ttl_seconds"? }`: a URL that works
/// without a session until it expires (default 15 minutes, at most a day).
async fn signed_url(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let ttl = match body.get("ttl_seconds") {
        None | Some(Value::Null) => media::SIGNED_URL_TTL,
        Some(v) => v
            .as_i64()
            .filter(|t| (1..=media::SIGNED_URL_MAX_TTL).contains(t))
            .ok_or_else(|| {
                ApiError::field(
                    "ttl_seconds",
                    format!("Use 1 to {} seconds.", media::SIGNED_URL_MAX_TTL),
                )
            })?,
    };
    let m = visible(&state, &user, id).await?;
    let expires = Utc::now().timestamp() + ttl;
    let path = media::signed_path(&state, m.id, expires).map_err(ApiError::internal)?;
    let expires_at = DateTime::from_timestamp(expires, 0).unwrap_or_default();
    Ok(Json(json!({
        "path": path,
        "url": format!("{}{path}", state.config.base()),
        "expires_at": expires_at,
    })))
}

async fn update(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let text = |k: &str| -> ApiResult<Option<String>> {
        match body.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(ApiError::field(k, "Expected text.")),
        }
    };
    let (alt, caption, title) = (text("alt")?, text("caption")?, text("title")?);
    let private = match body.get("private") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(ApiError::field("private", "Expected true or false.")),
    };
    let focal = match body.get("focal") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => {
            let coord = |k: &str| v.get(k).and_then(Value::as_f64).map(|n| n as f32);
            match (coord("x"), coord("y")) {
                (Some(x), Some(y)) => Some(Some((x, y))),
                _ => return Err(ApiError::field("focal", "Expected { x, y } or null.")),
            }
        }
    };
    let existing = media::find(&state.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    // No race between this check and the update: `author_id` is set on insert and
    // never changed afterwards.
    if !user.role.can_edit_media(user.id, existing.author_id) {
        // Someone else's private file doesn't exist as far as this user knows.
        return Err(if existing.private {
            ApiError::not_found()
        } else {
            ApiError::forbidden("You can't edit this file.")
        });
    }
    let m = media::update(
        &state.pool,
        id,
        MetaChange {
            alt: alt.as_deref(),
            caption: caption.as_deref(),
            title: title.as_deref(),
            focal,
            private,
        },
    )
    .await?;
    if m.private {
        // Variants are served without a database lookup, so a file made private
        // must not leave any behind. `revoke` runs after the UPDATE and waits for
        // generations in flight (see `media::variants`).
        media::variants::revoke(&state.config.uploads_dir(), &m.sha256)
            .await
            .map_err(ApiError::internal)?;
    }
    if private.is_some_and(|p| p != existing.private) {
        crate::audit::record(
            &state.pool,
            Some(user.id),
            if m.private {
                "media.make_private"
            } else {
                "media.make_public"
            },
            Some(&format!("media/{}", m.id)),
            json!({}),
        )
        .await?;
    }
    Ok(Json(m.to_api(state.config.base())))
}

fn admin_only(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "Only admins can check media integrity.",
        ))
    }
}

/// `GET /media/integrity`: the newest integrity report (admins).
async fn integrity_latest(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    admin_only(&user)?;
    let report = integrity::latest(&state.pool).await?;
    Ok(Json(json!({ "report": report })))
}

/// `POST /media/integrity`: runs a check now (admins).
async fn integrity_run(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    admin_only(&user)?;
    let report = integrity::run(&state).await.map_err(ApiError::internal)?;
    Ok(Json(json!({ "report": report })))
}
