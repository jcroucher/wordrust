//! The site's Git remote (E09c-03), admins only:
//!
//! - `GET    /site/remote`: the remote, whether a credential is set, recent runs.
//! - `PUT    /site/remote {url, branch?, push_on_release?, credential?}`: step-up.
//! - `DELETE /site/remote`: step-up.
//! - `POST   /site/remote/push`: push `main` now.
//! - `POST   /site/remote/pull`: fetch; new commits open an external change
//!   request (E09c-04), never a release.
//! - `POST   /site/trusted-main`: step-up; accept the repo's current `main` as
//!   the builder's (when it refuses because it can't tell what it made).

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::JsonBody;
use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::remote;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/site/remote", get(read).put(configure).delete(remove))
        .route("/site/remote/push", post(push))
        .route("/site/remote/pull", post(pull))
        .route("/site/trusted-main", post(retrust))
}

async fn retrust(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(remote::retrust_main(&state, &user).await?))
}

async fn read(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    if user.role != Role::Admin {
        return Err(ApiError::forbidden(
            "Only admins can manage the Git remote.",
        ));
    }
    Ok(Json(remote::status(&state).await?))
}

async fn configure(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        remote::configure(&state, &user, &Value::Object(body)).await?,
    ))
}

async fn remove(user: AuthUser, State(state): State<AppState>) -> ApiResult<StatusCode> {
    remote::remove(&state, &user).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn push(
    user: AuthUser,
    State(state): State<AppState>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let run = remote::request_push(&state, Some(&user)).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "run": run }))))
}

async fn pull(
    user: AuthUser,
    State(state): State<AppState>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    Ok((
        StatusCode::ACCEPTED,
        Json(remote::request_pull(&state, &user).await?),
    ))
}
