//! The invalidation listener: `LISTEN cms_cache:<schema>`, the write barrier
//! ([`sync`]), and the clock for scheduled items going public.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;

use cms_schema::model::Class;
use sqlx::postgres::PgListener;
use tokio::sync::{Notify, oneshot};

use super::Caches;
use crate::state::AppState;

/// How long [`sync`] waits for its own notification before giving up and
/// invalidating everything.
const SYNC_TIMEOUT: Duration = Duration::from_secs(1);

/// Write-barrier waiters, and the signal to recompute the next due time.
#[derive(Default)]
pub struct Waiters {
    pending: Mutex<HashMap<u64, oneshot::Sender<()>>>,
    recompute: Notify,
}

pub(crate) fn due_passed(caches: &Caches) {
    caches.waiters.recompute.notify_one();
}

pub(crate) fn spawn(state: AppState) {
    tokio::spawn(listen_loop(state.clone()));
    tokio::spawn(due_loop(state));
}

async fn connect(state: &AppState) -> anyhow::Result<PgListener> {
    let schema: String = sqlx::query_scalar("SELECT current_schema()")
        .fetch_one(&state.pool)
        .await?;
    let mut listener = PgListener::connect_with(&state.pool).await?;
    listener.listen(&format!("cms_cache:{schema}")).await?;
    Ok(listener)
}

async fn listen_loop(state: AppState) {
    let caches = &state.cache;
    let mut backoff = Duration::from_millis(200);
    loop {
        if state.pool.is_closed() {
            return;
        }
        match connect(&state).await {
            Ok(mut listener) => {
                backoff = Duration::from_millis(200);
                // Anything cached before this point may have missed invalidations.
                caches.invalidate_all();
                caches.listening.store(true, Ordering::SeqCst);
                caches.waiters.recompute.notify_one();
                tracing::debug!("cache invalidation listener up");
                // `try_recv` returns None when the connection drops, instead of
                // silently reconnecting and losing what was sent meanwhile.
                while let Ok(Some(n)) = listener.try_recv().await {
                    handle(caches, n.payload());
                }
                caches.listening.store(false, Ordering::SeqCst);
                caches.invalidate_all();
                tracing::warn!(
                    "cache invalidation listener lost: caches bypassed until it is back"
                );
            }
            Err(e) => {
                tracing::warn!(error = %e, "connecting the cache invalidation listener failed")
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(10));
    }
}

fn handle(caches: &Caches, payload: &str) {
    if let Some(token) = payload.strip_prefix("sync:") {
        if let Ok(token) = token.parse::<u64>()
            && let Some(tx) = caches
                .waiters
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&token)
        {
            let _ = tx.send(());
        }
        return;
    }
    caches.inv.invalidate(payload);
    if payload.starts_with("type:") || payload == super::tags::ALL {
        caches.waiters.recompute.notify_one();
    }
}

/// Waits until every invalidation committed before this call has been handled
/// by this process, so a node's next read after its own write is fresh. The
/// barrier is a notification of our own: Postgres delivers notifications in
/// commit order. On timeout everything is invalidated instead.
pub async fn sync(state: &AppState) {
    let caches = &state.cache;
    if !caches.active() {
        return;
    }
    let token: u64 = rand::random();
    let (tx, rx) = oneshot::channel();
    caches
        .waiters
        .pending
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(token, tx);
    let sent = sqlx::query("SELECT pg_notify('cms_cache:' || current_schema(), $1)")
        .bind(format!("sync:{token}"))
        .execute(&state.pool)
        .await;
    let ok = sent.is_ok() && matches!(tokio::time::timeout(SYNC_TIMEOUT, rx).await, Ok(Ok(())));
    if !ok {
        caches
            .waiters
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&token);
        tracing::warn!("cache write barrier timed out: invalidating everything");
        caches.invalidate_all();
    }
}

/// Keeps [`Caches::next_due`] at the next time a `scheduled` item becomes
/// public (visitors see it from `published_at`, before the scheduler job flips
/// its status), so nothing cached before that moment is served after it.
async fn due_loop(state: AppState) {
    let caches = &state.cache;
    loop {
        match next_due(&state).await {
            Ok(Some(at)) => caches.next_due.store(at, Ordering::SeqCst),
            Ok(None) => caches.next_due.store(0, Ordering::SeqCst),
            Err(e) => {
                tracing::warn!(error = %e, "finding the next scheduled item failed");
                // Unknown: treat "now" as due so nothing old is trusted.
                caches
                    .next_due
                    .store(chrono::Utc::now().timestamp_millis(), Ordering::SeqCst);
            }
        }
        tokio::select! {
            () = caches.waiters.recompute.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(60)) => {}
        }
        // Coalesce bursts (an import sends many type tags).
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Unix millis of the earliest future `published_at` of a scheduled item.
async fn next_due(state: &AppState) -> anyhow::Result<Option<i64>> {
    let types = state.types();
    let tables: Vec<String> = types
        .all()
        .iter()
        .filter(|ty| ty.class == Class::Editorial && types.content(&ty.id).is_some())
        .map(|ty| ty.table())
        .collect();
    if tables.is_empty() {
        return Ok(None);
    }
    let union = tables
        .iter()
        .map(|t| {
            format!("SELECT min(published_at) AS at FROM {t} WHERE status = 'scheduled' AND published_at > now()")
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    let sql = format!("SELECT (extract(epoch FROM min(at)) * 1000)::bigint FROM ({union}) d");
    let at: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(&state.pool)
        .await?;
    Ok(at)
}
