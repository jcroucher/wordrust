//! Extension system: commands, queries, the registry, the event outbox and
//! dispatcher, the job queue and transactional email, against a fake module runtime.

mod common;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::auth::Role;
use cms_core::extension::codec::{cbor_to_json, json_to_cbor};
use cms_core::extension::{
    Invocation, InvocationKind, Manifest, ModuleRuntime, Outcome, RuntimeFuture, events,
};
use cms_core::jobs::worker::{Worker, WorkerConfig, schedule_cron};
use cms_core::jobs::{self, JobQueue, NewJob, PgJobQueue};
use cms_core::objects::{self, Actor, Writer};
use cms_core::{AppState, email};
use common::{TestApp, setup};
use serde_json::{Value, json};

const EVENTS: &str = r#"
id = "events"
version = "1.0.0"
contract = "cms@1"
license = "Apache-2.0"
capabilities = ["objects:events.*:rw", "jobs", "email:send"]
provides = { commands = ["events.rsvp@1", "events.ping@1"], queries = ["events.upcoming@1"] }
subscribes = { events = ["user.registered@1", "content.core.page.saved@1"] }

[commands."events.rsvp@1"]
permission = "authenticated"
errors = ["event_full"]

[commands."events.ping@1"]
permission = "public"

[queries."events.upcoming@1"]
permission = "public"

[jobs]
"events.noop" = { max_attempts = 3 }
"events.nightly" = { cron = "0 0 9 * * *" }
"events.every-second" = { cron = "* * * * * *" }
"#;

const AUDIT: &str = r#"
id = "audit"
version = "1.0.0"
contract = "cms@1"
license = "Apache-2.0"
subscribes = { events = ["user.registered@1"] }
"#;

/// One recorded invocation: kind, module, name, key.
type Call = (InvocationKind, String, String, Option<String>);

/// Scripted module behaviour; records every invocation.
#[derive(Default)]
struct Fake {
    manifests: Vec<Manifest>,
    calls: Mutex<Vec<Call>>,
    command_runs: AtomicUsize,
    /// Event deliveries to this module always fail.
    failing_module: Option<String>,
}

impl Fake {
    fn new(failing_module: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            manifests: vec![
                Manifest::parse(EVENTS).unwrap(),
                Manifest::parse(AUDIT).unwrap(),
            ],
            failing_module: failing_module.map(str::to_string),
            ..Self::default()
        })
    }

    fn calls(&self, kind: InvocationKind) -> Vec<(String, String, Option<String>)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.0 == kind)
            .map(|c| (c.1.clone(), c.2.clone(), c.3.clone()))
            .collect()
    }
}

impl ModuleRuntime for Fake {
    fn manifests(&self) -> Vec<Manifest> {
        self.manifests.clone()
    }

    fn invoke<'a>(
        &'a self,
        _state: &'a AppState,
        inv: Invocation,
    ) -> RuntimeFuture<'a, cms_core::ApiResult<Outcome>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push((
                inv.kind,
                inv.module.clone(),
                inv.name.clone(),
                inv.key.clone(),
            ));
            let input = cbor_to_json(&inv.input).unwrap();
            Ok(match inv.kind {
                InvocationKind::Command => {
                    self.command_runs.fetch_add(1, Ordering::SeqCst);
                    if input["fail"].is_string() {
                        Outcome::GuestError {
                            code: input["fail"].as_str().unwrap().into(),
                            message: "That event is full.".into(),
                        }
                    } else if input["trap"] == json!(true) {
                        Outcome::Trap {
                            message: "unreachable executed".into(),
                        }
                    } else {
                        let caller = inv.caller.map(|a| a.id.to_string());
                        Outcome::Ok(json_to_cbor(
                            &json!({ "ok": true, "input": input, "caller": caller }),
                        ))
                    }
                }
                InvocationKind::Query => {
                    Outcome::Ok(json_to_cbor(&json!({ "items": [], "input": input })))
                }
                InvocationKind::Interceptor | InvocationKind::Filter => {
                    unreachable!("interceptors and filters have their own entry points")
                }
                InvocationKind::Event
                    if self.failing_module.as_deref() == Some(inv.module.as_str()) =>
                {
                    Outcome::Trap {
                        message: "listener crashed".into(),
                    }
                }
                InvocationKind::Event | InvocationKind::Job | InvocationKind::Lifecycle => {
                    Outcome::Ok(Vec::new())
                }
            })
        })
    }
}

async fn app_with(name: &str, fake: Arc<Fake>) -> TestApp {
    let t = setup(name).await;
    t.state
        .install_runtime(fake)
        .expect("fixture registry is valid");
    t
}

fn fast_worker(state: &AppState) -> Worker {
    Worker::new(
        state.clone(),
        WorkerConfig {
            retry_base: Duration::ZERO,
            poll_interval: Duration::from_millis(10),
            ..WorkerConfig::default()
        },
    )
}

