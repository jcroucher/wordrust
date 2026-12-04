//! The job worker: schedules cron occurrences, dispatches the event outbox, then
//! claims and runs ready jobs. `cms serve --role jobs|all` runs it in the
//! background; tests drive it step by step with [`Worker::tick`].

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use serde_json::Value;
use tokio::sync::watch;
use tokio::task::JoinSet;
use uuid::Uuid;

use super::{
    CORE_CRON, ClaimedJob, DELIVER_EVENT, JobQueue, NewJob, PUBLISH_SCHEDULED, PURGE_TRASH,
    PgJobQueue, SEND_EMAIL, backoff, parse_cron,
};
use crate::email;
use crate::extension::codec::json_to_cbor;
use crate::extension::events::{self, Delivery};
use crate::extension::{Invocation, InvocationKind, Outcome};
use crate::state::{AppState, Extensions};

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// Jobs run at the same time by one worker.
    pub concurrency: i64,
    /// Sleep between polls when there was nothing to do.
    pub poll_interval: Duration,
    /// How long a claimed job is reserved before another worker may reclaim it.
    pub lease: Duration,
    /// First retry delay; doubles per attempt.
    pub retry_base: Duration,
    /// Outbox rows dispatched per tick.
    pub dispatch_batch: i64,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            concurrency: 8,
            poll_interval: Duration::from_millis(500),
            lease: Duration::from_secs(300),
            retry_base: Duration::from_secs(5),
            dispatch_batch: 100,
        }
    }
}

/// What one [`Worker::tick`] did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TickReport {
    pub scheduled: usize,
    pub dispatched: usize,
    pub ran: usize,
    pub failed: usize,
}

pub struct Worker {
    state: AppState,
    queue: PgJobQueue,
    id: String,
    config: WorkerConfig,
}

