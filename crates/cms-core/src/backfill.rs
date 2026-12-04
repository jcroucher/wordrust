//! Resumable, idempotent backfills (E10-08, data-model §12.3).
//!
//! A migration's `Backfill` steps are journalled in `migration_runs.backfill`
//! in the same transaction that records the new schema ([`crate::db`]), so
//! they can't be lost by a crash. [`run`] then works through them:
//!
//! - a **batched** step (its SQL has `$1`, the checkpoint id, and `$2`, the
//!   batch size, and returns the ids it updated) runs one batch per
//!   transaction, and the same transaction moves the checkpoint in
//!   `migration_runs.progress`. A killed run loses at most the batch in flight,
//!   which rolled back with it; the next run starts after the last committed
//!   batch. The steps only touch rows that still need it, so running a batch
//!   twice changes nothing.
//! - any other step (validating a constraint, verifying a rename) runs once.
//!
//! Each batch locks the run's row (`FOR UPDATE`), so two runners (two
//! processes resuming after a restart) take turns instead of racing.

use anyhow::Context;
use cms_schema::ddl::Step;
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

/// Rows per batch when `CMS_BACKFILL_BATCH` isn't set (data-model §12.3).
pub const DEFAULT_BATCH: i64 = 1000;

#[derive(Debug, Clone)]
pub struct BackfillOptions {
    /// Rows per batch.
    pub batch_size: i64,
    /// Test hook: stop (as a crash would) after this many committed batches.
    #[doc(hidden)]
    pub stop_after_batches: Option<u64>,
}

impl Default for BackfillOptions {
    fn default() -> Self {
        let batch_size = std::env::var("CMS_BACKFILL_BATCH")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|n: &i64| *n > 0)
            .unwrap_or(DEFAULT_BATCH);
        Self {
            batch_size,
            stop_after_batches: None,
        }
    }
}

/// Returned (as the error) when [`BackfillOptions::stop_after_batches`] stops a
/// run, so callers can treat it as a crash rather than a failure.
#[derive(Debug, thiserror::Error)]
#[error("backfill stopped after {batches} batches (test hook)")]
pub struct Stopped {
    pub batches: u64,
}

/// One journalled step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackfillStep {
    pub sql: String,
    pub batched: bool,
}

/// Where a run is: the step it's on, the checkpoint inside that step, and
/// totals for the admin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub step: usize,
    pub last_id: Option<Uuid>,
    pub rows: i64,
    pub batches: u64,
}

