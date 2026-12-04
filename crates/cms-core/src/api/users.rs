//! The users admin (E02-09). Admins only: editors can't read users (E02-05).
//!
//! - `GET /users`: every account with its role and status.
//! - `POST /users {email, display_name?, role}`: invite. An admin invite needs
//!   a fresh step-up.
//! - `PATCH /users/{id} {role?, display_name?}`: a role change needs a fresh
//!   step-up (PLAN §10.7). Both fields change in one transaction, or neither.
//! - `POST /users/{id}/deactivate`, `POST /users/{id}/reactivate`: need a
//!   fresh step-up. Deactivation revokes sessions and MCP tokens.
//! - `PUT /users/registration {enabled}`: turns public registration (E02-08)
//!   on or off. Audited as `auth.registration_changed`.
//!
//! Every change is audited (`user.invited`, `user.role_changed`,
//! `user.deactivated`, `user.reactivated`).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::accounts;
use crate::audit;
use crate::auth::step_up::require_step_up;
use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::settings;
use crate::state::AppState;
use crate::users;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/users", get(list).post(invite))
        .route("/users/{id}", patch(update))
        .route("/users/{id}/deactivate", post(deactivate))
        .route("/users/{id}/reactivate", post(reactivate))
        .route("/users/registration", put(set_registration))
}

fn require_admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden("Only admins can manage users."))
    }
}

fn parse_role(role: &str) -> ApiResult<Role> {
    Role::parse(role).ok_or_else(|| ApiError::field("role", "Unknown role."))
}

fn parse_id(id: &str) -> ApiResult<Uuid> {
    id.parse().map_err(|_| ApiError::not_found())
}

#[derive(Deserialize)]
struct ListQuery {
    limit: Option<i64>,
}

async fn list(
    user: AuthUser,
    State(state): State<AppState>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let items = users::list(&state.pool, q.limit.unwrap_or(500)).await?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
struct InviteBody {
    email: String,
    #[serde(default)]
    display_name: String,
    role: String,
}

async fn invite(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_admin(&user)?;
    let body: InviteBody = serde_json::from_value(Value::Object(body))
        .map_err(|_| ApiError::bad_request("Send an email address and a role."))?;
    let role = parse_role(&body.role)?;
    if role == Role::Admin {
        require_step_up(&user)?;
    }
    let invited = accounts::invite(&state, &user, &body.email, &body.display_name, role).await?;
    Ok((StatusCode::CREATED, Json(json!(invited))))
}

#[derive(Deserialize)]
struct UpdateBody {
    role: Option<String>,
    display_name: Option<String>,
}

async fn update(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let id = parse_id(&id)?;
    let body: UpdateBody = serde_json::from_value(Value::Object(body))
        .map_err(|_| ApiError::bad_request("Send a role and/or a display_name."))?;
    let role = body.role.as_deref().map(parse_role).transpose()?;
    // Check everything before changing anything.
    if role.is_some() {
        require_step_up(&user)?;
    }
    // One transaction: a refused role change leaves the name unchanged too.
    let updated =
        users::update(&state.pool, user.id, id, body.display_name.as_deref(), role).await?;
    Ok(Json(json!(updated)))
}

async fn deactivate(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    require_step_up(&user)?;
    let updated = users::deactivate(&state.pool, user.id, parse_id(&id)?).await?;
    Ok(Json(json!(updated)))
}

async fn reactivate(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    require_step_up(&user)?;
    let updated = users::reactivate(&state.pool, user.id, parse_id(&id)?).await?;
    Ok(Json(json!(updated)))
}

#[derive(Deserialize)]
struct RegistrationBody {
    enabled: bool,
}

async fn set_registration(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let body: RegistrationBody = serde_json::from_value(Value::Object(body))
        .map_err(|_| ApiError::bad_request("Send enabled: true or false."))?;
    settings::set(
        &state.pool,
        accounts::REGISTRATION_SETTING,
        &json!(body.enabled),
    )
    .await?;
    audit::record(
        &state.pool,
        Some(user.id),
        "auth.registration_changed",
        None,
        json!({ "enabled": body.enabled }),
    )
    .await?;
    Ok(Json(json!({ "registration": body.enabled })))
}
