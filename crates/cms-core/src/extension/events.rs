//! The event outbox (E08-05).
//!
//! Domain writes call [`emit`] inside their transaction, so a rolled-back write
//! emits nothing. The dispatcher ([`dispatch_pending`]) turns each outbox row into
//! one delivery job per subscriber; a failing listener only retries its own job.
//! Delivery is at least once: subscribers get the event id as their idempotency key.

use serde_json::{Value, json};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use super::registry::{published_event, saved_event};
use crate::jobs::{self, DELIVER_EVENT, NewJob};
use crate::state::AppState;

/// Writes an event to the outbox. Call it with the transaction of the write the
/// event describes.
pub async fn emit<'e>(db: impl PgExecutor<'e>, name: &str, payload: &Value) -> sqlx::Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO event_outbox (id, name, payload) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(name)
        .bind(payload)
        .execute(db)
        .await?;
    Ok(id)
}

/// Emits `content.<type>.saved@1`, plus `content.<type>.published@1` when the
/// object's status just became `published` (`was_public`/`is_public` are about
/// that status). A scheduled item gets its `published@1` from the scheduler
/// when its time comes (`objects::publish_due`), not when it's saved.
pub async fn object_written(
    conn: &mut PgConnection,
    type_id: &str,
    object: &Value,
    actor: Option<Uuid>,
    was_public: bool,
    is_public: bool,
) -> sqlx::Result<()> {
    let payload = json!({
        "type": type_id,
        "id": object.get("id"),
        "version": object.get("version"),
        "status": object.get("status"),
        "actor": actor,
    });
    emit(&mut *conn, &saved_event(type_id), &payload).await?;
    if is_public && !was_public {
        emit(&mut *conn, &published_event(type_id), &payload).await?;
    }
    Ok(())
}

/// The payload of a [`DELIVER_EVENT`] job.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Delivery {
    pub event_id: Uuid,
    pub name: String,
    pub module: String,
    pub payload: Value,
}

/// Moves up to `limit` undispatched outbox rows to delivery jobs, one per
/// subscriber in the registry of the release the event was created under (N or
/// N-1; the current one for older events), each delivery pinned to that release
/// (E10-09). Safe to run on several nodes at once. Returns the number of events
/// dispatched.
pub async fn dispatch_pending(state: &AppState, limit: i64) -> sqlx::Result<usize> {
    let mut tx = state.pool.begin().await?;
    let rows: Vec<(Uuid, String, Value, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, name, payload, release_id FROM event_outbox
          WHERE dispatched_at IS NULL
          ORDER BY created_at, id
          LIMIT $1
          FOR UPDATE SKIP LOCKED",
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    for (id, name, payload, release) in &rows {
        let release = release.map(|r| r.to_string());
        // A rolled-back release's set isn't runnable: use the live registry.
        let registry = state
            .runnable_set(release.as_deref())
            .await?
            .map_or_else(|| state.registry(), |set| set.registry.clone());
        for module in registry.event_subscribers(name) {
            let delivery = Delivery {
                event_id: *id,
                name: name.clone(),
                module: module.clone(),
                payload: payload.clone(),
            };
            let mut job = NewJob::new(
                DELIVER_EVENT,
                serde_json::to_vec(&delivery).unwrap_or_default(),
            );
            job.module = Some(module.clone());
            job.dedupe_key = Some(format!("event:{id}:{module}"));
            job.release_id = release.clone();
            jobs::enqueue(&mut *tx, job).await?;
        }
        sqlx::query("UPDATE event_outbox SET dispatched_at = now() WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(rows.len())
}