/// The backfill steps of a migration, in order, ready to journal.
pub fn steps(steps: &[Step]) -> Vec<BackfillStep> {
    steps
        .iter()
        .filter_map(|s| match s {
            Step::Backfill(sql) => Some(BackfillStep {
                batched: sql.contains("$1"),
                sql: sql.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// Runs the unfinished backfill of migration run `run_id` to completion and
/// marks the run `done`. A run that's already finished returns at once. On an
/// SQL error the run is marked `failed` with it.
pub async fn run(pool: &PgPool, run_id: Uuid, opts: &BackfillOptions) -> anyhow::Result<()> {
    let mut batches = 0u64;
    loop {
        match batch(pool, run_id, opts.batch_size).await {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(e) => {
                let error = format!("{e:#}");
                sqlx::query(
                    "UPDATE migration_runs SET status = 'failed', error = $2, finished_at = now()
                      WHERE id = $1 AND status = 'running'",
                )
                .bind(run_id)
                .bind(&error)
                .execute(pool)
                .await?;
                return Err(e);
            }
        }
        batches += 1;
        if opts.stop_after_batches == Some(batches) {
            return Err(Stopped { batches }.into());
        }
    }
}

/// One transaction: lock the run, run one batch (or one single step), move the
/// checkpoint. Returns `true` when the run is finished.
async fn batch(pool: &PgPool, run_id: Uuid, batch_size: i64) -> anyhow::Result<bool> {
    let mut tx = pool.begin().await?;
    let row: Option<(String, Option<serde_json::Value>, Option<serde_json::Value>)> =
        sqlx::query_as(
            "SELECT status, backfill, progress FROM migration_runs WHERE id = $1 FOR UPDATE",
        )
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((status, backfill, progress)) = row else {
        anyhow::bail!("migration run {run_id} doesn't exist");
    };
    if status != "running" {
        return Ok(true);
    }
    let steps: Vec<BackfillStep> = match backfill {
        Some(v) => serde_json::from_value(v).context("decoding the journalled backfill")?,
        None => Vec::new(),
    };
    let mut progress: Progress = match progress {
        Some(v) => serde_json::from_value(v).context("decoding the backfill progress")?,
        None => Progress::default(),
    };
    let Some(step) = steps.get(progress.step) else {
        sqlx::query(
            "UPDATE migration_runs SET status = 'done', error = NULL, finished_at = now() WHERE id = $1",
        )
        .bind(run_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        tracing::info!(run = %run_id, rows = progress.rows, "backfill done");
        return Ok(true);
    };
    if step.batched {
        let ids: Vec<Uuid> = sqlx::query_scalar(AssertSqlSafe(step.sql.clone()))
            .bind(progress.last_id.unwrap_or(Uuid::nil()))
            .bind(batch_size)
            .fetch_all(&mut *tx)
            .await
            .with_context(|| format!("backfill step {}", progress.step + 1))?;
        match ids.iter().max() {
            Some(max) => {
                progress.last_id = Some(*max);
                progress.rows += ids.len() as i64;
            }
            None => {
                progress.step += 1;
                progress.last_id = None;
            }
        }
    } else {
        sqlx::raw_sql(AssertSqlSafe(step.sql.clone()))
            .execute(&mut *tx)
            .await
            .with_context(|| format!("backfill step {}", progress.step + 1))?;
        progress.step += 1;
        progress.last_id = None;
    }
    progress.batches += 1;
    sqlx::query("UPDATE migration_runs SET progress = $2 WHERE id = $1")
        .bind(run_id)
        .bind(serde_json::to_value(&progress)?)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(false)
}

/// Unfinished backfills: runs still `running` with a journalled backfill, for
/// `release` (or, with `None`, those applied at startup outside any release),
/// oldest first.
pub async fn unfinished(pool: &PgPool, release: Option<Uuid>) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT id FROM migration_runs
          WHERE status = 'running' AND backfill IS NOT NULL
            AND release_id IS NOT DISTINCT FROM $1
          ORDER BY started_at, id",
    )
    .bind(release)
    .fetch_all(pool)
    .await
}

/// The migration journal of each of `releases`, for the admin: per type, its
/// class and status, and for a backfill the rows copied so far and the step
/// it's on (`steps` total).
pub async fn journals(
    pool: &PgPool,
    releases: &[Uuid],
) -> sqlx::Result<std::collections::HashMap<Uuid, Vec<serde_json::Value>>> {
    let rows: Vec<(Uuid, serde_json::Value)> = sqlx::query_as(
        "SELECT release_id, jsonb_build_object(
                  'type_id', type_id, 'class', class, 'status', status,
                  'from_version', from_version, 'to_version', to_version, 'error', error,
                  'rows', COALESCE((progress->>'rows')::bigint, 0),
                  'step', COALESCE((progress->>'step')::int, 0),
                  'steps', COALESCE(jsonb_array_length(backfill), 0),
                  'started_at', started_at, 'finished_at', finished_at)
           FROM migration_runs WHERE release_id = ANY($1)
          ORDER BY started_at, id",
    )
    .bind(releases)
    .fetch_all(pool)
    .await?;
    let mut out: std::collections::HashMap<Uuid, Vec<serde_json::Value>> = Default::default();
    for (release, journal) in rows {
        out.entry(release).or_default().push(journal);
    }
    Ok(out)
}

/// Finishes every unfinished backfill of `release` (see [`unfinished`]).
pub async fn resume(
    pool: &PgPool,
    release: Option<Uuid>,
    opts: &BackfillOptions,
) -> anyhow::Result<()> {
    for id in unfinished(pool, release).await? {
        tracing::info!(run = %id, "resuming an interrupted backfill");
        run(pool, id, opts).await?;
    }
    Ok(())
}
