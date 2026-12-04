//! Revisions and autosave (E03-11).
//!
//! Every editorial save already writes a revision (the item in the API shape,
//! see `write.rs`). This module lists and restores them, and keeps one autosave
//! per item and user: a scratch copy that never touches the item, its revisions
//! or its public page. A real save by that user clears it.

use chrono::{DateTime, Utc};
use cms_schema::model::{FieldType, Storage, storage};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::read::load_row;
use super::shape::Shape;
use super::write::{is_deleted, update_in};
use super::{Actor, Writer, content_type};
use crate::audit;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Most revisions listed for one item (retention itself is unlimited).
const LIST_LIMIT: i64 = 500;

/// One row of an item's revision history, newest first.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Revision {
    pub rev: i32,
    pub author_id: Option<Uuid>,
    /// The author's display name, or their email when it is empty.
    pub author_name: Option<String>,
    pub created_at: DateTime<Utc>,
    /// The item's status and version as saved in this revision.
    pub status: Option<String>,
    pub version: Option<i64>,
    pub title: Option<String>,
    /// Set when this revision was made by restoring revision `restored_from`.
    pub restored_from: Option<i32>,
}

/// The item's revisions, newest first. 404 when the type or item is unknown.
pub async fn list_revisions(state: &AppState, type_id: &str, id: Uuid) -> ApiResult<Vec<Revision>> {
    let ty = content_type(state, type_id)?;
    let shape = Shape::of(&ty);
    let mut conn = state.pool.acquire().await?;
    load_row(&mut conn, &shape, id, false)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let title = shape.title.unwrap_or("title");
    Ok(sqlx::query_as(
        "SELECT r.rev, r.author_id,
                NULLIF(coalesce(NULLIF(u.display_name, ''), u.email), '') AS author_name,
                r.created_at, r.data->>'status' AS status,
                (r.data->>'version')::bigint AS version,
                r.data->>$3 AS title, r.restored_from
           FROM revisions r LEFT JOIN users u ON u.id = r.author_id
          WHERE r.type = $1 AND r.object_id = $2
          ORDER BY r.rev DESC LIMIT $4",
    )
    .bind(type_id)
    .bind(id)
    .bind(title)
    .bind(LIST_LIMIT)
    .fetch_all(&mut *conn)
    .await?)
}

/// One revision's saved data (the item in the API shape at that save), plus
/// `rev`, `restored_from` and `revision_created_at`.
pub async fn get_revision(state: &AppState, type_id: &str, id: Uuid, rev: i32) -> ApiResult<Value> {
    content_type(state, type_id)?;
    let row: Option<(Value, Option<i32>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT data, restored_from, created_at FROM revisions
          WHERE type = $1 AND object_id = $2 AND rev = $3",
    )
    .bind(type_id)
    .bind(id)
    .bind(rev)
    .fetch_optional(&state.pool)
    .await?;
    let (mut data, restored_from, created_at) = row.ok_or_else(ApiError::not_found)?;
    if let Some(obj) = data.as_object_mut() {
        obj.insert("rev".into(), json!(rev));
        obj.insert("restored_from".into(), json!(restored_from));
        obj.insert("revision_created_at".into(), json!(created_at));
    }
    Ok(data)
}

/// Restores revision `rev`: its field values are saved over the item as a new
/// version (and so a new revision); history is never rewritten. `version` is
/// the optimistic lock, as for an update. Status and publish date stay as they
/// are now, so restoring never publishes or unpublishes. Terms that no longer
/// exist are dropped. Returns the updated item.
pub async fn restore(
    state: &AppState,
    actor: &Actor,
    type_id: &str,
    id: Uuid,
    rev: i32,
    version: i64,
) -> ApiResult<Value> {
    let ty = content_type(state, type_id)?;
    let mut tx = state.pool.begin().await?;
    let data: Option<Value> = sqlx::query_scalar(
        "SELECT data FROM revisions WHERE type = $1 AND object_id = $2 AND rev = $3",
    )
    .bind(type_id)
    .bind(id)
    .bind(rev)
    .fetch_optional(&mut *tx)
    .await?;
    let data = data.ok_or_else(ApiError::not_found)?;
    let mut input = Map::new();
    for (name, f) in &ty.fields {
        if matches!(storage(&ty, name, f), Storage::Join { .. }) {
            continue;
        }
        let Some(value) = data.get(name) else {
            continue;
        };
        let value = if f.ty == FieldType::Terms {
            existing_terms(&mut tx, value).await?
        } else {
            value.clone()
        };
        input.insert(name.clone(), value);
    }
    input.insert("version".into(), json!(version));
    let api = update_in(&mut tx, state, &Writer::User(actor), type_id, id, &input).await?;
    sqlx::query(
        "UPDATE revisions SET restored_from = $3
          WHERE type = $1 AND object_id = $2
            AND rev = (SELECT max(rev) FROM revisions WHERE type = $1 AND object_id = $2)",
    )
    .bind(type_id)
    .bind(id)
    .bind(rev)
    .execute(&mut *tx)
    .await?;
    audit::record(
        &mut *tx,
        Some(actor.id),
        "object.restore_revision",
        Some(&format!("{type_id}/{id}")),
        json!({ "rev": rev }),
    )
    .await?;
    clear_autosave(&mut tx, type_id, id, actor.id).await?;
    tx.commit().await?;
    Ok(api)
}

