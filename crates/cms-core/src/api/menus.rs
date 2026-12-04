//! `/menus` and `/menu-locations` (E04-09). Reading needs a session; changes
//! need an editor or admin.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use serde_json::{Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::audit;
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::menus::{self, MenuItem};
use crate::objects::values::parse_uuid;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/menus", get(list).post(create))
        .route("/menus/{id}", get(read).patch(update).delete(delete))
        .route("/menu-locations", get(locations))
        .route("/menu-locations/{location}", put(assign))
}

fn require_editor(user: &AuthUser) -> ApiResult<()> {
    if user.role.can_manage_terms() {
        Ok(())
    } else {
        Err(ApiError::forbidden("You can't change menus."))
    }
}

fn items_arg(body: &serde_json::Map<String, Value>) -> ApiResult<Option<Vec<MenuItem>>> {
    match body.get("items") {
        None => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| ApiError::field("items", format!("Invalid menu items: {e}"))),
    }
}

async fn list(_user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let items: Vec<Value> = menus::list(&state.pool)
        .await?
        .iter()
        .map(menus::to_json)
        .collect();
    Ok(Json(json!({ "items": items })))
}

async fn read(
    _user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    Ok(Json(menus::to_json(&menus::get(&state.pool, id).await?)))
}

/// Body: `{ name, items? }`.
async fn create(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_editor(&user)?;
    let name = body.get("name").and_then(Value::as_str).unwrap_or_default();
    let items = items_arg(&body)?.unwrap_or_default();
    let mut tx = state.pool.begin().await?;
    let menu = menus::save(&mut tx, &state, None, None, name, &items).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "menu.create",
        Some(&menu.id.to_string()),
        json!({ "name": menu.name }),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(menus::to_json(&menu))))
}

/// Body: `{ version, name?, items? }`; a stale version is a 409.
async fn update(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    require_editor(&user)?;
    let current = menus::get(&state.pool, id).await?;
    let version = body
        .get("version")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| ApiError::field("version", "Send the version you edited."))?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or(current.name);
    let items = items_arg(&body)?.unwrap_or(current.items);
    let mut tx = state.pool.begin().await?;
    let menu = menus::save(&mut tx, &state, Some(id), Some(version), &name, &items).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "menu.update",
        Some(&id.to_string()),
        json!({ "name": menu.name }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(menus::to_json(&menu)))
}

async fn delete(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    require_editor(&user)?;
    let mut tx = state.pool.begin().await?;
    menus::delete(&mut tx, id).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "menu.delete",
        Some(&id.to_string()),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The active theme's locations with their assigned menu:
/// `[{ location, label, menu_id }]`.
async fn locations(_user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let assigned = menus::assignments(&state.pool).await?;
    let items: Vec<Value> = state
        .renderer()
        .menu_locations()
        .into_iter()
        .map(|(location, label)| {
            let menu = assigned.get(&location);
            json!({ "location": location, "label": label, "menu_id": menu })
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

/// Body: `{ menu_id }` (null clears the location).
async fn assign(
    user: AuthUser,
    State(state): State<AppState>,
    Path(location): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    require_editor(&user)?;
    if !state
        .renderer()
        .menu_locations()
        .iter()
        .any(|(l, _)| *l == location)
    {
        return Err(ApiError::not_found());
    }
    let menu = match body.get("menu_id") {
        None | Some(Value::Null) => None,
        Some(v) => Some(parse_uuid(v).map_err(|m| ApiError::field("menu_id", m))?),
    };
    let mut tx = state.pool.begin().await?;
    menus::assign(&mut tx, &location, menu).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "menu.assign",
        Some(&location),
        json!({ "menu_id": menu }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "location": location, "menu_id": menu })))
}
