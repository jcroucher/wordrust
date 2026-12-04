//! `/redirects`: manual redirect rules (E04-10). Editors and admins only.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, patch};
use axum::{Json, Router};
use serde_json::{Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::audit;
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::redirects::{self, RuleInput};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/redirects", get(list).post(create))
        .route("/redirects/{id}", patch(update).delete(delete))
}

fn require_editor(user: &AuthUser) -> ApiResult<()> {
    if user.role.can_manage_terms() {
        Ok(())
    } else {
        Err(ApiError::forbidden("You can't manage redirects."))
    }
}

fn input(body: serde_json::Map<String, Value>) -> ApiResult<RuleInput> {
    serde_json::from_value(Value::Object(body))
        .map_err(|e| ApiError::bad_request(format!("Invalid redirect: {e}")))
}

async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    require_editor(&user)?;
    Ok(Json(
        json!({ "items": redirects::list(&state.pool).await? }),
    ))
}

/// Body: `{ source, match: "exact"|"prefix", target, status_code?: 301|302, note? }`.
async fn create(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_editor(&user)?;
    let rule = input(body)?;
    let mut tx = state.pool.begin().await?;
    let saved = redirects::save(&mut tx, None, &rule, Some(user.id), state.config.base()).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "redirect.create",
        Some(&saved.source),
        json!({ "match": saved.match_kind, "target": saved.target }),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!(saved))))
}

/// Replaces a rule; the body is the whole rule, as for create.
async fn update(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    require_editor(&user)?;
    let rule = input(body)?;
    let mut tx = state.pool.begin().await?;
    let saved =
        redirects::save(&mut tx, Some(id), &rule, Some(user.id), state.config.base()).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "redirect.update",
        Some(&saved.source),
        json!({ "match": saved.match_kind, "target": saved.target }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!(saved)))
}

async fn delete(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    require_editor(&user)?;
    let mut tx = state.pool.begin().await?;
    let rule = redirects::delete(&mut tx, id).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "redirect.delete",
        Some(&rule.source),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
