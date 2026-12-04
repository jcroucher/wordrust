//! `/terms/{taxonomy}`: list, create, update and delete terms.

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
use crate::objects::values::parse_uuid;
use crate::state::AppState;
use crate::terms;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/terms/{taxonomy}", get(list).post(create))
        .route("/terms/{taxonomy}/{id}", patch(update).delete(delete))
}

/// Every term of the taxonomy, with `count`: how many items use it.
async fn list(
    _user: AuthUser,
    State(state): State<AppState>,
    Path(taxonomy): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .types()
        .taxonomy(&taxonomy)
        .ok_or_else(ApiError::not_found)?;
    let items = terms::list(&state.pool, &taxonomy).await?;
    let counts = terms::usage_counts(&state.pool, &taxonomy).await?;
    Ok(Json(Value::Array(
        items
            .iter()
            .map(|t| {
                let mut v = term_json(t);
                v["count"] = json!(counts.get(&t.id).copied().unwrap_or(0));
                v
            })
            .collect(),
    )))
}

/// The taxonomy's schema, if the user may manage its terms.
fn managed(
    state: &AppState,
    user: &AuthUser,
    taxonomy: &str,
) -> ApiResult<std::sync::Arc<cms_schema::model::ObjectType>> {
    let tax = state
        .types()
        .taxonomy(taxonomy)
        .cloned()
        .ok_or_else(ApiError::not_found)?;
    if !user.role.can_manage_terms() {
        return Err(ApiError::forbidden("You can't change terms."));
    }
    Ok(tax)
}

fn hierarchical(tax: &cms_schema::model::ObjectType) -> bool {
    tax.taxonomy.as_ref().is_some_and(|t| t.hierarchical)
}

/// `parent_id` from the body: absent, null (top level) or a term id.
fn parent_arg(
    body: &serde_json::Map<String, Value>,
    flat: bool,
) -> ApiResult<Option<Option<Uuid>>> {
    match body.get("parent_id") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => {
            if flat {
                return Err(ApiError::field("parent_id", "This taxonomy is flat."));
            }
            Ok(Some(Some(
                parse_uuid(v).map_err(|m| ApiError::field("parent_id", m))?,
            )))
        }
    }
}

/// Body: `{ name, slug?, description?, parent_id? }`. Returns the existing term
/// when the slug is already used.
async fn create(
    user: AuthUser,
    State(state): State<AppState>,
    Path(taxonomy): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let tax = managed(&state, &user, &taxonomy)?;
    let text = |k: &str| {
        body.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let parent = parent_arg(&body, !hierarchical(&tax))?.flatten();
    let mut conn = state.pool.acquire().await?;
    let term = terms::ensure(
        &mut conn,
        &taxonomy,
        &text("slug"),
        &text("name"),
        &text("description"),
        parent,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(term_json(&term))))
}

/// Body: any of `{ name, slug, description, parent_id }`. A parent that would
/// make a cycle is rejected (422); a taken slug is a 409.
async fn update(
    user: AuthUser,
    State(state): State<AppState>,
    Path((taxonomy, id)): Path<(String, Uuid)>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let tax = managed(&state, &user, &taxonomy)?;
    let text = |k: &str| body.get(k).and_then(Value::as_str).map(str::to_string);
    let changes = terms::TermUpdate {
        name: text("name"),
        slug: text("slug"),
        description: text("description"),
        parent_id: parent_arg(&body, !hierarchical(&tax))?,
    };
    let mut tx = state.pool.begin().await?;
    let term = terms::update(&mut tx, &taxonomy, id, &changes).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "term.update",
        Some(&format!("{taxonomy}/{id}")),
        json!({ "slug": term.slug }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(term_json(&term)))
}

/// Deletes a term; its children move up to its parent.
async fn delete(
    user: AuthUser,
    State(state): State<AppState>,
    Path((taxonomy, id)): Path<(String, Uuid)>,
) -> ApiResult<StatusCode> {
    managed(&state, &user, &taxonomy)?;
    let mut tx = state.pool.begin().await?;
    let term = terms::delete(&mut tx, &taxonomy, id).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "term.delete",
        Some(&format!("{taxonomy}/{id}")),
        json!({ "slug": term.slug }),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A term with `parent` (the admin's name for `parent_id`) and its archive `path`.
fn term_json(t: &terms::Term) -> Value {
    let mut v = json!(t);
    v["parent"] = json!(t.parent_id);
    v["path"] = json!(terms::archive_path(&t.taxonomy, &t.slug));
    v
}
