//! `GET /updates` (admins): whether a newer core release exists, with its
//! notes and the upgrade instructions (E07-11). Notify only.

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::updates::{self, UpdateConfig};

pub fn router() -> Router<AppState> {
    Router::new().route("/updates", get(status))
}

async fn status(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    if user.role != Role::Admin {
        return Err(ApiError::forbidden("Only admins see core updates."));
    }
    let config = UpdateConfig::from_config(&state.config);
    let status = updates::status(&config, env!("CARGO_PKG_VERSION")).await;
    Ok(Json(json!(status)))
}