impl Worker {
    pub fn new(state: AppState, config: WorkerConfig) -> Self {
        let queue = PgJobQueue {
            pool: state.pool.clone(),
        };
        Self {
            state,
            queue,
            id: format!("worker-{}", Uuid::now_v7()),
            config,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Runs until `stop` becomes true. Errors are logged and the loop continues,
    /// so a database blip doesn't kill the worker.
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        tracing::info!(worker = %self.id, "job worker started");
        loop {
            if *stop.borrow() {
                break;
            }
            let idle = match self.tick().await {
                Ok(r) => r.ran == 0 && r.dispatched == 0,
                Err(e) => {
                    tracing::error!(worker = %self.id, error = %e, "job worker tick failed");
                    true
                }
            };
            if idle {
                tokio::select! {
                    _ = tokio::time::sleep(self.config.poll_interval) => {}
                    _ = stop.changed() => {}
                }
            }
        }
        tracing::info!(worker = %self.id, "job worker stopped");
    }

    /// One pass: schedule cron jobs, dispatch the outbox, run a batch of ready jobs.
    pub async fn tick(&self) -> sqlx::Result<TickReport> {
        let scheduled = schedule_cron(&self.state).await?;
        let dispatched = events::dispatch_pending(&self.state, self.config.dispatch_batch).await?;
        let claimed = self
            .queue
            .claim(&self.id, self.config.lease, self.config.concurrency)
            .await?;
        let mut report = TickReport {
            scheduled,
            dispatched,
            ..TickReport::default()
        };
        let mut set = JoinSet::new();
        for job in claimed {
            let modules = match pick_set(&self.state, &job).await? {
                Ok(modules) => modules,
                Err(error) => {
                    // No loaded release can run it: dead-letter now, retries
                    // can't help (releases §5).
                    report.ran += 1;
                    report.failed += 1;
                    tracing::warn!(job = %job.id, name = %job.name, module = ?job.module, %error, "job dead-lettered");
                    let last = ClaimedJob {
                        attempts: job.max_attempts,
                        ..job
                    };
                    self.queue
                        .fail(&last, &self.id, &error, Duration::ZERO)
                        .await?;
                    continue;
                }
            };
            let state = self.state.clone();
            set.spawn(async move {
                let result = execute(&state, &modules, &job).await;
                (job, result)
            });
        }
        while let Some(joined) = set.join_next().await {
            let Ok((job, result)) = joined else {
                // A panicking handler leaves its job running; the lease reclaims it.
                report.failed += 1;
                continue;
            };
            report.ran += 1;
            match result {
                Ok(()) => self.queue.complete(job.id, &self.id).await?,
                Err(error) => {
                    report.failed += 1;
                    tracing::warn!(job = %job.id, name = %job.name, module = ?job.module, attempt = job.attempts, %error, "job failed");
                    let delay = backoff(self.config.retry_base, job.attempts);
                    self.queue.fail(&job, &self.id, &error, delay).await?;
                }
            }
        }
        Ok(report)
    }
}

/// Starts a worker in the background. Send `true` on the returned sender to stop it.
pub fn spawn(
    state: AppState,
    config: WorkerConfig,
) -> (watch::Sender<bool>, tokio::task::JoinHandle<()>) {
    let (tx, rx) = watch::channel(false);
    let handle = tokio::spawn(Worker::new(state, config).run(rx));
    (tx, handle)
}

/// The loaded set a module job (or event delivery) runs on (E10-09,
/// releases §5): the set of the release it was created under, N or N-1. A job
/// from an older release (or one this process never loaded) runs on N if N
/// still has it: the same job declared by the same module, or the module still
/// subscribed to the same event (`name@major`). Otherwise it can't run, and
/// the error says why. Core jobs always run on N. A release that was rolled
/// back counts as unloaded even though its set stays in memory
/// ([`AppState::runnable_set`]): its code never runs again.
async fn pick_set(
    state: &AppState,
    job: &ClaimedJob,
) -> sqlx::Result<Result<Arc<Extensions>, String>> {
    let Some(module) = &job.module else {
        return Ok(Ok(state.active()));
    };
    if let Some(set) = state.runnable_set(job.release_id.as_deref()).await? {
        return Ok(Ok(set));
    }
    let active = state.active();
    let (still, what) = if job.name == DELIVER_EVENT {
        let event = serde_json::from_slice::<Delivery>(&job.payload)
            .map(|d| d.name)
            .unwrap_or_default();
        let still = active
            .registry
            .event_subscribers(&event)
            .iter()
            .any(|m| m == module);
        (still, format!("subscribes {module} to {event}"))
    } else {
        let still = active
            .registry
            .job(&job.name)
            .is_some_and(|j| &j.module == module);
        (still, format!("declares the job {} in {module}", job.name))
    };
    if still {
        Ok(Ok(active))
    } else {
        Ok(Err(format!(
            "created under release {}, which is no longer loaded or was rolled back, and the live release no longer {what}",
            job.release_id.as_deref().unwrap_or("(none)")
        )))
    }
}

/// Runs one job; module code runs on `modules` ([`pick_set`]).
async fn execute(state: &AppState, modules: &Extensions, job: &ClaimedJob) -> Result<(), String> {
    match job.name.as_str() {
        DELIVER_EVENT => {
            let d: Delivery = serde_json::from_slice(&job.payload)
                .map_err(|e| format!("bad delivery payload: {e}"))?;
            let invocation = Invocation {
                module: d.module,
                kind: InvocationKind::Event,
                name: d.name,
                input: json_to_cbor(&d.payload),
                caller: None,
                key: Some(d.event_id.to_string()),
                request_id: Uuid::now_v7(),
            };
            invoke(state, modules, invocation).await
        }
        crate::media::integrity::JOB => crate::media::integrity::run(state)
            .await
            .map(|_| ())
            .map_err(|e| format!("media integrity: {e:#}")),
        SEND_EMAIL => {
            let v: Value = serde_json::from_slice(&job.payload)
                .map_err(|e| format!("bad email payload: {e}"))?;
            let id = v
                .get("email_id")
                .and_then(Value::as_str)
                .and_then(|s| s.parse().ok())
                .ok_or("bad email payload: no email_id")?;
            // The last attempt dead-letters the email as well as the job.
            email::deliver(state, id, job.attempts >= job.max_attempts).await
        }
        PUBLISH_SCHEDULED => crate::objects::publish_due(state, Utc::now())
            .await
            .map(|_| ())
            .map_err(|e| e.message),
        PURGE_TRASH => crate::objects::purge_trash(state, Utc::now())
            .await
            .map(|_| ())
            .map_err(|e| e.message),
        crate::oauth::SWEEP_JOB => {
            state
                .oauth
                .sweep()
                .await
                .map_err(|e| e.error_description.unwrap_or(e.error))?;
            crate::mcp::confirm::sweep(&state.pool)
                .await
                .map_err(|e| e.to_string())?;
            crate::oauth::store::PgStore::new(state.pool.clone())
                .sweep_idle_clients()
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
        email::PURGE_JOB => email::purge(state, Utc::now())
            .await
            .map(|_| ())
            .map_err(|e| e.message),
        crate::forms::PURGE_JOB => crate::forms::purge(state, Utc::now())
            .await
            .map(|_| ())
            .map_err(|e| e.message),
        crate::domain::JOB => crate::domain::run_job(state, &job.payload).await,
        crate::commerce::payments::PROCESS_JOB => {
            crate::commerce::payments::process(state, &job.payload).await
        }
        crate::commerce::SWEEP_JOB => crate::commerce::sweep(state, Utc::now())
            .await
            .map_err(|e| e.message),
        crate::import::migration::COMMIT_JOB => {
            crate::import::migration::run_commit_job(state, job).await
        }
        crate::ops::backup::JOB => crate::ops::backup::run_job(state).await,
        crate::ops::purges::JOB => crate::ops::purges::run_job(state).await,
        name => {
            let Some(module) = &job.module else {
                return Err(format!("no handler for core job {name}"));
            };
            let invocation = Invocation {
                module: module.clone(),
                kind: InvocationKind::Job,
                name: name.to_string(),
                input: job.payload.clone(),
                caller: None,
                key: Some(job.id.to_string()),
                request_id: Uuid::now_v7(),
            };
            invoke(state, modules, invocation).await
        }
    }
}

async fn invoke(
    state: &AppState,
    modules: &Extensions,
    invocation: Invocation,
) -> Result<(), String> {
    let module = invocation.module.clone();
    match modules.runtime.invoke(state, invocation).await {
        Ok(Outcome::Ok(_)) => Ok(()),
        Ok(Outcome::GuestError { code, message }) => Err(format!("{module}: {code}: {message}")),
        Ok(Outcome::Trap { message }) => Err(format!("{module} trapped: {message}")),
        Err(e) => Err(format!("{module}: {}", e.message)),
    }
}

/// Enqueues the next occurrence of every core cron job ([`CORE_CRON`]) and of
/// every cron job in the registry. Occurrences are deduplicated by (job, time),
/// so every node can run this safely.
pub async fn schedule_cron(state: &AppState) -> sqlx::Result<usize> {
    let registry = state.registry();
    let mut scheduled = 0;
    for (name, expr) in CORE_CRON {
        let Some(next) = parse_cron(expr)
            .ok()
            .and_then(|s| s.after(&Utc::now()).next())
        else {
            continue;
        };
        let mut job = NewJob::new(name, Vec::new());
        job.run_at = Some(next);
        job.dedupe_key = Some(format!("cron:{name}:{}", next.timestamp()));
        if super::enqueue(&state.pool, job).await?.is_some() {
            scheduled += 1;
        }
    }
    for (name, entry) in &registry.jobs {
        let Some(expr) = &entry.cron else { continue };
        let schedule = match parse_cron(expr) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(job = %name, error = %e, "skipping cron job");
                continue;
            }
        };
        let Some(next) = schedule.after(&Utc::now()).next() else {
            continue;
        };
        let mut job = NewJob::new(name.clone(), Vec::new());
        job.module = Some(entry.module.clone());
        job.run_at = Some(next);
        job.max_attempts = entry
            .max_attempts
            .map_or(super::DEFAULT_MAX_ATTEMPTS, |n| n as i32);
        job.dedupe_key = Some(format!("cron:{name}:{}", next.timestamp()));
        if super::enqueue(&state.pool, job).await?.is_some() {
            scheduled += 1;
        }
    }
    // Core's own nightly jobs.
    scheduled += crate::media::integrity::schedule(&state.pool).await?;
    scheduled += crate::ops::backup::schedule(&state.pool).await?;
    Ok(scheduled)
}
