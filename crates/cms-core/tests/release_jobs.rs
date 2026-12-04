//! Multi-release jobs and events (E10-09, releases §5): a job or event created
//! under a release runs on that release's modules (N or N-1, both loaded);
//! one from an older release runs on N if N still has it, else it's
//! dead-lettered. Modules are faked: each release's runtime records which
//! release ran what.

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cms_core::AppState;
use cms_core::auth::Role;
use cms_core::error::ApiResult;
use cms_core::extension::{Invocation, Manifest, ModuleRuntime, Outcome, RuntimeFuture, events};
use cms_core::jobs::worker::{Worker, WorkerConfig};
use cms_core::jobs::{self, NewJob};
use cms_core::releases::{
    self, DeployOptions, LoadedRelease, MonitorConfig, ReleaseLoader, change_requests,
};
use common::*;
use serde_json::json;
use uuid::Uuid;

const NOTE: &str = r#"
id = "site.note"
version = 1
class = "editorial"
label = { one = "Note", many = "Notes" }
permissions = { read = "public:published", write = "editor" }

[fields]
title = { type = "text", required = true, max = 200 }
"#;

/// The `notes` module of every release: a job and an event subscription.
/// `extra_job` adds a job only some releases declare.
fn manifest(extra_job: bool) -> Manifest {
    let extra = if extra_job {
        "\"notes.legacy\" = {}\n"
    } else {
        ""
    };
    Manifest::parse(&format!(
        r#"
id = "notes"
version = "1.0.0"
contract = "cms@1"
license = "Apache-2.0"
capabilities = ["jobs"]
subscribes = {{ events = ["content.site.note.saved@1"] }}

[jobs]
"notes.ping" = {{}}
{extra}"#
    ))
    .expect("fixture manifest")
}

type Log = Arc<Mutex<Vec<(String, String)>>>;

/// Records (release, invocation name) for every call.
struct Recorder {
    release: String,
    extra_job: bool,
    log: Log,
}

impl ModuleRuntime for Recorder {
    fn manifests(&self) -> Vec<Manifest> {
        vec![manifest(self.extra_job)]
    }
    fn invoke<'a>(
        &'a self,
        _state: &'a AppState,
        invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Outcome>> {
        // Jobs and events only: lifecycle phases (E08-06) run on every swap.
        if invocation.kind != cms_core::extension::InvocationKind::Lifecycle {
            self.log
                .lock()
                .unwrap()
                .push((self.release.clone(), invocation.name));
        }
        Box::pin(async { Ok(Outcome::Ok(Vec::new())) })
    }
}

/// Every release gets a [`Recorder`]; commits in `legacy` also declare
/// `notes.legacy`.
#[derive(Default)]
struct Loader {
    log: Log,
    legacy: Mutex<Vec<String>>,
}

impl ReleaseLoader for Loader {
    fn load<'a>(
        &'a self,
        _state: &'a AppState,
        dir: &'a Path,
        release_id: &'a str,
    ) -> RuntimeFuture<'a, anyhow::Result<LoadedRelease>> {
        Box::pin(async move {
            let commit = dir.file_name().unwrap().to_string_lossy().into_owned();
            Ok(LoadedRelease {
                runtime: Arc::new(Recorder {
                    release: release_id.to_string(),
                    extra_job: self.legacy.lock().unwrap().contains(&commit),
                    log: self.log.clone(),
                }),
                renderer: None,
            })
        })
    }
}

