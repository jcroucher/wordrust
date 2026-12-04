//! Time-driven status changes: the scheduler that publishes `scheduled` items
//! (E04-05) and the trash purge (E04-07). Both take `now` so tests can move the
//! clock, and both are safe to run on several workers at once.

use chrono::{DateTime, Duration, Utc};
use cms_schema::model::Class;
use serde_json::json;
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use super::read::{load_row, to_api};
use super::shape::Shape;
use super::write::record_revision;
use crate::audit;
use crate::error::ApiResult;
use crate::extension::events;
use crate::settings;
use crate::state::AppState;

/// Items flipped per type and transaction; the next run picks up the rest.
const BATCH: i64 = 100;

/// The trash retention used when the `content.trash_days` setting is missing.
pub const DEFAULT_TRASH_DAYS: i64 = 30;

/// Publishes every `scheduled` item whose `published_at` is at or before `now`:
/// sets its status to `published`, writes a revision and an audit row, and
/// emits `content.<type>.saved@1` and `content.<type>.published@1`, all in one
/// transaction per batch. The status flip is the guard: a row is claimed with
/// `FOR UPDATE SKIP LOCKED` and only while it is still `scheduled`, so a retry
/// or a second worker can't publish (or emit) twice. Returns how many items
/// were published.
pub async fn publish_due(state: &AppState, now: DateTime<Utc>) -> ApiResult<usize> {
    let types = state.types();
    let mut published = 0;
    for ty in types.all() {
        if ty.class != Class::Editorial || types.content(&ty.id).is_none() {
            continue;
        }
        let shape = Shape::of(ty);
        loop {
            let mut tx = state.pool.begin().await?;
            let mut q = QueryBuilder::<Postgres>::new("UPDATE ");
            q.push(&shape.table)
                .push(" t SET status = 'published', version = t.version + 1, updated_at = now() WHERE t.id IN (SELECT s.id FROM ")
                .push(&shape.table)
                .push(" s WHERE s.status = 'scheduled' AND s.published_at <= ")
                .push_bind(now)
                .push(" ORDER BY s.published_at, s.id LIMIT ")
                .push_bind(BATCH)
                .push(" FOR UPDATE SKIP LOCKED) RETURNING t.id");
            let ids: Vec<Uuid> = q.build_query_scalar().fetch_all(&mut *tx).await?;
            for id in &ids {
                let Some(row) = load_row(&mut tx, &shape, *id, false).await? else {
                    continue;
                };
                let api = to_api(&mut tx, state, ty, &row).await?;
                record_revision(&mut tx, &ty.id, *id, &api, None).await?;
                audit::record(
                    &mut *tx,
                    None,
                    "object.publish_scheduled",
                    Some(&format!("{}/{id}", ty.id)),
                    json!({ "published_at": api.get("published_at") }),
                )
                .await?;
                events::object_written(&mut tx, &ty.id, &api, None, false, true).await?;
            }
            tx.commit().await?;
            published += ids.len();
            if (ids.len() as i64) < BATCH {
                break;
            }
        }
    }
    if published > 0 {
        tracing::info!(published, "published scheduled items");
    }
    Ok(published)
}

/// Days items stay in the trash (`content.trash_days`, default 30; 0 = never purge).
pub async fn trash_days(state: &AppState) -> ApiResult<i64> {
    Ok(settings::get(&state.pool, "content.trash_days")
        .await?
        .and_then(|v| v.as_i64())
        .unwrap_or(DEFAULT_TRASH_DAYS)
        .max(0))
}

/// Permanently deletes editorial items that have been in the trash for longer
/// than the retention (`trash_days`). An item's time in the trash counts from
/// its last change (`updated_at`), which trashing sets. Each item goes in its
/// own transaction with its terms, routes (including redirects to it), revisions
/// and autosaves; an item another row still references (`on_delete = restrict`)
/// is skipped and logged. Returns how many items were deleted.
pub async fn purge_trash(state: &AppState, now: DateTime<Utc>) -> ApiResult<usize> {
    let days = trash_days(state).await?;
    if days == 0 {
        return Ok(0);
    }
    let cutoff = now - Duration::days(days);
    let types = state.types();
    let mut purged = 0;
    for ty in types.all() {
        if ty.class != Class::Editorial || types.content(&ty.id).is_none() {
            continue;
        }
        let shape = Shape::of(ty);
        let mut q = QueryBuilder::<Postgres>::new("SELECT t.id FROM ");
        q.push(&shape.table)
            .push(" t WHERE t.status = 'trash' AND t.updated_at < ")
            .push_bind(cutoff)
            .push(" ORDER BY t.updated_at, t.id LIMIT 1000");
        let ids: Vec<Uuid> = q.build_query_scalar().fetch_all(&state.pool).await?;
        for id in ids {
            match purge_one(state, &shape, id, cutoff).await {
                Ok(true) => purged += 1,
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(type_id = %ty.id, %id, error = %e.message, "couldn't purge a trashed item");
                }
            }
        }
    }
    if purged > 0 {
        tracing::info!(purged, "purged trashed items");
    }
    Ok(purged)
}

/// Deletes one trashed item if it is still trashed and old enough.
async fn purge_one(
    state: &AppState,
    shape: &Shape<'_>,
    id: Uuid,
    cutoff: DateTime<Utc>,
) -> ApiResult<bool> {
    let type_id = shape.ty.id.as_str();
    let mut tx = state.pool.begin().await?;
    let mut q = QueryBuilder::<Postgres>::new("DELETE FROM ");
    q.push(&shape.table)
        .push(" t WHERE t.id = ")
        .push_bind(id)
        .push(" AND t.status = 'trash' AND t.updated_at < ")
        .push_bind(cutoff);
    if q.build().execute(&mut *tx).await?.rows_affected() == 0 {
        return Ok(false);
    }
    for sql in [
        "DELETE FROM term_assignments WHERE type = $1 AND object_id = $2",
        "DELETE FROM routes WHERE target_type = $1 AND target_id = $2",
        "DELETE FROM revisions WHERE type = $1 AND object_id = $2",
        "DELETE FROM autosaves WHERE type = $1 AND object_id = $2",
    ] {
        sqlx::query(sql)
            .bind(type_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    audit::record(
        &mut *tx,
        None,
        "object.purge",
        Some(&format!("{type_id}/{id}")),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}
