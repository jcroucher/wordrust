//! `/objects/{type}/{id}/…`: revisions, restore, autosave (E03-11) and preview
//! links (E04-06).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::auth::AuthUser;
use crate::draft_preview;
use crate::error::{ApiError, ApiResult};
use crate::objects::{self, Actor};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/objects/{type_id}/{id}/revisions", get(list))
        .route("/objects/{type_id}/{id}/revisions/{rev}", get(read))
        .route(
            "/objects/{type_id}/{id}/revisions/{rev}/restore",
            post(restore),
        )
        .route(
            "/objects/{type_id}/{id}/autosave",
            get(get_autosave).put(put_autosave).delete(delete_autosave),
        )
        .route("/objects/{type_id}/{id}/preview", post(preview))
}

async fn list(
    _user: AuthUser,
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, Uuid)>,
) -> ApiResult<Json<Value>> {
    let items = objects::list_revisions(&state, &type_id, id).await?;
    Ok(Json(json!({ "items": items })))
}

async fn read(
    _user: AuthUser,
    State(state): State<AppState>,
    Path((type_id, id, rev)): Path<(String, Uuid, i32)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        objects::get_revision(&state, &type_id, id, rev).await?,
    ))
}

fn version(body: &serde_json::Map<String, Value>) -> ApiResult<i64> {
    body.get("version")
        .and_then(Value::as_i64)
        .ok_or_else(|| ApiError::field("version", "Send the version you edited."))
}

/// Body: `{ version }`. Returns the item after the restore.
async fn restore(
    user: AuthUser,
    State(state): State<AppState>,
    Path((type_id, id, rev)): Path<(String, Uuid, i32)>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let version = version(&body)?;
    Ok(Json(
        objects::restore(&state, &Actor::from(&user), &type_id, id, rev, version).await?,
    ))
}

/// The caller's autosave, or 204 when there is none (the normal case when an
/// editor opens an item, so not an error a browser would log).
async fn get_autosave(
    user: AuthUser,
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, Uuid)>,
) -> ApiResult<axum::response::Response> {
    use axum::response::IntoResponse;
    Ok(
        match objects::get_autosave(&state, &Actor::from(&user), &type_id, id).await? {
            Some(a) => Json(a).into_response(),
            None => axum::http::StatusCode::NO_CONTENT.into_response(),
        },
    )
}

/// Body: `{ version, data: { …fields } }`.
async fn put_autosave(
    user: AuthUser,
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, Uuid)>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let version = version(&body)?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| ApiError::field("data", "Send the fields being edited."))?;
    Ok(Json(
        objects::put_autosave(&state, &Actor::from(&user), &type_id, id, version, data).await?,
    ))
}

async fn delete_autosave(
    user: AuthUser,
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, Uuid)>,
) -> ApiResult<StatusCode> {
    objects::content_type(&state, &type_id)?;
    let mut conn = state.pool.acquire().await?;
    objects::clear_autosave(&mut conn, &type_id, id, user.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Body: `{ rev?, ttl_hours? }`. Returns `{ url, path, expires_at }`.
async fn preview(
    user: AuthUser,
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, Uuid)>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let rev = match body.get("rev") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .and_then(|r| i32::try_from(r).ok())
                .filter(|r| *r > 0)
                .ok_or_else(|| ApiError::field("rev", "Invalid revision."))?,
        ),
    };
    let ttl = body
        .get("ttl_hours")
        .and_then(Value::as_i64)
        .map(chrono::Duration::hours);
    Ok(Json(
        draft_preview::mint(&state, &Actor::from(&user), &type_id, id, rev, ttl).await?,
    ))
}