/// The term ids in `value` that still exist, in order.
async fn existing_terms(conn: &mut PgConnection, value: &Value) -> ApiResult<Value> {
    let ids: Vec<Uuid> = value
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str()?.parse().ok()).collect())
        .unwrap_or_default();
    let found: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM terms WHERE id = ANY($1)")
        .bind(&ids)
        .fetch_all(conn)
        .await?;
    Ok(json!(
        ids.into_iter()
            .filter(|i| found.contains(i))
            .collect::<Vec<_>>()
    ))
}

/// Saves the actor's autosave of an item: the field values being edited and the
/// version they were edited from. Keys that aren't fields of the type are
/// dropped. Needs the same right as editing the item. Returns the autosave.
pub async fn put_autosave(
    state: &AppState,
    actor: &Actor,
    type_id: &str,
    id: Uuid,
    base_version: i64,
    data: &Map<String, Value>,
) -> ApiResult<Value> {
    let ty = content_type(state, type_id)?;
    let shape = Shape::of(&ty);
    let mut conn = state.pool.acquire().await?;
    let row = load_row(&mut conn, &shape, id, false)
        .await?
        .filter(|r| !is_deleted(r))
        .ok_or_else(ApiError::not_found)?;
    let owner = row
        .get("author_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok());
    if !actor.role.can_edit(actor.id, type_id, owner) {
        return Err(ApiError::forbidden("You can't edit this item."));
    }
    let fields: Map<String, Value> = data
        .iter()
        .filter(|(k, _)| ty.fields.contains_key(*k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let base =
        i32::try_from(base_version).map_err(|_| ApiError::field("version", "Invalid version."))?;
    let (updated_at,): (DateTime<Utc>,) = sqlx::query_as(
        "INSERT INTO autosaves (type, object_id, user_id, base_version, data)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (type, object_id, user_id) DO UPDATE
           SET base_version = EXCLUDED.base_version, data = EXCLUDED.data, updated_at = now()
         RETURNING updated_at",
    )
    .bind(type_id)
    .bind(id)
    .bind(actor.id)
    .bind(base)
    .bind(Value::Object(fields.clone()))
    .fetch_one(&mut *conn)
    .await?;
    Ok(json!({ "data": fields, "base_version": base, "updated_at": updated_at }))
}

/// The actor's autosave of an item, if any.
pub async fn get_autosave(
    state: &AppState,
    actor: &Actor,
    type_id: &str,
    id: Uuid,
) -> ApiResult<Option<Value>> {
    content_type(state, type_id)?;
    let row: Option<(Value, i32, DateTime<Utc>)> = sqlx::query_as(
        "SELECT data, base_version, updated_at FROM autosaves
          WHERE type = $1 AND object_id = $2 AND user_id = $3",
    )
    .bind(type_id)
    .bind(id)
    .bind(actor.id)
    .fetch_optional(&state.pool)
    .await?;
    Ok(row.map(|(data, base_version, updated_at)| {
        json!({ "data": data, "base_version": base_version, "updated_at": updated_at })
    }))
}

/// Drops `user`'s autosave of an item (after they saved it, or on request).
pub async fn clear_autosave(
    conn: &mut PgConnection,
    type_id: &str,
    id: Uuid,
    user: Uuid,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM autosaves WHERE type = $1 AND object_id = $2 AND user_id = $3")
        .bind(type_id)
        .bind(id)
        .bind(user)
        .execute(conn)
        .await?;
    Ok(())
}
