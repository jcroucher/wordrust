//! Releases and approvals (M0.5 group E):
//!
//! - `GET  /releases`: the timeline (admins).
//! - `GET  /releases/{id}`.
//! - `POST /releases {token, commit_sha?}`: deploy an approved artifact (admins;
//!   the token is the authority). 202 with the release id; the pipeline runs in
//!   the background, poll `GET /releases/{id}`.
//! - `POST /releases/{id}/rollback {reason?}`: repoint to the previous release
//!   (admins, step-up).
//! - `POST /releases/{id}/reactivate {reason?}`: make an earlier release in
//!   the rollback window live again (admins, step-up; E10-06).
//! - `GET  /change-requests/{id}`.
//! - `POST /change-requests/{id}/approve`: mint an approval token (admins,
//!   step-up). The builder and MCP have no session that can do this.
//! - `GET  /schema/cleanup`: deprecated columns physical cleanup could drop,
//!   and what blocks each (admins; E10-10).
//! - `POST /schema/cleanup {type_id, column}`: drop one after a verified
//!   backup (admins, step-up).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::auth::step_up::require_step_up;
use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::releases::{self, DeployOptions, approval, change_requests};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/releases", get(list).post(deploy))
        .route("/releases/{id}", get(show))
        .route("/releases/{id}/rollback", post(rollback))
        .route("/releases/{id}/reactivate", post(reactivate))
        .route("/change-requests/{id}", get(show_change_request))
        .route("/change-requests/{id}/approve", post(approve))
        .route("/schema/cleanup", get(cleanup_candidates).post(cleanup))
}

async fn cleanup_candidates(
    user: AuthUser,
    State(state): State<AppState>,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    let items = releases::cleanup::candidates(&state)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanupBody {
    type_id: String,
    column: String,
}

/// E10-10: always human, admin and step-up (PLAN §10.7).
async fn cleanup(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    require_step_up(&user)?;
    let body: CleanupBody = serde_json::from_value(Value::Object(body))
        .map_err(|_| ApiError::field("column", "Send the type_id and column to drop."))?;
    let dropped =
        releases::cleanup::drop_column(&state, &body.type_id, &body.column, user.id).await?;
    Ok(Json(
        serde_json::to_value(dropped).map_err(ApiError::internal)?,
    ))
}

fn admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden("Only admins can manage releases."))
    }
}

async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    admin(&user)?;
    let mut items = releases::timeline(&state.pool, 100).await?;
    let window = releases::window(&state.pool).await?;
    let ids: Vec<Uuid> = items
        .iter()
        .filter_map(|i| i.get("id").and_then(Value::as_str)?.parse().ok())
        .collect();
    let mut journals = crate::backfill::journals(&state.pool, &ids).await?;
    for item in &mut items {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Uuid>().ok());
        if let Some(obj) = item.as_object_mut() {
            obj.insert(
                "in_window".into(),
                Value::Bool(id.is_some_and(|id| window.contains(&id))),
            );
            let journal = id.and_then(|id| journals.remove(&id)).unwrap_or_default();
            obj.insert("migrations".into(), Value::Array(journal));
        }
    }
    let active = state.release().map(|r| r.id);
    Ok(Json(json!({
        "items": items,
        "active_id": active,
        "rollback_window": releases::window_size(),
    })))
}

async fn show(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    let r = releases::get(&state.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let mut out = serde_json::to_value(r).map_err(ApiError::internal)?;
    let journal = crate::backfill::journals(&state.pool, &[id])
        .await?
        .remove(&id)
        .unwrap_or_default();
    if let Some(obj) = out.as_object_mut() {
        obj.insert("migrations".into(), Value::Array(journal));
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeployBody {
    token: String,
    #[serde(default)]
    commit_sha: Option<String>,
}

async fn deploy(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    admin(&user)?;
    let body: DeployBody = serde_json::from_value(Value::Object(body))
        .map_err(|_| ApiError::field("token", "Send the approval token."))?;
    let id = releases::begin(&state, &body.token, body.commit_sha.as_deref()).await?;
    let bg = state.clone();
    tokio::spawn(async move {
        if let Err(e) = releases::run(&bg, id, &DeployOptions::default()).await {
            tracing::warn!(release = %id, error = %e.message, "deploy failed");
        }
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "release_id": id }))))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RollbackBody {
    #[serde(default)]
    reason: Option<String>,
}

async fn rollback(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    require_step_up(&user)?;
    let reason = rollback_reason(&user, &body)?;
    let active = releases::rollback(&state, id, &reason, Some(user.id)).await?;
    Ok(Json(json!({ "active_id": active })))
}

/// E10-06: roll back (or forward) to any release in the window.
async fn reactivate(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    require_step_up(&user)?;
    let reason = rollback_reason(&user, &body)?;
    let replaced = releases::rollback_to(&state, id, &reason, Some(user.id)).await?;
    Ok(Json(json!({ "active_id": id, "replaced_id": replaced })))
}

fn rollback_reason(user: &AuthUser, body: &[u8]) -> ApiResult<String> {
    let body: RollbackBody = if body.iter().all(u8::is_ascii_whitespace) {
        RollbackBody::default()
    } else {
        serde_json::from_slice(body).map_err(|_| ApiError::field("reason", "Expected text."))?
    };
    let who = if user.display_name.trim().is_empty() {
        user.email.as_str()
    } else {
        user.display_name.as_str()
    };
    Ok(body
        .reason
        .map(|r| r.trim().chars().take(500).collect::<String>())
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| format!("Rolled back by {who}.")))
}

async fn show_change_request(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if !matches!(user.role, Role::Admin | Role::Editor) {
        return Err(ApiError::forbidden("You can't view change requests."));
    }
    let cr = change_requests::get(&state.pool, &id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(serde_json::to_value(cr).map_err(ApiError::internal)?))
}

async fn approve(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    let confirm = super::confirm_purge(&body)?;
    let minted = approval::mint(&state, &user, &id, &confirm).await?;
    Ok(Json(
        serde_json::to_value(minted).map_err(ApiError::internal)?,
    ))
}
