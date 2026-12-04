//! Site-level operations (admins only).
//!
//! - `POST /site/domain-change {from}`: after `CMS_BASE_URL` points at the new
//!   address, records the move from `from`, queues the link rewrite and starts
//!   redirecting the old host (E04-13). Needs a fresh step-up: it rewrites
//!   every item's rich text.
//! - `GET /site/domain-changes`, `GET /site/domain-changes/{id}`: progress.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::auth::step_up::require_step_up;
use crate::auth::{AuthUser, Role};
use crate::domain;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/site/domain-change", post(start))
        .route("/site/domain-changes", get(list))
        .route("/site/domain-changes/{id}", get(read))
}

fn admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "Only admins can change the site address.",
        ))
    }
}

async fn start(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    admin(&user)?;
    require_step_up(&user)?;
    let from = body
        .get("from")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::field("from", "Give the old site address."))?;
    let change = domain::start(&state, from, Some(user.id)).await?;
    Ok((StatusCode::ACCEPTED, Json(json!(change))))
}

async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    admin(&user)?;
    Ok(Json(json!({ "items": domain::list(&state.pool).await? })))
}

async fn read(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    let change = domain::get(&state.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(json!(change)))
}
