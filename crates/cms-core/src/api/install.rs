//! The install wizard (E07-09). No session: these run before any account
//! exists, and only on an empty install (see [`crate::wizard`]).
//!
//! - `GET /install`: `fresh`, `installed` or `populated` (with why it won't run).
//! - `POST /install/key {code}`: the master key and its fingerprint, for backup.
//! - `POST /install {code, site, admin, theme, ai, key_backup}`: finishes the
//!   install and signs the new admin in.

use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::JsonBody;
use crate::auth::session;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::wizard;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/install", get(read).post(complete))
        .route("/install/key", post(key))
}

async fn read(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(wizard::describe(&state).await?))
}

async fn key(State(state): State<AppState>, JsonBody(body): JsonBody) -> ApiResult<Json<Value>> {
    let code = body.get("code").and_then(Value::as_str);
    Ok(Json(wizard::key(&state, code).await?))
}

async fn complete(State(state): State<AppState>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let c: wizard::Completion = serde_json::from_value(Value::Object(body))
        .map_err(|e| ApiError::bad_request(format!("The wizard's answers are incomplete: {e}")))?;
    let done = wizard::complete(&state, c).await?;
    let new = session::create(&state.pool, done.user.id).await?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        session::cookie(&new.token, state.config.secure_cookies())
            .parse()
            .map_err(ApiError::internal)?,
    );
    let body = json!({
        "user": done.user,
        "csrf_token": new.csrf_token,
        "theme_release": done.theme_release,
        "warning": done.warning,
    });
    Ok((headers, Json(body)).into_response())
}
