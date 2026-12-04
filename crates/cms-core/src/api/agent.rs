//! The AI agent's change requests (E12-04, E12-08, E12-09, E09d-04):
//!
//! - `GET  /change-requests`: the list (admins and editors).
//! - `GET  /agent/status`: whether the agent can take requests (admins and
//!   editors; [`agent::status`]).
//! - `POST /change-requests {message, scope?: {template, cms_id}}`: chat → a
//!   new change request (admins). With `scope`, it's the visual editor's
//!   "Ask AI about this" (E16a-11), limited to that element's files.
//! - `DELETE /change-requests/{id}/scope`: widen a scoped change request.
//! - `GET  /change-requests/{id}/card`: plan, conversation, checks, diff,
//!   preview, release.
//! - `POST /change-requests/{id}/messages {message}`: answer the agent.
//! - `POST /change-requests/{id}/plan/approve {comments?}`
//! - `POST /change-requests/{id}/plan/revise {comments}`
//! - `POST /change-requests/{id}/request-changes {feedback}`
//! - `POST /change-requests/{id}/approve-deploy`: admin + step-up; mints the
//!   approval, the builder merges, the deployer releases.
//! - `POST /change-requests/{id}/resume`, `POST /change-requests/{id}/discard`.
//! - `POST /change-requests/{id}/crates/{name}/approve`: put a crate the
//!   agent asked for on the allow-list (E12-14).
//! - `POST /change-requests/{id}/budget {usd}`: raise a paused change's
//!   budget (E12-11).
//! - `POST /change-requests/{id}/accept-perf {reason}`: admin + step-up;
//!   accepts a perf regression for the latest checked commit (E11-11).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Map, Value, json};

use super::JsonBody;
use crate::agent;
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/agent/status", get(status))
        .route("/change-requests", get(list).post(create))
        .route("/change-requests/{id}/card", get(card))
        .route(
            "/change-requests/{id}/scope",
            axum::routing::delete(widen_scope),
        )
        .route("/change-requests/{id}/messages", post(message))
        .route("/change-requests/{id}/plan/approve", post(approve_plan))
        .route("/change-requests/{id}/plan/revise", post(revise_plan))
        .route(
            "/change-requests/{id}/request-changes",
            post(request_changes),
        )
        .route("/change-requests/{id}/approve-deploy", post(approve_deploy))
        .route("/change-requests/{id}/resume", post(resume))
        .route("/change-requests/{id}/discard", post(discard))
        .route("/change-requests/{id}/accept-perf", post(accept_perf))
        .route("/change-requests/{id}/budget", post(raise_budget))
        .route(
            "/change-requests/{id}/crates/{name}/approve",
            post(approve_crate),
        )
}

async fn approve_crate(
    user: AuthUser,
    State(state): State<AppState>,
    Path((id, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(agent::approve_crate(&state, &user, &id, &name).await?))
}

async fn raise_budget(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let usd = body
        .get("usd")
        .and_then(Value::as_f64)
        .ok_or_else(|| ApiError::field("usd", "Enter a budget in dollars."))?;
    Ok(Json(agent::raise_budget(&state, &user, &id, usd).await?))
}

async fn accept_perf(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::field("reason", "Say why the slowdown is acceptable."))?;
    Ok(Json(agent::accept_perf(&state, &user, &id, reason).await?))
}

fn text(body: &Map<String, Value>, field: &str) -> ApiResult<String> {
    body.get(field)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| ApiError::field(field, "Write a message."))
}

/// An optional body: empty, or a JSON object.
fn optional_body(bytes: &[u8]) -> ApiResult<Map<String, Value>> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice(bytes) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(ApiError::bad_request("Expected a JSON object.")),
    }
}

async fn status(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    agent::require_viewer(&user)?;
    Ok(Json(json!(agent::status::get(&state.pool).await?)))
}

async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    agent::require_viewer(&user)?;
    let items = agent::list(&state.pool, 100).await?;
    Ok(Json(json!({ "items": items })))
}

async fn create(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let message = text(&body, "message")?;
    let cr = match body.get("scope") {
        Some(scope) => {
            let field = |k: &str| {
                scope.get(k).and_then(Value::as_str).ok_or_else(|| {
                    ApiError::field("scope", "Give the template and the element's cms_id.")
                })
            };
            agent::create_scoped(
                &state,
                &user,
                &message,
                field("template")?,
                field("cms_id")?,
            )
            .await?
        }
        None => agent::create_from_chat(&state, &user, &message).await?,
    };
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(cr).map_err(ApiError::internal)?),
    ))
}

async fn widen_scope(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let cr = agent::widen_scope(&state, &user, &id).await?;
    Ok(Json(serde_json::to_value(cr).map_err(ApiError::internal)?))
}

async fn card(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    agent::require_viewer(&user)?;
    Ok(Json(agent::card(&state, &id).await?))
}

async fn message(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    agent::send_message(&state, &user, &id, &text(&body, "message")?).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn approve_plan(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    let body = optional_body(&body)?;
    let comments = body.get("comments").and_then(Value::as_str);
    agent::approve_plan(&state, &user, &id, comments).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn revise_plan(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    agent::revise_plan(&state, &user, &id, &text(&body, "comments")?).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn request_changes(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    agent::request_changes(&state, &user, &id, &text(&body, "feedback")?).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn approve_deploy(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let confirm = super::confirm_purge(&body)?;
    let out = agent::approve_and_deploy(&state, &user, &id, &confirm).await?;
    Ok((StatusCode::ACCEPTED, Json(out)))
}

async fn resume(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    agent::resume(&state, &user, &id).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn discard(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    agent::discard(&state, &user, &id).await?;
    Ok(Json(json!({ "ok": true })))
}
