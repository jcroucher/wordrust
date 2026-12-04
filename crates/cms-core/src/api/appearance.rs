//! Appearance (E06-10). Admins only, except the section list.
//!
//! - `GET /appearance/themes`: the themes the site can use, with the active one.
//! - `POST /appearance/theme {theme}`: switch themes. Creates and deploys a
//!   release (see [`crate::appearance`]); needs a fresh step-up, which is
//!   what approves it. Returns the release and change request ids.
//! - `POST /appearance/import` (multipart, field `theme`: a .zip): import a
//!   WordPress theme as a change request (E16b-06). Returns `{change_request}`.
//! - `GET /appearance/sections`: the active theme's section types a page's
//!   section-list body may use, with their settings (E04-04). Editors and
//!   admins: it backs the page editor.

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::JsonBody;
use crate::appearance;
use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/appearance/themes", get(list))
        .route("/appearance/theme", post(switch))
        .route("/appearance/sections", get(sections))
        .route(
            "/appearance/import",
            post(import).layer(axum::extract::DefaultBodyLimit::max(
                appearance::MAX_THEME_UPLOAD + 64 * 1024,
            )),
        )
}

async fn sections(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    if !user.role.can_create("core.page") {
        return Err(ApiError::forbidden("Only editors and admins edit pages."));
    }
    Ok(Json(state.renderer().page_sections()))
}

async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    if user.role != Role::Admin {
        return Err(ApiError::forbidden("Only admins can change the theme."));
    }
    Ok(Json(json!({
        "active": appearance::active_id(&state),
        "release": state.release(),
        "items": appearance::available(&state),
    })))
}

async fn switch(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let theme = body
        .get("theme")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::field("theme", "Choose a theme."))?;
    let switched = appearance::switch(&state, &user, theme).await?;
    Ok(Json(json!(switched)))
}

async fn import(
    user: AuthUser,
    State(state): State<AppState>,
    mut form: axum::extract::Multipart,
) -> ApiResult<(axum::http::StatusCode, Json<Value>)> {
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|e| ApiError::field("theme", e.body_text()))?
    {
        if field.name() != Some("theme") {
            continue;
        }
        let filename = field.file_name().unwrap_or("theme.zip").to_string();
        let bytes = field
            .bytes()
            .await
            .map_err(|e| ApiError::field("theme", e.body_text()))?;
        let id = appearance::import_theme(&state, &user, &filename, bytes.to_vec()).await?;
        return Ok((
            axum::http::StatusCode::CREATED,
            Json(json!({ "change_request": id })),
        ));
    }
    Err(ApiError::field("theme", "Choose a theme .zip to upload."))
}
