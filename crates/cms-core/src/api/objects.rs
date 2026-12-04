//! `/objects/{type}` CRUD.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::auth::AuthUser;
use crate::error::ApiResult;
use crate::objects::{self, Actor, ListQuery};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/objects/{type_id}", get(list).post(create))
        .route(
            "/objects/{type_id}/{id}",
            get(read).patch(update).delete(trash),
        )
}

async fn list(
    _user: AuthUser,
    State(state): State<AppState>,
    Path(type_id): Path<String>,
    Query(query): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    let page = objects::list(&state, &type_id, &query).await?;
    Ok(Json(json!(page)))
}

async fn read(
    _user: AuthUser,
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, Uuid)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(objects::get(&state, &type_id, id).await?))
}

async fn create(
    user: AuthUser,
    State(state): State<AppState>,
    Path(type_id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let created = objects::create(&state, &Actor::from(&user), &type_id, &body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn update(
    user: AuthUser,
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, Uuid)>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        objects::update(&state, &Actor::from(&user), &type_id, id, &body).await?,
    ))
}

async fn trash(
    user: AuthUser,
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, Uuid)>,
) -> ApiResult<StatusCode> {
    objects::trash(&state, &Actor::from(&user), &type_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
