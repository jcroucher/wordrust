//! The Postgres job queue (E08-01).
//!
//! Workers claim jobs with `FOR UPDATE SKIP LOCKED` and hold a lease
//! (`locked_until`). A job whose worker dies is reclaimed once its lease runs
//! out, so delivery is at least once and handlers must be idempotent (module jobs
//! get the job id as their idempotency key). Failures retry with exponential
//! backoff and dead-letter after `max_attempts`.
//!
//! [`JobQueue`] is the seam for evaluating apalis later; [`PgJobQueue`] is the
//! implementation core uses.

pub mod worker;

use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::{PgExecutor, PgPool};
use uuid::Uuid;

pub const DEFAULT_MAX_ATTEMPTS: i32 = 5;

/// Core job names. Module jobs are namespaced by their module id.
pub const DELIVER_EVENT: &str = "core.event.deliver";
pub const SEND_EMAIL: &str = "core.email.send";
/// Publishes scheduled items whose time has come (E04-05).
pub const PUBLISH_SCHEDULED: &str = "core.content.publish_scheduled";
/// Permanently deletes items left in the trash past the retention (E04-07).
pub const PURGE_TRASH: &str = "core.content.purge_trash";

/// Core cron jobs: (name, schedule). Every minute keeps scheduled items within
/// 60 s of their time; the purges run nightly.
pub const CORE_CRON: [(&str, &str); 6] = [
    (PUBLISH_SCHEDULED, "0 * * * * *"),
    (crate::oauth::SWEEP_JOB, "0 */10 * * * *"),
    (PURGE_TRASH, "0 30 3 * * *"),
    (crate::email::PURGE_JOB, "0 45 3 * * *"),
    (crate::forms::PURGE_JOB, "0 50 3 * * *"),
    (crate::commerce::SWEEP_JOB, "0 */10 * * * *"),
];

#[derive(Debug, Clone)]
pub struct NewJob {
    pub name: String,
    /// The owning module; `None` for core jobs.
    pub module: Option<String>,
    pub payload: Vec<u8>,
    /// When to run; `None` means now.
    pub run_at: Option<DateTime<Utc>>,
    pub max_attempts: i32,
    /// A second enqueue with the same key is ignored (cron occurrences, event deliveries).
    pub dedupe_key: Option<String>,
    /// The release whose code the job runs on (E10-09); `None` means the
    /// release active in the database when it's enqueued.
    pub release_id: Option<String>,
}

impl NewJob {
    pub fn new(name: impl Into<String>, payload: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            module: None,
            payload,
            run_at: None,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            dedupe_key: None,
            release_id: None,
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ClaimedJob {
    pub id: Uuid,
    pub name: String,
    pub module: Option<String>,
    pub payload: Vec<u8>,
    /// Including this one.
    pub attempts: i32,
    pub max_attempts: i32,
    /// The release it was created under (E10-09); `None`: before any release.
    pub release_id: Option<String>,
}

/// The status of a job, for tests and the admin.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct JobRow {
    pub id: Uuid,
    pub name: String,
    pub status: String,
    pub attempts: i32,
    pub last_error: Option<String>,
}

/// Enqueues a job. Pass a transaction to make the job part of a larger write.
/// Returns `None` when `dedupe_key` was already used.
/// Renews a running job's lease (a long job calls this while it works, so the
/// lease doesn't run out and hand it to a second worker).
pub async fn extend_lease(pool: &PgPool, id: Uuid, lease: Duration) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE jobs SET locked_until = now() + make_interval(secs => $2)
          WHERE id = $1 AND status = 'running'",
    )
    .bind(id)
    .bind(lease.as_secs_f64())
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn enqueue<'e>(db: impl PgExecutor<'e>, job: NewJob) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(
        "INSERT INTO jobs (id, name, module, payload, run_at, max_attempts, dedupe_key, release_id)
         VALUES ($1, $2, $3, $4, COALESCE($5, now()), $6, $7, COALESCE($8, cms_active_release()::text))
         ON CONFLICT (dedupe_key) DO NOTHING
         RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(&job.name)
    .bind(&job.module)
    .bind(&job.payload)
    .bind(job.run_at)
    .bind(job.max_attempts.max(1))
    .bind(&job.dedupe_key)
    .bind(&job.release_id)
    .fetch_optional(db)
    .await
}

/// The queue operations, behind a trait so another backend can be evaluated.
pub trait JobQueue: Send + Sync {
    /// Claims up to `limit` ready jobs (or jobs whose lease expired) for `worker`.
    fn claim(
        &self,
        worker: &str,
        lease: Duration,
        limit: i64,
    ) -> impl Future<Output = sqlx::Result<Vec<ClaimedJob>>> + Send;
    /// Marks a claimed job done. A no-op if the lease was lost to another worker.
    fn complete(&self, id: Uuid, worker: &str) -> impl Future<Output = sqlx::Result<()>> + Send;
    /// Records a failure: retry after `backoff`, or dead-letter when attempts are used up.
    fn fail(
        &self,
        job: &ClaimedJob,
        worker: &str,
        error: &str,
        backoff: Duration,
    ) -> impl Future<Output = sqlx::Result<()>> + Send;
}

/// Jobs whose name starts with this prefix belong to the `builder` service
/// (E11-01): the cms worker never claims them, and the builder claims only them.
pub const BUILDER_JOB_PREFIX: &str = "builder.";

/// The queue as the cms worker sees it: every job except `builder.*` jobs.
#[derive(Debug, Clone)]
pub struct PgJobQueue {
    pub pool: PgPool,
}

/// The queue as the `builder` service sees it: only `builder.*` jobs. The
/// builder owns the site repo and the sandbox; cms only enqueues for it.
#[derive(Debug, Clone)]
pub struct BuilderJobQueue {
    pub pool: PgPool,
}