async fn command(
    t: &TestApp,
    session: Option<&common::Session>,
    body: Value,
    key: Option<&str>,
) -> common::Res {
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/commands/events.rsvp@1")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(s) = session {
        req = req
            .header(header::COOKIE, &s.cookie)
            .header("x-csrf-token", &s.csrf);
    }
    if let Some(k) = key {
        req = req.header("idempotency-key", k);
    }
    t.send(req.body(Body::from(body.to_string())).unwrap())
        .await
}

#[tokio::test]
async fn commands_check_permission_and_map_errors() {
    let fake = Fake::new(None);
    let t = app_with("ext_commands", fake.clone()).await;

    let res = command(&t, None, json!({ "event_id": "e1" }), None).await;
    assert_eq!(
        res.status,
        StatusCode::UNAUTHORIZED,
        "authenticated commands refuse visitors"
    );
    assert_eq!(
        fake.command_runs.load(Ordering::SeqCst),
        0,
        "no guest code ran"
    );

    let author = t.user("author@example.com", Role::Author).await;
    let s = t.login("author@example.com").await;
    let res = command(
        &t,
        Some(&s),
        json!({ "event_id": "e1", "note": null }),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["caller"], json!(author.to_string()));
    assert_eq!(
        res.json()["input"],
        json!({ "event_id": "e1", "note": null }),
        "null survives CBOR"
    );

    let res = command(&t, Some(&s), json!({ "fail": "event_full" }), None).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.json()["error"]["code"], "event_full");

    let res = command(&t, Some(&s), json!({ "trap": true }), None).await;
    assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(res.json()["error"]["code"], "module_failed");
    assert!(
        !res.text().contains("unreachable"),
        "trap details stay in the log"
    );

    let res = t
        .call(
            Method::POST,
            "/api/v1/commands/events.nope@1",
            Some(&s),
            Some(json!({})),
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn idempotency_key_replays_the_first_result() {
    let fake = Fake::new(None);
    let t = app_with("ext_idempotency", fake.clone()).await;
    t.user("a@example.com", Role::Author).await;
    let s = t.login("a@example.com").await;

    let first = command(&t, Some(&s), json!({ "event_id": "e1" }), Some("k-1")).await;
    let second = command(&t, Some(&s), json!({ "event_id": "e1" }), Some("k-1")).await;
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(first.json(), second.json());
    assert_eq!(second.headers["idempotent-replay"], "true");
    assert_eq!(
        fake.command_runs.load(Ordering::SeqCst),
        1,
        "the guest ran once"
    );

    let reused = command(&t, Some(&s), json!({ "event_id": "e2" }), Some("k-1")).await;
    assert_eq!(reused.status, StatusCode::CONFLICT);
    assert_eq!(reused.json()["error"]["code"], "idempotency_key_reused");

    // The key passed to the module is the client's key.
    let keys: Vec<_> = fake
        .calls(InvocationKind::Command)
        .into_iter()
        .map(|c| c.2)
        .collect();
    assert_eq!(keys, [Some("k-1".to_string())]);
}

#[tokio::test]
async fn anonymous_callers_get_no_idempotent_replay() {
    let fake = Fake::new(None);
    let t = app_with("ext_idem_anon", fake.clone()).await;
    let ping = |body: Value| {
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/commands/events.ping@1")
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "shared")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let first = t.send(ping(json!({ "visitor": 1 }))).await;
    let second = t.send(ping(json!({ "visitor": 1 }))).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text());
    assert_eq!(second.status, StatusCode::OK);
    assert!(
        !second.headers.contains_key("idempotent-replay"),
        "one visitor never receives another visitor's stored result"
    );
    assert_eq!(fake.command_runs.load(Ordering::SeqCst), 2);
    assert!(
        fake.calls(InvocationKind::Command)
            .iter()
            .all(|c| c.2.is_none()),
        "no key is passed to the module for anonymous callers"
    );
}

#[tokio::test]
async fn public_queries_need_no_session() {
    let t = app_with("ext_queries", Fake::new(None)).await;
    let res = t.get("/api/v1/queries/events.upcoming@1?limit=5").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["input"], json!({ "limit": "5" }));

    let res = t
        .call(
            Method::POST,
            "/api/v1/queries/events.upcoming@1",
            None,
            Some(json!({ "limit": 5 })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["input"], json!({ "limit": 5 }));
}

