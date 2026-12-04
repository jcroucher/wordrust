//! `/plugin-conversions` (E16c-08): upload a WordPress plugin, read what its
//! intake found, and record the licensing gate's decision. Admins only.
//!
//! - `POST /plugin-conversions` (multipart, field `plugin`: a .zip) → 201.
//! - `GET /plugin-conversions`, `GET /plugin-conversions/{id}`.
//! - `POST /plugin-conversions/{id}/decision {mode, attest, licence?}`: 403
//!   `licence_blocks_source` when the licence doesn't allow a
//!   source-informed conversion.

use axum::extract::{DefaultBodyLimit, Multipart, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::plugin_conversions::{self as pc, Decision};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/plugin-conversions",
            get(list)
                .post(upload)
                .layer(DefaultBodyLimit::max(pc::MAX_UPLOAD + 64 * 1024)),
        )
        .route("/plugin-conversions/{id}", get(show))
        .route("/plugin-conversions/{id}/decision", post(decide))
        .route(
            "/plugin-conversions/{id}/goldens",
            axum::routing::put(goldens),
        )
        .route("/plugin-conversions/{id}/convert", post(convert))
}

fn require_admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden("Only admins can convert plugins."))
    }
}

async fn upload(
    user: AuthUser,
    State(state): State<AppState>,
    mut form: Multipart,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_admin(&user)?;
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|e| ApiError::field("plugin", e.body_text()))?
    {
        if field.name() != Some("plugin") {
            continue;
        }
        let filename = field.file_name().unwrap_or("plugin.zip").to_string();
        let bytes = field
            .bytes()
            .await
            .map_err(|e| ApiError::field("plugin", e.body_text()))?;
        let c = pc::upload(&state.pool, user.id, &filename, bytes.to_vec()).await?;
        return Ok((StatusCode::CREATED, Json(json!(c))));
    }
    Err(ApiError::field("plugin", "Choose a plugin .zip file."))
}

async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    Ok(Json(
        json!({ "items": pc::list(&state.pool).await?, "attestation": pc::ATTESTATION, "spec_only_licences": pc::SPEC_ONLY_LICENCES }),
    ))
}

async fn show(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let c = pc::find(&state.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(json!(c)))
}

/// `PUT /plugin-conversions/{id}/goldens {files: {"<id>.json": …}}`.
async fn goldens(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let files = body
        .get("files")
        .and_then(Value::as_object)
        .ok_or_else(|| ApiError::field("files", "Send the golden files as an object."))?;
    Ok(Json(json!(
        pc::set_goldens(&state.pool, user.id, id, files).await?
    )))
}

/// `POST /plugin-conversions/{id}/convert`: the change request (202).
async fn convert(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_admin(&user)?;
    let cr = pc::convert(&state, &user, id).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "change_request": cr }))))
}

async fn decide(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let d: Decision = serde_json::from_value(Value::Object(body))
        .map_err(|e| ApiError::bad_request(format!("Invalid decision: {e}")))?;
    Ok(Json(json!(pc::decide(&state.pool, user.id, id, &d).await?)))
}
