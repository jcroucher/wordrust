//! Settings screens (E07-08). Admins only.
//!
//! - `GET /settings`: site settings, permalinks and each module's form.
//! - `PATCH /settings {site?, permalinks?}`: title, tagline, time zone,
//!   locale, registration; permalink patterns (items are re-routed, old
//!   public addresses redirect).
//! - `PUT /settings/modules/{id} {key: value}`: a module's settings, checked
//!   against its manifest. Secrets are write-only: the response says only
//!   whether each is set.

use axum::extract::{Path, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde_json::Value;

use super::JsonBody;
use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::site_settings;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/settings", get(read).patch(update))
        .route("/settings/modules/{id}", put(update_module))
}

fn admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden("Only admins can change settings."))
    }
}

async fn read(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    admin(&user)?;
    Ok(Json(site_settings::describe(&state).await?))
}

async fn update(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    Ok(Json(site_settings::update(&state, &user, &body).await?))
}

async fn update_module(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    Ok(Json(
        site_settings::update_module(&state, &user, &id, &body).await?,
    ))
}