#[tokio::test]
async fn registry_is_served_and_bad_manifests_are_refused() {
    let t = app_with("ext_registry", Fake::new(None)).await;
    let s = t.admin().await;
    let res = t
        .call(Method::GET, "/api/v1/registry", Some(&s), None)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let reg = res.json();
    assert_eq!(reg["contracts"]["events.rsvp@1"]["owner"], "events");
    assert_eq!(
        reg["contracts"]["events.rsvp@1"]["exposure"]["mcp"],
        "events_rsvp_v1"
    );
    assert_eq!(
        reg["contracts"]["user.registered@1"]["subscribers"],
        json!([{ "module": "audit" }, { "module": "events" }])
    );
    assert!(reg["modules"]["events"]["capabilities"][0]["label"].is_string());

    // A runtime whose manifests don't validate is refused, and the old one stays.
    let thief = Arc::new(Fake {
        manifests: vec![
            Manifest::parse(EVENTS).unwrap(),
            Manifest::parse(&EVENTS.replace("id = \"events\"", "id = \"thief\"")).unwrap(),
        ],
        ..Fake::default()
    });
    let errors = t.state.install_runtime(thief).unwrap_err();
    assert!(!errors.is_empty());
    assert!(t.state.registry().command("events.rsvp@1").is_some());
    assert_eq!(t.state.registry().modules.len(), 2);
}

