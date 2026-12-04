//! MCP personal access tokens and the MCP call log (E13-03, E13-04):
//!
//! - `GET    /tokens`: the caller's tokens (never the secret).
//! - `POST   /tokens {name, scopes, role?, expires_in_days?}`: mint one. Needs
//!   a stepped-up session; the plaintext is in the response, once.
//! - `DELETE /tokens/{id}`: revoke (the owner, or an admin). Takes effect on
//!   the next MCP request.
//! - `GET    /mcp/calls?limit=`: recent MCP tool calls from the audit log (admins).
//!
//! These are cookie-session endpoints: a PAT can't call them (or any other
//! REST endpoint), so a token can't mint another token.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::audit;
use crate::auth::step_up::require_step_up;
use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::mcp::{self, tokens};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/tokens", get(list).post(create))
        .route("/tokens/{id}", delete(revoke))
        .route("/mcp/calls", get(calls))
}

async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let items = tokens::list(&state.pool, user.id).await?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    name: String,
    scopes: Vec<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    expires_in_days: Option<i64>,
}

async fn create(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_step_up(&user)?;
    let body: CreateBody = serde_json::from_value(Value::Object(body)).map_err(|_| {
        ApiError::bad_request("Send a name, scopes, and optionally role and expires_in_days.")
    })?;
    let role = body
        .role
        .as_deref()
        .map(|r| Role::parse(r).ok_or_else(|| ApiError::field("role", "Unknown role.")))
        .transpose()?;
    let created = tokens::create(
        &state.pool,
        user.id,
        user.role,
        tokens::NewToken {
            name: &body.name,
            role,
            scopes: tokens::parse_scopes(&body.scopes)?,
            days: body.expires_in_days,
        },
    )
    .await?;
    audit::record(
        &state.pool,
        Some(user.id),
        "mcp.token_created",
        Some(&created.info.id.to_string()),
        json!({ "role": created.info.role, "scopes": created.info.scopes, "expires_at": created.info.expires_at }),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(created).map_err(ApiError::internal)?),
    ))
}

async fn revoke(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let token = tokens::find(&state.pool, id)
        .await?
        .filter(|t| t.user_id == user.id || user.role == Role::Admin)
        .ok_or_else(ApiError::not_found)?;
    if tokens::revoke(&state.pool, token.id).await? {
        audit::record(
            &state.pool,
            Some(user.id),
            "mcp.token_revoked",
            Some(&token.id.to_string()),
            json!({ "owner": token.user_id }),
        )
        .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct CallsQuery {
    limit: Option<i64>,
}

async fn calls(
    user: AuthUser,
    State(state): State<AppState>,
    Query(q): Query<CallsQuery>,
) -> ApiResult<Json<Value>> {
    if user.role != Role::Admin {
        return Err(ApiError::forbidden("Only admins can see MCP activity."));
    }
    let items = mcp::recent_calls(&state, q.limit.unwrap_or(100)).await?;
    Ok(Json(json!({ "items": items })))
}