fn quiet() -> DeployOptions {
    DeployOptions {
        monitor: Some(MonitorConfig {
            window: Duration::ZERO,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// Builds, installs, approves and deploys a release; returns its id.
async fn release(app: &TestApp, loader: &Loader, tmp: &Path, legacy: bool) -> Uuid {
    let id = Uuid::now_v7().simple().to_string();
    let commit = format!("{id}{}", &id[..8]);
    if legacy {
        loader.legacy.lock().unwrap().push(commit.clone());
    }
    let schemas = tmp.join(format!("schemas-{commit}"));
    std::fs::create_dir_all(&schemas).unwrap();
    std::fs::write(schemas.join("site.note.toml"), NOTE).unwrap();
    let out = tmp.join(format!("build-{commit}"));
    cms_release::assemble(
        &cms_release::ArtifactInputs {
            commit: commit.clone(),
            schemas_dir: Some(schemas),
            ..Default::default()
        },
        &out,
    )
    .unwrap();
    let m = releases::install_artifact(&app.state, &out).unwrap();
    let cr = change_requests::create(&app.state.pool, "Notes", None)
        .await
        .unwrap();
    change_requests::set_artifact(&app.state.pool, &cr.id, &commit, &m.artifact_hash())
        .await
        .unwrap();
    let token = releases::approval::mint_with_password(
        &app.state,
        "admin@example.com",
        PASSWORD,
        &cr.id,
        &[],
    )
    .await
    .unwrap()
    .token;
    releases::deploy(&app.state, &token, Some(&commit), &quiet())
        .await
        .unwrap()
}

fn job(name: &str, release: Option<Uuid>) -> NewJob {
    let mut job = NewJob::new(name, Vec::new());
    job.module = Some("notes".into());
    job.release_id = release.map(|r| r.to_string());
    job
}

async fn job_status(app: &TestApp, id: Uuid) -> (String, i32, Option<String>, Option<String>) {
    sqlx::query_as("SELECT status, attempts, last_error, release_id FROM jobs WHERE id = $1")
        .bind(id)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

fn worker(app: &TestApp) -> Worker {
    Worker::new(
        app.state.clone(),
        WorkerConfig {
            retry_base: Duration::from_millis(10),
            ..WorkerConfig::default()
        },
    )
}

#[tokio::test]
async fn jobs_and_events_run_on_the_release_that_created_them() {
    let app = setup("rel_jobs").await;
    app.user("admin@example.com", Role::Admin).await;
    let loader = Arc::new(Loader::default());
    app.state.set_release_loader(loader.clone());
    let tmp = tempfile::tempdir().unwrap();

    let a = release(&app, &loader, tmp.path(), true).await;
    // Under A: a job (pinned by the database default: A is active) and an event.
    let under_a = jobs::enqueue(&app.state.pool, job("notes.ping", None))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job_status(&app, under_a).await.3, Some(a.to_string()));
    events::emit(
        &app.state.pool,
        "content.site.note.saved@1",
        &json!({ "type": "site.note" }),
    )
    .await
    .unwrap();
    let legacy_a = jobs::enqueue(&app.state.pool, job("notes.legacy", Some(a)))
        .await
        .unwrap()
        .unwrap();

    // B goes live before the worker gets to them. B doesn't declare `notes.legacy`.
    let b = release(&app, &loader, tmp.path(), false).await;
    let under_b = jobs::enqueue(&app.state.pool, job("notes.ping", Some(b)))
        .await
        .unwrap()
        .unwrap();

    worker(&app).tick().await.unwrap();
    // The event's delivery job is enqueued during the tick; run it.
    worker(&app).tick().await.unwrap();
    let mut log = loader.log.lock().unwrap().clone();
    log.sort();
    let mut want = vec![
        (a.to_string(), "notes.ping".to_string()),
        (a.to_string(), "notes.legacy".to_string()),
        (a.to_string(), "content.site.note.saved@1".to_string()),
        (b.to_string(), "notes.ping".to_string()),
    ];
    want.sort();
    assert_eq!(log, want, "each ran on the release that created it");
    for id in [under_a, legacy_a, under_b] {
        assert_eq!(job_status(&app, id).await.0, "done");
    }
    let delivery: Option<String> =
        sqlx::query_scalar("SELECT release_id FROM jobs WHERE name = $1")
            .bind(jobs::DELIVER_EVENT)
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(delivery, Some(a.to_string()), "the delivery is pinned to A");

    // C goes live: A is no longer loaded (only C and B are). A's job that C
    // still declares runs on C; one C doesn't declare is dead-lettered at once.
    let c = release(&app, &loader, tmp.path(), false).await;
    assert!(app.state.loaded_set(Some(&a.to_string())).is_none());
    assert!(app.state.loaded_set(Some(&b.to_string())).is_some());
    loader.log.lock().unwrap().clear();
    let old_ping = jobs::enqueue(&app.state.pool, job("notes.ping", Some(a)))
        .await
        .unwrap()
        .unwrap();
    let old_legacy = jobs::enqueue(&app.state.pool, job("notes.legacy", Some(a)))
        .await
        .unwrap()
        .unwrap();
    let report = worker(&app).tick().await.unwrap();
    assert_eq!(report.failed, 1);
    assert_eq!(
        loader.log.lock().unwrap().clone(),
        [(c.to_string(), "notes.ping".to_string())]
    );
    assert_eq!(job_status(&app, old_ping).await.0, "done");
    let (status, attempts, error, _) = job_status(&app, old_legacy).await;
    assert_eq!((status.as_str(), attempts), ("dead", 1), "no retries");
    let error = error.unwrap();
    assert!(
        error.contains("no longer loaded") && error.contains("notes.legacy"),
        "{error}"
    );
}

/// Security regression: a rolled-back release stays loaded (as N-1, for the
/// swap), but nothing pinned to it may run its code again. Its jobs and event
/// deliveries fall back to the live release's rules: run there if it still
/// declares them, dead-lettered otherwise.
#[tokio::test]
async fn work_pinned_to_a_rolled_back_release_never_runs_its_code() {
    let app = setup("rel_jobs_rollback").await;
    app.user("admin@example.com", Role::Admin).await;
    let loader = Arc::new(Loader::default());
    app.state.set_release_loader(loader.clone());
    let tmp = tempfile::tempdir().unwrap();

    let a = release(&app, &loader, tmp.path(), false).await;
    // B (which also declares `notes.legacy`) goes live; work is queued under it.
    let b = release(&app, &loader, tmp.path(), true).await;
    let ping = jobs::enqueue(&app.state.pool, job("notes.ping", None))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job_status(&app, ping).await.3, Some(b.to_string()));
    let legacy = jobs::enqueue(&app.state.pool, job("notes.legacy", Some(b)))
        .await
        .unwrap()
        .unwrap();
    events::emit(
        &app.state.pool,
        "content.site.note.saved@1",
        &json!({ "type": "site.note" }),
    )
    .await
    .unwrap();

    // B is rolled back before the worker runs: A is live, B is still loaded.
    releases::rollback(&app.state, b, "broken", None)
        .await
        .unwrap();
    assert_eq!(app.state.release().unwrap().id, a);
    assert!(
        app.state.loaded_set(Some(&b.to_string())).is_some(),
        "B's set is still in memory"
    );
    assert!(
        app.state
            .runnable_set(Some(&b.to_string()))
            .await
            .unwrap()
            .is_none()
    );

    worker(&app).tick().await.unwrap();
    worker(&app).tick().await.unwrap();
    let log = loader.log.lock().unwrap().clone();
    assert!(
        !log.iter().any(|(release, _)| release == &b.to_string()),
        "B's code ran after its rollback: {log:?}"
    );
    let mut log = log;
    log.sort();
    assert_eq!(
        log,
        [
            (a.to_string(), "content.site.note.saved@1".to_string()),
            (a.to_string(), "notes.ping".to_string()),
        ],
        "A runs what it still declares"
    );
    assert_eq!(job_status(&app, ping).await.0, "done");
    let (status, attempts, error, _) = job_status(&app, legacy).await;
    assert_eq!((status.as_str(), attempts), ("dead", 1));
    assert!(error.unwrap().contains("rolled back"));
}