async fn outbox(t: &TestApp) -> Vec<String> {
    sqlx::query_scalar("SELECT name FROM event_outbox ORDER BY created_at, id")
        .fetch_all(&t.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn outbox_rows_commit_with_the_write() {
    let t = app_with("ext_outbox", Fake::new(None)).await;
    let admin_id = t.user("admin@example.com", Role::Admin).await;
    let actor = Actor {
        id: admin_id,
        role: Role::Admin,
    };
    sqlx::query("DELETE FROM event_outbox")
        .execute(&t.state.pool)
        .await
        .unwrap();

    // Rolled back: nothing emitted.
    let mut tx = t.state.pool.begin().await.unwrap();
    let input = json!({ "title": "Draft", "body": null })
        .as_object()
        .unwrap()
        .clone();
    objects::create_in(
        &mut tx,
        &t.state,
        &Writer::User(&actor),
        "core.page",
        &input,
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    assert!(outbox(&t).await.is_empty());

    // Committed and published: saved + published, once each.
    let input = json!({ "title": "About", "status": "published" })
        .as_object()
        .unwrap()
        .clone();
    let page = objects::create(&t.state, &actor, "core.page", &input)
        .await
        .unwrap();
    assert_eq!(
        outbox(&t).await,
        ["content.core.page.saved@1", "content.core.page.published@1"]
    );

    // An edit to a published page is saved again, not published again.
    let input = json!({ "version": page["version"], "title": "About us" })
        .as_object()
        .unwrap()
        .clone();
    let id = page["id"].as_str().unwrap().parse().unwrap();
    objects::update(&t.state, &actor, "core.page", id, &input)
        .await
        .unwrap();
    assert_eq!(outbox(&t).await.len(), 3);
}

#[tokio::test]
async fn dispatcher_isolates_a_failing_listener_and_dead_letters_it() {
    let fake = Fake::new(Some("audit"));
    let t = app_with("ext_dispatch", fake.clone()).await;
    // users::create emits user.registered@1 in its transaction.
    t.user("new@example.com", Role::Author).await;

    let worker = fast_worker(&t.state);
    for _ in 0..10 {
        worker.tick().await.unwrap();
    }

    let delivered = fake.calls(InvocationKind::Event);
    let to_events: Vec<_> = delivered
        .iter()
        .filter(|c| c.0 == "events" && c.1 == "user.registered@1")
        .collect();
    let to_audit: Vec<_> = delivered.iter().filter(|c| c.0 == "audit").collect();
    assert_eq!(
        to_events.len(),
        1,
        "the healthy listener got the event once"
    );
    assert_eq!(
        to_audit.len(),
        jobs::DEFAULT_MAX_ATTEMPTS as usize,
        "the failing one retried"
    );
    // Every attempt carries the same event id, so duplicates are detectable.
    let ids: std::collections::BTreeSet<_> = to_audit.iter().map(|c| c.2.clone()).collect();
    assert_eq!(ids.len(), 1);
    assert_eq!(ids.into_iter().next().unwrap(), to_events[0].2);

    let dead: Vec<(String, String)> = sqlx::query_as(
        "SELECT module, status FROM jobs WHERE name = 'core.event.deliver' ORDER BY module",
    )
    .fetch_all(&t.state.pool)
    .await
    .unwrap();
    assert_eq!(
        dead,
        [
            ("audit".into(), "dead".into()),
            ("events".into(), "done".into())
        ]
    );
}

#[tokio::test]
async fn concurrent_workers_run_each_job_exactly_once() {
    let fake = Fake::new(None);
    let t = app_with("ext_skip_locked", fake.clone()).await;
    for i in 0..400 {
        let mut job = NewJob::new("events.noop", vec![]);
        job.module = Some("events".into());
        job.dedupe_key = Some(format!("n{i}"));
        jobs::enqueue(&t.state.pool, job).await.unwrap();
    }
    let mut handles = Vec::new();
    for _ in 0..4 {
        let w = fast_worker(&t.state);
        handles.push(tokio::spawn(async move {
            for _ in 0..200 {
                if w.tick().await.unwrap().ran == 0 {
                    break;
                }
            }
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
    let runs = fake.calls(InvocationKind::Job);
    let mut per_job: BTreeMap<Option<String>, usize> = BTreeMap::new();
    for (_, name, key) in &runs {
        if name == "events.noop" {
            *per_job.entry(key.clone()).or_default() += 1;
        }
    }
    assert_eq!(per_job.len(), 400, "every job ran");
    assert!(per_job.values().all(|n| *n == 1), "no job ran twice");
}

#[tokio::test]
async fn an_expired_lease_is_reclaimed() {
    let t = app_with("ext_lease", Fake::new(None)).await;
    let mut job = NewJob::new("events.noop", vec![]);
    job.module = Some("events".into());
    let id = jobs::enqueue(&t.state.pool, job).await.unwrap().unwrap();
    let q = PgJobQueue {
        pool: t.state.pool.clone(),
    };
    let first = q
        // Long enough that a loaded machine can't expire it before the next claim.
        .claim("dead-worker", Duration::from_secs(2), 10)
        .await
        .unwrap();
    assert_eq!(first.len(), 1);
    assert!(
        q.claim("other", Duration::from_secs(60), 10)
            .await
            .unwrap()
            .is_empty(),
        "leased"
    );
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let reclaimed = q.claim("other", Duration::from_secs(60), 10).await.unwrap();
    assert_eq!(reclaimed.len(), 1);
    assert_eq!(reclaimed[0].id, id);
    assert_eq!(reclaimed[0].attempts, 2);
    // The dead worker's late completion doesn't clobber the new owner.
    q.complete(id, "dead-worker").await.unwrap();
    let status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id = $1")
        .bind(id)
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(status, "running");
}

#[tokio::test]
async fn cron_jobs_are_scheduled_once_and_fire() {
    let fake = Fake::new(None);
    let t = app_with("ext_cron", fake.clone()).await;
    schedule_cron(&t.state).await.unwrap();
    schedule_cron(&t.state).await.unwrap();
    let nightly: i64 =
        sqlx::query_scalar("SELECT count(*) FROM jobs WHERE name = 'events.nightly'")
            .fetch_one(&t.state.pool)
            .await
            .unwrap();
    assert_eq!(nightly, 1, "occurrences are deduplicated");

    let worker = fast_worker(&t.state);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline
        && !fake
            .calls(InvocationKind::Job)
            .iter()
            .any(|c| c.1 == "events.every-second")
    {
        worker.tick().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        fake.calls(InvocationKind::Job)
            .iter()
            .any(|c| c.1 == "events.every-second"),
        "the every-second job fired"
    );
}

#[tokio::test]
async fn email_is_sent_only_after_commit() {
    let t = app_with("ext_email", Fake::new(None)).await;
    let mut tx = t.state.pool.begin().await.unwrap();
    email::enqueue(
        &mut tx,
        Some("events"),
        "events/rsvp",
        "guest@example.com",
        &json!({ "n": 1 }),
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();

    let mut tx = t.state.pool.begin().await.unwrap();
    email::enqueue(
        &mut tx,
        Some("events"),
        "events/rsvp",
        "guest@example.com",
        &json!({ "n": 2 }),
    )
    .await
    .unwrap();
    assert!(
        email::enqueue(&mut tx, None, "x", "not-an-address", &json!({}))
            .await
            .is_err(),
        "bad recipients are refused"
    );
    tx.commit().await.unwrap();

    fast_worker(&t.state).tick().await.unwrap();
    let sent = email::list(&t.state.pool, 10).await.unwrap();
    assert_eq!(sent.len(), 1, "the rolled-back email never existed");
    assert_eq!(sent[0].status, "captured");
    assert_eq!(sent[0].data, json!({ "n": 2 }));

    let s = t.admin().await;
    let res = t
        .call(Method::GET, "/api/v1/dev/emails", Some(&s), None)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["items"][0]["template"], "events/rsvp");
    t.user("ed@example.com", Role::Editor).await;
    let ed = t.login("ed@example.com").await;
    let res = t
        .call(Method::GET, "/api/v1/dev/emails", Some(&ed), None)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn emit_helper_writes_named_rows() {
    let t = setup("ext_emit").await;
    let mut tx = t.state.pool.begin().await.unwrap();
    events::emit(&mut *tx, "user.deleted@1", &json!({ "user_id": "u" }))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(outbox(&t).await.contains(&"user.deleted@1".to_string()));
}
