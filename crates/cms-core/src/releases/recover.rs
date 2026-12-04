//! Startup recovery (E10-07) and keeping other processes on the active release.

use std::time::Duration;

use serde_json::json;
use sqlx::postgres::PgListener;
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::deploy::{DeployOptions, TRY_LOCK_DEPLOY, UNLOCK_DEPLOY, boot_set, set_for};
use super::monitor::{self, MonitorConfig};
use crate::audit;
use crate::error::ApiResult;
use crate::state::AppState;

/// Run once at startup, before serving:
///
/// 1. Releases a crashed deploy left in `pending`…`verifying` are marked
///    `failed` (unless another process is deploying right now). They never
///    became active; any migrations they applied are expand-only and harmless.
///    The exception is a release stopped mid-backfill (1b, [`recover_with`]).
/// 2. The active release is loaded. If it can't be (its artifact is missing or
///    fails verification), it's rolled back to the release before it, and so
///    on, so the pointer always names something that runs.
/// 3. A release activated less than a monitor window ago is watched again
///    (by [`sync_active`]).
pub async fn recover(state: &AppState) -> anyhow::Result<()> {
    recover_with(state, &DeployOptions::default()).await?;
    Ok(())
}

/// [`recover`], returning the resumed deploys (step 1b) so a caller can wait
/// for them; `opts` is what they run with.
///
/// 1b. A release interrupted while `migrating` whose journal has an unfinished
///     backfill (E10-08) isn't failed: its backfill is resumable, so the
///     deploy is resumed ([`super::deploy::resume`]) in the background, and
///     the release goes live once the backfill and the remaining steps pass.
///     The previous release serves meanwhile.
pub async fn recover_with(
    state: &AppState,
    opts: &DeployOptions,
) -> anyhow::Result<Vec<(Uuid, JoinHandle<ApiResult<()>>)>> {
    let resumable = fail_interrupted(state).await?;
    let resumed = resumable
        .into_iter()
        .map(|id| {
            let (state, opts) = (state.clone(), opts.clone());
            let task = tokio::spawn(async move {
                let result = super::deploy::resume(&state, id, &opts).await;
                if let Err(e) = &result {
                    tracing::error!(release = %id, error = %e.message, "resumed release failed");
                }
                result
            });
            (id, task)
        })
        .collect();
    sync_active(state).await?;
    Ok(resumed)
}

/// Fails interrupted releases, except those that can be resumed, whose ids
/// it returns.
async fn fail_interrupted(state: &AppState) -> anyhow::Result<Vec<Uuid>> {
    let mut conn = state.pool.acquire().await?;
    let locked: bool = sqlx::query_scalar(TRY_LOCK_DEPLOY)
        .fetch_one(&mut *conn)
        .await?;
    if !locked {
        // Another process is deploying; its rows aren't interrupted.
        return Ok(Vec::new());
    }
    let resumable: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.id FROM releases r
          WHERE r.status = 'migrating'
            AND EXISTS (SELECT 1 FROM migration_runs m
                         WHERE m.release_id = r.id AND m.status = 'running'
                           AND m.backfill IS NOT NULL)
          ORDER BY r.created_at",
    )
    .fetch_all(&mut *conn)
    .await?;
    let failed: Vec<(Uuid, String)> = sqlx::query_as(
        "UPDATE releases
            SET failure = 'Interrupted while ' || status || ' (the process stopped); never activated.',
                status = 'failed', updated_at = now()
          WHERE status IN ('pending', 'migrating', 'compiling', 'verifying')
            AND NOT (id = ANY($1))
          RETURNING id, failure",
    )
    .bind(&resumable)
    .fetch_all(&mut *conn)
    .await?;
    sqlx::query(UNLOCK_DEPLOY).execute(&mut *conn).await?;
    for (id, why) in failed {
        tracing::warn!(release = %id, "{why}");
        audit::record(
            &state.pool,
            None,
            "release.failed",
            Some(&id.to_string()),
            json!({ "reason": why }),
        )
        .await?;
    }
    Ok(resumable)
}

/// Makes the in-memory set match the release the database names as active.
/// Called at startup, on `NOTIFY cms_release`, and after the listener
/// reconnects (it may have missed notifications).
pub async fn sync_active(state: &AppState) -> anyhow::Result<()> {
    // A deploy in this process notifies before it swaps; waiting for it means
    // the swap has happened by the time we compare.
    let _local = state.deploy_lock.lock().await;
    loop {
        let active = super::active(&state.pool).await?;
        let live = state.release().map(|r| r.id);
        match active {
            None => {
                if live.is_some() {
                    crate::extension::lifecycle::switch(state, boot_set(state)).await;
                    tracing::info!("no active release; running the boot configuration");
                }
                return Ok(());
            }
            Some(row) if live == Some(row.id) => return Ok(()),
            Some(row) => match set_for(state, &row).await {
                Ok(set) => {
                    crate::extension::lifecycle::switch(state, set).await;
                    tracing::info!(release = %row.id, commit = %row.commit_sha, "loaded the active release");
                    watch_if_recent(state, &row);
                    return Ok(());
                }
                Err(e) => {
                    let reason = format!("Couldn't be loaded at startup: {e:#}");
                    tracing::error!(release = %row.id, %reason, "rolling back");
                    repoint_past(state, &row, &reason).await?;
                    // Loop: load whatever is active now.
                }
            },
        }
    }
}

/// Releases activated by another process (or before a restart) less than a
/// monitor window ago are watched here for the rest of their window.
fn watch_if_recent(state: &AppState, row: &super::Release) {
    let Some(at) = row.activated_at else { return };
    let config = MonitorConfig::from_env();
    let age = (chrono::Utc::now() - at).to_std().unwrap_or_default();
    if age < config.window {
        let remaining = MonitorConfig {
            window: config.window - age,
            ..config
        };
        monitor::spawn(state.clone(), row.id, Default::default(), remaining);
    }
}

/// Marks `row` rolled back and its previous release active, in the database
/// only (the caller loads the result).
async fn repoint_past(state: &AppState, row: &super::Release, reason: &str) -> anyhow::Result<()> {
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE releases SET status = 'rolled_back', rollback_reason = $2, deactivated_at = now(),
                updated_at = now()
          WHERE id = $1 AND status = 'active'",
    )
    .bind(row.id)
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    if let Some(prev) = row.previous_id {
        sqlx::query(
            "UPDATE releases SET status = 'active', activated_at = now(), deactivated_at = NULL,
                    updated_at = now()
              WHERE id = $1",
        )
        .bind(prev)
        .execute(&mut *tx)
        .await?;
    }
    audit::record(
        &mut *tx,
        None,
        "release.rollback",
        Some(&row.id.to_string()),
        json!({ "reason": reason, "to": row.previous_id, "automatic": true }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Follows `NOTIFY cms_release` so every process serves the active release
/// (deploys and rollbacks made by another process, or by `cms release`).
pub fn listen(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut backoff = Duration::from_millis(500);
        loop {
            match PgListener::connect_with(&state.pool).await {
                Ok(mut listener) => {
                    if let Err(e) = listener.listen("cms_release").await {
                        tracing::warn!(error = %e, "LISTEN cms_release failed");
                    } else {
                        backoff = Duration::from_millis(500);
                        // We may have missed notifications while disconnected.
                        if let Err(e) = sync_active(&state).await {
                            tracing::error!(error = %e, "syncing the active release failed");
                        }
                        while listener.recv().await.is_ok() {
                            if let Err(e) = sync_active(&state).await {
                                tracing::error!(error = %e, "syncing the active release failed");
                            }
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "connecting the release listener failed"),
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(30));
        }
    })
}
