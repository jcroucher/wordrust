//! The visual editor (M6, E16a-04). Admins only.
//!
//! - `GET /editor`: the active theme as the editor shows it, with the
//!   admin's draft laid over it (`theme`, `templates`, `types`, `tokens`,
//!   `overrides`, `breakpoints`, `orphans`, `properties`, `stylesheet`,
//!   `live_files`), plus `draft` (or `null`) and `release`.
//! - `PUT /editor/draft {files, revision?}`: saves the draft after checking
//!   the theme loads with it (422 on `files` otherwise); 409 `draft_changed`
//!   when `revision` isn't the stored one. Returns `{draft, view}`.
//! - `DELETE /editor/draft`: discards it.
//! - `POST /editor/publish {revision}`: publishes the draft as one theme
//!   release and one repo commit; needs a fresh step-up (which approves it).
//!
//! The canvas is `GET /_cms/editor/preview/<template>` ([`crate::editor`]).

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::JsonBody;
use crate::auth::AuthUser;
use crate::editor::{self, Files};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/editor", get(show))
        .route("/editor/draft", axum::routing::put(save).delete(discard))
        .route("/editor/publish", axum::routing::post(publish))
}

async fn show(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    editor::require_admin(&user)?;
    let draft = editor::get(&state, user.id).await?;
    let files = draft.as_ref().map(|d| d.files.clone()).unwrap_or_default();
    // A draft that no longer loads (the live theme changed under it) is still
    // shown, over the live theme, so it can be discarded.
    let (view, problem) = match editor::view(&state, &files) {
        Ok(v) => (v, None),
        Err(e) => (editor::view(&state, &Files::new())?, Some(e.message)),
    };
    Ok(Json(json!({
        "view": view,
        "draft": draft,
        "draft_problem": problem,
        "release": editor::base_release(&state),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveBody {
    files: Files,
    revision: Option<i32>,
}

async fn save(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    editor::require_admin(&user)?;
    let body: SaveBody = serde_json::from_value(Value::Object(body))
        .map_err(|e| ApiError::field("files", e.to_string()))?;
    let draft = editor::save(&state, user.id, body.files, body.revision).await?;
    let files = draft.as_ref().map(|d| d.files.clone()).unwrap_or_default();
    Ok(Json(
        json!({ "draft": draft, "view": editor::view(&state, &files)? }),
    ))
}

async fn discard(user: AuthUser, State(state): State<AppState>) -> ApiResult<StatusCode> {
    editor::require_admin(&user)?;
    editor::discard(&state, user.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn publish(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let revision = body
        .get("revision")
        .and_then(Value::as_i64)
        .and_then(|r| i32::try_from(r).ok())
        .ok_or_else(|| ApiError::field("revision", "Give the draft's revision."))?;
    let published = editor::publish(&state, &user, revision).await?;
    Ok(Json(json!(published)))
}