/// Claims ready jobs in or out of the builder's namespace.
async fn claim_scoped(
    pool: &PgPool,
    worker: &str,
    lease: Duration,
    limit: i64,
    builder: bool,
) -> sqlx::Result<Vec<ClaimedJob>> {
    sqlx::query_as(
        "WITH next AS (
           SELECT id FROM jobs
            WHERE ((status = 'queued' AND run_at <= now())
                   OR (status = 'running' AND locked_until < now()))
              AND (starts_with(name, $5) = $4)
            ORDER BY run_at, id
            LIMIT $1
            FOR UPDATE SKIP LOCKED
         )
         UPDATE jobs
            SET status = 'running', attempts = jobs.attempts + 1,
                locked_until = now() + make_interval(secs => $2), locked_by = $3
           FROM next
          WHERE jobs.id = next.id
      RETURNING jobs.id, jobs.name, jobs.module, jobs.payload, jobs.attempts, jobs.max_attempts,
                jobs.release_id",
    )
    .bind(limit)
    .bind(lease.as_secs_f64())
    .bind(worker)
    .bind(builder)
    .bind(BUILDER_JOB_PREFIX)
    .fetch_all(pool)
    .await
}

impl JobQueue for BuilderJobQueue {
    async fn claim(
        &self,
        worker: &str,
        lease: Duration,
        limit: i64,
    ) -> sqlx::Result<Vec<ClaimedJob>> {
        claim_scoped(&self.pool, worker, lease, limit, true).await
    }

    async fn complete(&self, id: Uuid, worker: &str) -> sqlx::Result<()> {
        let core = PgJobQueue {
            pool: self.pool.clone(),
        };
        core.complete(id, worker).await
    }

    async fn fail(
        &self,
        job: &ClaimedJob,
        worker: &str,
        error: &str,
        backoff: Duration,
    ) -> sqlx::Result<()> {
        let core = PgJobQueue {
            pool: self.pool.clone(),
        };
        core.fail(job, worker, error, backoff).await
    }
}

impl JobQueue for PgJobQueue {
    async fn claim(
        &self,
        worker: &str,
        lease: Duration,
        limit: i64,
    ) -> sqlx::Result<Vec<ClaimedJob>> {
        claim_scoped(&self.pool, worker, lease, limit, false).await
    }

    async fn complete(&self, id: Uuid, worker: &str) -> sqlx::Result<()> {
        sqlx::query(
            "UPDATE jobs SET status = 'done', finished_at = now(), locked_until = NULL, last_error = NULL
              WHERE id = $1 AND status = 'running' AND locked_by = $2",
        )
        .bind(id)
        .bind(worker)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn fail(
        &self,
        job: &ClaimedJob,
        worker: &str,
        error: &str,
        backoff: Duration,
    ) -> sqlx::Result<()> {
        let dead = job.attempts >= job.max_attempts;
        sqlx::query(
            "UPDATE jobs
                SET status = CASE WHEN $3 THEN 'dead' ELSE 'queued' END,
                    run_at = CASE WHEN $3 THEN run_at ELSE now() + make_interval(secs => $4) END,
                    finished_at = CASE WHEN $3 THEN now() ELSE NULL END,
                    locked_until = NULL, locked_by = NULL, last_error = $5
              WHERE id = $1 AND status = 'running' AND locked_by = $2",
        )
        .bind(job.id)
        .bind(worker)
        .bind(dead)
        .bind(backoff.as_secs_f64())
        .bind(truncate(error, 2000))
        .execute(&self.pool)
        .await?;
        if dead {
            tracing::warn!(job = %job.id, name = %job.name, module = ?job.module, attempts = job.attempts, %error, "job dead-lettered");
        }
        Ok(())
    }
}

/// Exponential backoff: `base × 2^(attempt-1)`, capped at an hour.
pub fn backoff(base: Duration, attempt: i32) -> Duration {
    let exp = attempt.clamp(1, 20) as u32 - 1;
    base.saturating_mul(1u32 << exp.min(16))
        .min(Duration::from_secs(3600))
}

/// Parses a cron expression. Accepts the classic 5-field form (`0 9 * * *`, as
/// documented in manifests) as well as the 6/7-field form with seconds.
pub fn parse_cron(expr: &str) -> Result<cron::Schedule, String> {
    use std::str::FromStr;
    let fields = expr.split_whitespace().count();
    let full = if fields == 5 {
        format!("0 {expr}")
    } else {
        expr.to_string()
    };
    cron::Schedule::from_str(&full).map_err(|e| format!("invalid cron expression “{expr}”: {e}"))
}

/// Jobs by name, newest first (tests and diagnostics).
pub async fn list(pool: &PgPool, name: Option<&str>, limit: i64) -> sqlx::Result<Vec<JobRow>> {
    sqlx::query_as(
        "SELECT id, name, status, attempts, last_error FROM jobs
          WHERE ($1::text IS NULL OR name = $1)
          ORDER BY created_at DESC, id DESC LIMIT $2",
    )
    .bind(name)
    .bind(limit)
    .fetch_all(pool)
    .await
}

fn truncate(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_caps() {
        let base = Duration::from_secs(2);
        assert_eq!(backoff(base, 1), Duration::from_secs(2));
        assert_eq!(backoff(base, 3), Duration::from_secs(8));
        assert_eq!(backoff(base, 40), Duration::from_secs(3600));
    }

    #[test]
    fn cron_accepts_five_and_six_fields() {
        assert!(parse_cron("0 9 * * *").is_ok());
        assert!(parse_cron("*/5 * * * * *").is_ok());
        assert!(parse_cron("every tuesday").is_err());
    }
}
