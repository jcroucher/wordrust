//! The AI agent end to end, driven by the recorded-LLM fixture
//! (`fixtures/llm/event-change.jsonl`; no provider is ever called). This is
//! the M0.5 DoD core (`ai/event-change.spec`, `ai/follow-up-change.spec`,
//! `releases/auto-rollback.spec`) as Rust integration tests:
//!
//! chat → intake → plan → [approve plan] → worktree → implement loop (tools)
//! → sandbox checks (a real local build of the events module) → preview →
//! [approve & deploy, step-up] → merge with trailers → deployer → live with no
//! restart; then a follow-up schema change that keeps every event and RSVP
//! (with a round of [request changes]); then a release that traps and rolls
//! back automatically. A second test kills the builder mid-implement and
//! resumes the change request after a restart (E09d-04).
//!
//! After a deliberate prompt, context or tool change, re-key the fixture:
//! `CMS_LLM_FIXTURE_MODE=rekey cargo test -p builder --test agent
//! the_agent_takes_a_chat_request_to_a_live_release -- --exact` and review
//! the fixture's diff.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use builder::agent::{AgentConfig, AgentService, Outcome};
use builder::merge::parse_trailers;
use builder::service::{Builder, BuilderJob};
use builder::worktree::SiteRepo;
use cms_core::agent as cra;
use cms_core::auth::{AuthUser, Role};
use cms_core::jobs::{BuilderJobQueue, JobQueue};
use cms_core::releases::{self, DeployOptions, MonitorConfig};
use cms_core::{AppState, Config, server, users};
use cms_llm::Provider;
use cms_llm::fixture::{Fixture, Mode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const PASSWORD: &str = "correct horse battery";

fn fixture_path(name: &str) -> PathBuf {
    common::repo_root().join("fixtures/llm").join(name)
}

fn fixture_mode() -> Mode {
    match std::env::var("CMS_LLM_FIXTURE_MODE").as_deref() {
        Ok("rekey") => Mode::Rekey,
        _ => Mode::Replay,
    }
}

/// The pinned SDK bundle as the builder image ships it: `SDK.md` + WIT.
fn sdk_bundle(tmp: &Path) -> PathBuf {
    let root = common::repo_root();
    let dir = tmp.join("sdk");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root.join("crates/cms-sdk/SDK.md"), dir.join("SDK.md")).unwrap();
    std::fs::copy(root.join("wit/guest.wit"), dir.join("guest.wit")).unwrap();
    dir
}

fn agent(llm: Arc<Provider>, sdk: &Path, crash_after: Option<usize>) -> AgentService {
    AgentService {
        llm,
        config: AgentConfig {
            sdk_docs: Some(sdk.to_path_buf()),
            // The SDK as the local backend's jobs see it.
            sdk_path: common::repo_root()
                .join("crates/cms-sdk")
                .display()
                .to_string(),
            crash_after_tool_calls: crash_after,
            ..AgentConfig::default()
        },
        preview: None,
    }
}

struct Env {
    tmp: tempfile::TempDir,
    state: AppState,
    app: Router,
    builder: Builder,
    llm: Arc<Provider>,
    sdk: PathBuf,
    admin: Session,
}

#[derive(Clone)]
struct Session {
    cookie: String,
    csrf: String,
}

/// The event-change flows: a site with the example events module on main.
async fn env(name: &str) -> Env {
    env_with(name, "event-change.jsonl", common::site_with_events).await
}

async fn env_with(name: &str, fixture: &str, make_site: fn(&Path) -> PathBuf) -> Env {
    let pool = common::main_pool(name).await;
    let tmp = tempfile::tempdir().unwrap();
    let site = make_site(tmp.path());
    let root = common::repo_root();
    let config = Config {
        data_dir: tmp.path().to_path_buf(),
        base_url: "http://test.local".into(),
        schemas_dir: root.join("schemas"),
        admin_dir: root.join("target/no-admin-in-tests"),
        ..Config::default()
    };
    let types = cms_core::types::TypeRegistry::load(&root.join("schemas")).unwrap();
    let state = AppState::new(config, pool.clone(), types);
    state.set_release_loader(Arc::new(cms_deploy::SiteLoader));
    users::create(
        &pool,
        users::NewUser {
            email: "admin@example.com",
            display_name: "Admin",
            role: Role::Admin,
            password: Some(PASSWORD),
        },
    )
    .await
    .unwrap();
    let builder = Builder {
        pool: pool.clone(),
        site: site.clone(),
        releases: state.config.data_root().releases(),
        core_schemas: root.join("schemas"),
        preview_database_url: common::database_url(),
        backend: Arc::new(common::local_backend()),
        checks: common::checks_config(&site),
        masked_preview: None,
    };
    let llm = Arc::new(Provider::Fixture(
        Fixture::open(&fixture_path(fixture), fixture_mode(), None).unwrap(),
    ));
    let sdk = sdk_bundle(tmp.path());
    let app = server::app(state.clone());
    let admin = login(&app, "admin@example.com").await;
    Env {
        tmp,
        state,
        app,
        builder,
        llm,
        sdk,
        admin,
    }
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    session: Option<&Session>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(s) = session {
        req = req
            .header(header::COOKIE, &s.cookie)
            .header("x-csrf-token", &s.csrf);
    }
    let body = match body {
        Some(v) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let v = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, v)
}

async fn login(app: &Router, email: &str) -> Session {
    let req = Request::post("/api/v1/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "email": email, "password": PASSWORD }).to_string(),
        ))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let cookie = res.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    Session {
        cookie,
        csrf: v["csrf_token"].as_str().unwrap().to_string(),
    }
}

impl Env {
    async fn post(&self, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        call(
            &self.app,
            Method::POST,
            &format!("/api/v1{path}"),
            Some(&self.admin),
            body,
        )
        .await
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        call(
            &self.app,
            Method::GET,
            &format!("/api/v1{path}"),
            Some(&self.admin),
            None,
        )
        .await
    }

    async fn cr(&self, id: &str) -> cra::ChangeRequest {
        cra::get(&self.state.pool, id).await.unwrap().unwrap()
    }

    async fn card(&self, id: &str) -> Value {
        let (status, card) = self.get(&format!("/change-requests/{id}/card")).await;
        assert_eq!(status, StatusCode::OK, "{card}");
        card
    }

    /// Runs the queued builder jobs the way `builder serve` does: claimed
    /// from the queue, parsed, agent jobs to the agent. Returns the agent
    /// outcomes.
    async fn builder_jobs(&self, agent: &AgentService) -> Vec<Outcome> {
        let queue = BuilderJobQueue {
            pool: self.state.pool.clone(),
        };
        let mut outcomes = Vec::new();
        loop {
            let jobs = queue
                .claim("test-builder", Duration::from_secs(3600), 1)
                .await
                .unwrap();
            let Some(job) = jobs.into_iter().next() else {
                return outcomes;
            };
            let payload: BuilderJob = serde_json::from_slice(&job.payload).unwrap();
            assert_eq!(payload.name(), job.name);
            match &payload {
                BuilderJob::Agent { change_request } => {
                    let o = agent.advance(&self.builder, change_request).await.unwrap();
                    outcomes.push(o);
                }
                other => self.builder.handle(other).await.unwrap(),
            }
            queue.complete(job.id, "test-builder").await.unwrap();
        }
    }

    async fn wait_for(&self, id: &str, status: &str, within: Duration) -> cra::ChangeRequest {
        let started = Instant::now();
        loop {
            let cr = self.cr(id).await;
            if cr.status == status {
                return cr;
            }
            assert!(
                started.elapsed() < within,
                "{id} is {} ({:?}), expected {status}",
                cr.status,
                cr.failure
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn admin_user(&self, id: uuid::Uuid) -> AuthUser {
        AuthUser {
            id,
            email: "admin@example.com".into(),
            display_name: "Admin".into(),
            role: Role::Admin,
            csrf_token: String::new(),
            session_id: String::new(),
            stepped_up_at: Some(chrono::Utc::now()),
        }
    }

    async fn admin_id(&self) -> uuid::Uuid {
        users::find_by_email(&self.state.pool, "admin@example.com")
            .await
            .unwrap()
            .unwrap()
            .id
    }

    async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
            .fetch_one(&self.state.pool)
            .await
            .unwrap()
    }

    /// Chat → plan (asserting no worktree yet) → approve the plan → ready.
    async fn to_ready(&self, agent: &AgentService, message: &str) -> String {
        let (status, cr) = self
            .post("/change-requests", Some(json!({ "message": message })))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{cr}");
        let id = cr["id"].as_str().unwrap().to_string();
        assert_eq!(cr["status"], "intake");
        assert_eq!(
            self.builder_jobs(agent).await,
            [Outcome::Waiting("plan".into())]
        );
        assert_eq!(self.cr(&id).await.status, "planned");
        assert!(
            SiteRepo::open(&self.builder.site)
                .unwrap()
                .worktree(&id)
                .is_err(),
            "no worktree exists before the plan is approved"
        );
        let (status, body) = self
            .post(&format!("/change-requests/{id}/plan/approve"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            self.builder_jobs(agent).await,
            [Outcome::Waiting("review".into())],
            "{:?}",
            self.cr(&id).await.failure
        );
        id
    }

    async fn step_up(&self) {
        let (status, body) = self
            .post("/auth/step-up", Some(json!({ "password": PASSWORD })))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// [Approve & deploy] over HTTP, then the builder merges and the deployer
    /// (in the background) releases.
    async fn approve_and_deploy(&self, agent: &AgentService, id: &str) -> uuid::Uuid {
        self.step_up().await;
        let (status, body) = self
            .post(&format!("/change-requests/{id}/approve-deploy"), None)
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        assert_eq!(self.cr(id).await.status, "approved");
        assert!(self.builder_jobs(agent).await.is_empty());
        let cr = self
            .wait_for(id, "released", Duration::from_secs(120))
            .await;
        cr.release_id.unwrap()
    }
}

fn changed_paths(card: &Value) -> Vec<String> {
    card["change_request"]["review"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_string())
        .collect()
}

async fn event(state: &AppState, admin: uuid::Uuid, title: &str, capacity: Option<i64>) -> String {
    let mut m = serde_json::Map::new();
    m.insert("title".into(), json!(title));
    m.insert("starts_at".into(), json!("2027-03-01T18:00:00Z"));
    m.insert("status".into(), json!("published"));
    if let Some(c) = capacity {
        m.insert("capacity".into(), json!(c));
    }
    let actor = cms_core::objects::Actor {
        id: admin,
        role: Role::Admin,
    };
    let obj = cms_core::objects::create(state, &actor, "events.event", &m)
        .await
        .unwrap();
    obj["id"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_agent_takes_a_chat_request_to_a_live_release() {
    let env = env("agent_e2e").await;
    let agent = agent(env.llm.clone(), &env.sdk, None);
    let pid = std::process::id();
    let admin_id = env.admin_id().await;

    // ── CR 1: a behaviour change to the events module ───────────────────
    let (status, cr) = env
        .post(
            "/change-requests",
            Some(json!({ "message": "When someone RSVPs to an event, tell them how many places are left." })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{cr}");
    let cr1 = cr["id"].as_str().unwrap().to_string();
    let queued = cms_core::jobs::list(&env.state.pool, Some("builder.agent.run"), 5)
        .await
        .unwrap();
    assert_eq!(queued.len(), 1, "chat hands the change to the builder");

    // Intake reads the code and plans; nothing is edited yet.
    assert_eq!(
        env.builder_jobs(&agent).await,
        [Outcome::Waiting("plan".into())]
    );
    let card = env.card(&cr1).await;
    let plan = &card["change_request"]["plan"];
    assert_eq!(card["change_request"]["status"], "planned");
    assert_eq!(plan["compile_needed"], true, "{plan}");
    assert_eq!(plan["capability_diff"], json!([]));
    assert_eq!(plan["migration_class"], "none");
    assert!(
        plan["files"]
            .to_string()
            .contains("modules/events/src/lib.rs")
    );
    assert_eq!(plan["impact"]["modules"], json!(["events"]));
    assert!(plan["builder_estimate"]["tokens"].as_u64().unwrap() > 0);
    assert_eq!(card["run"]["pending"]["kind"], "plan");
    assert!(
        !env.builder.site.join(".worktrees").join(&cr1).exists(),
        "no worktree before plan approval"
    );
    // The context the model got: policy, pinned SDK docs, registry, docs, files.
    let sections: Vec<&str> = card["run"]["context"]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert!(
        sections.contains(&"cms-sdk reference (pinned)"),
        "{sections:?}"
    );
    assert!(sections.contains(&"registry"));
    // Only admins approve plans.
    let editor_id = users::create(
        &env.state.pool,
        users::NewUser {
            email: "editor@example.com",
            display_name: "Ed",
            role: Role::Editor,
            password: Some(PASSWORD),
        },
    )
    .await
    .unwrap()
    .id;
    let editor = login(&env.app, "editor@example.com").await;
    let (status, _) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/change-requests/{cr1}/plan/approve"),
        Some(&editor),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // [Approve plan] → worktree → edits → sandbox checks → preview → ready.
    let (status, _) = env
        .post(&format!("/change-requests/{cr1}/plan/approve"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        env.builder_jobs(&agent).await,
        [Outcome::Waiting("review".into())],
        "{:?}",
        env.cr(&cr1).await.failure
    );
    let card = env.card(&cr1).await;
    let c = &card["change_request"];
    assert_eq!(c["status"], "ready", "{card}");
    assert_eq!(card["checks"]["ok"], true);
    let steps: Vec<&str> = card["checks"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    for step in [
        "fmt",
        "clippy",
        "test-native",
        "build-wasm",
        "test-host",
        "migrations",
    ] {
        assert!(steps.contains(&step), "missing {step} in {steps:?}");
    }
    assert_eq!(card["preview"], true, "a preview build exists");
    assert_eq!(
        changed_paths(&card),
        ["modules/events/src/lib.rs", "modules/events/tests/rsvp.rs"]
    );
    assert!(
        c["review"]["patch"]
            .as_str()
            .unwrap()
            .contains("+    pub remaining: Option<u64>,")
    );
    assert_eq!(card["run"]["iterations"], 1, "within 8 iterations");
    assert_eq!(card["usage"]["calls"], 5);
    assert!(card["usage"]["cost_micros"].as_i64().unwrap() > 0);
    let ai_usage = env
        .count(&format!(
            "SELECT count(*) FROM ai_usage WHERE change_request_id = '{cr1}'"
        ))
        .await;
    assert_eq!(ai_usage, 5);
    let tool_audits = env
        .count(&format!(
            "SELECT count(*) FROM audit_log WHERE action = 'agent.tool' AND target = '{cr1}'"
        ))
        .await;
    assert!(tool_audits >= 5, "agent tool calls are audited");
    // The agent's commits are on its branch only; main is untouched.
    let site = SiteRepo::open(&env.builder.site).unwrap();
    let main_before = site.main_head().unwrap();

    // [Approve & deploy] needs an admin who just re-entered their password.
    let (status, body) = env
        .post(&format!("/change-requests/{cr1}/approve-deploy"), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "step_up_required");
    let (status, _) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/change-requests/{cr1}/approve-deploy"),
        Some(&editor),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let _ = editor_id;
    // Deploying before the builder merged is refused (main is the truth).
    assert!(cra::check_deployable(&env.state.pool, &cr1).await.is_err());

    let release1 = env.approve_and_deploy(&agent, &cr1).await;
    let c = env.cr(&cr1).await;
    let merged = c.merged_sha.clone().unwrap();
    assert_ne!(merged, main_before);
    assert_eq!(site.main_head().unwrap(), merged);
    // History: the merge commit carries the change request, model and tests.
    let repo = git2::Repository::open(&env.builder.site).unwrap();
    let commit = repo
        .find_commit(git2::Oid::from_str(&merged).unwrap())
        .unwrap();
    let trailers = parse_trailers(commit.message().unwrap());
    assert_eq!(trailers["Change-Request"], cr1);
    assert_eq!(trailers["Agent"], builder::agent::AGENT_ID);
    assert_eq!(trailers["Model"], "fixture/claude-opus-5-5");
    assert!(
        trailers["Tests"].starts_with("checks green"),
        "{trailers:?}"
    );
    assert!(
        commit
            .message()
            .unwrap()
            .contains("events: tell attendees how many places are left")
    );
    let timeline = releases::timeline(&env.state.pool, 10).await.unwrap();
    assert_eq!(timeline[0]["id"], json!(release1));
    assert_eq!(timeline[0]["change_request"]["id"], json!(cr1));

    // Live, with no restart: the new RSVP output is served.
    assert_eq!(env.state.release().unwrap().id, release1);
    let ev = event(&env.state, admin_id, "Rust meetup", Some(3)).await;
    let (status, body) = env
        .post("/commands/events.rsvp@1", Some(json!({ "event_id": ev })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["remaining"], 2, "{body}");
    assert_eq!(std::process::id(), pid, "same process: no restart");

    // ── CR 2: a follow-up on existing data (E12-09) ─────────────────────
    let mut people = vec![env.admin.clone()];
    for i in 0..3 {
        let email = format!("guest{i}@example.com");
        users::create(
            &env.state.pool,
            users::NewUser {
                email: &email,
                display_name: "Guest",
                role: Role::Author,
                password: Some(PASSWORD),
            },
        )
        .await
        .unwrap();
        people.push(login(&env.app, &email).await);
    }
    let ev2 = event(&env.state, admin_id, "Hack night", Some(10)).await;
    let _ev3 = event(&env.state, admin_id, "Open source Saturday", None).await;
    for p in &people[1..] {
        for e in [&ev, &ev2] {
            let (status, body) = call(
                &env.app,
                Method::POST,
                "/api/v1/commands/events.rsvp@1",
                Some(p),
                Some(json!({ "event_id": e })),
            )
            .await;
            // ev has 3 places, one taken by the admin above.
            assert!(
                status == StatusCode::OK || body["error"]["code"] == "event_full",
                "{status} {body}"
            );
        }
    }
    let events_before = env.count("SELECT count(*) FROM obj_events_event").await;
    let rsvps_before = env.count("SELECT count(*) FROM obj_events_rsvp").await;
    assert_eq!(events_before, 3);
    assert_eq!(rsvps_before, 6);

    let cr2 = env
        .to_ready(
            &agent,
            "Add an online link to events, for events that also stream online.",
        )
        .await;
    let card = env.card(&cr2).await;
    assert_eq!(card["change_request"]["plan"]["compile_needed"], false);
    assert_eq!(
        card["change_request"]["plan"]["migration_class"],
        "additive"
    );
    // The builder regenerates site-types from the new schema.
    assert_eq!(
        changed_paths(&card),
        [
            "modules/events/schemas/events.event.toml",
            "site-types/src/events.rs"
        ]
    );
    assert!(
        card["change_request"]["review"]["patch"]
            .as_str()
            .unwrap()
            .contains("+    pub online_url: Option<String>,")
    );
    let migrations = card["checks"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "migrations")
        .unwrap()
        .clone();
    assert_eq!(migrations["status"], "passed", "{migrations}");
    // [Request changes] continues the same change request.
    let first_sha = env.cr(&cr2).await.commit_sha.unwrap();
    let (status, _) = env
        .post(
            &format!("/change-requests/{cr2}/request-changes"),
            Some(json!({ "feedback": "Also show the link on the event page." })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(env.cr(&cr2).await.status, "implementing");
    assert_eq!(
        env.builder_jobs(&agent).await,
        [Outcome::Waiting("review".into())],
        "{:?}",
        env.cr(&cr2).await.failure
    );
    let card = env.card(&cr2).await;
    assert_ne!(card["change_request"]["commit_sha"], json!(first_sha));
    assert_eq!(
        changed_paths(&card),
        [
            "modules/events/schemas/events.event.toml",
            "site-types/src/events.rs",
            "themes/default/sections/event-details.jinja",
            "themes/default/templates/event.json"
        ]
    );
    let release2 = env.approve_and_deploy(&agent, &cr2).await;
    assert_eq!(env.state.release().unwrap().id, release2);
    // Every event and RSVP survived the additive migration.
    assert_eq!(
        env.count("SELECT count(*) FROM obj_events_event").await,
        events_before
    );
    assert_eq!(
        env.count("SELECT count(*) FROM obj_events_rsvp").await,
        rsvps_before
    );
    let col = env
        .count(
            "SELECT count(*) FROM information_schema.columns
              WHERE table_schema = current_schema() AND table_name = 'obj_events_event'
                AND column_name = 'online_url'",
        )
        .await;
    assert_eq!(col, 1);
    let applied: i32 =
        sqlx::query_scalar("SELECT version FROM object_types WHERE id = 'events.event'")
            .fetch_one(&env.state.pool)
            .await
            .unwrap();
    assert_eq!(applied, 4);
    // The new field is usable, and the event page shows it.
    let actor = cms_core::objects::Actor {
        id: admin_id,
        role: Role::Admin,
    };
    let mut patch = serde_json::Map::new();
    patch.insert(
        "online_url".into(),
        json!("https://stream.example.com/hack-night"),
    );
    let version: i32 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT version FROM obj_events_event WHERE id = '{ev2}'"
    )))
    .fetch_one(&env.state.pool)
    .await
    .unwrap();
    patch.insert("version".into(), json!(version));
    let updated = cms_core::objects::update(
        &env.state,
        &actor,
        "events.event",
        ev2.parse().unwrap(),
        &patch,
    )
    .await
    .unwrap();
    let slug = updated["slug"].as_str().unwrap().to_string();
    let (status, page) = call(
        &env.app,
        Method::GET,
        &format!("/events/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let html = page.as_str().unwrap();
    assert!(
        html.contains("stream.example.com") && html.contains("Join online"),
        "{html}"
    );

    // ── CR 3: a release that traps rolls back automatically ─────────────
    let cr3 = env
        .to_ready(
            &agent,
            "Show how many places are left in the attendee count too.",
        )
        .await;
    let minted = releases::approval::mint(&env.state, &env.admin_user(admin_id), &cr3, &[])
        .await
        .unwrap();
    assert_eq!(env.cr(&cr3).await.status, "approved");
    assert!(env.builder_jobs(&agent).await.is_empty(), "the merge ran");
    assert_eq!(env.cr(&cr3).await.status, "merged");
    let watch = DeployOptions {
        monitor: Some(MonitorConfig {
            window: Duration::from_secs(120),
            interval: Duration::from_millis(100),
            min_samples: 10,
            ..Default::default()
        }),
        crash_at: None,
        backfill: Default::default(),
    };
    let bad = cra::deploy_when_merged(
        &env.state,
        &cr3,
        &minted.token,
        &watch,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    assert_eq!(env.state.release().unwrap().id, bad);
    // An event without a capacity: the new attendee count traps.
    let started = Instant::now();
    let mut traps = 0;
    while env.state.release().map(|r| r.id) != Some(release2) {
        assert!(started.elapsed() < Duration::from_secs(120), "no rollback");
        let (status, _) = env
            .get(&format!("/queries/events.attendees@1?event_id={}", _ev3))
            .await;
        if status == StatusCode::INTERNAL_SERVER_ERROR {
            traps += 1;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(traps >= 10, "rolled back after {traps} traps");
    let c = env
        .wait_for(&cr3, "rolled_back", Duration::from_secs(10))
        .await;
    assert!(c.failure.unwrap().contains("trap"));
    let row = releases::get(&env.state.pool, bad).await.unwrap().unwrap();
    assert_eq!(row.status, "rolled_back");
    // The previous release is live again and still serves.
    let (status, body) = env
        .get(&format!("/queries/events.attendees@1?event_id={ev2}"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.get("remaining").is_none(),
        "the old code is live: {body}"
    );
    assert_eq!(std::process::id(), pid);
    let _ = &env.tmp;
}

/// E09d-04: the builder dies mid-implement; after a restart the change
/// request is `interrupted`, and resume completes it in the same worktree.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_interrupted_change_request_resumes_after_a_builder_restart() {
    let env = env("agent_resume").await;
    let intake = agent(env.llm.clone(), &env.sdk, None);
    let (status, cr) = env
        .post(
            "/change-requests",
            Some(json!({ "message": "When someone RSVPs to an event, tell them how many places are left." })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = cr["id"].as_str().unwrap().to_string();
    assert_eq!(
        env.builder_jobs(&intake).await,
        [Outcome::Waiting("plan".into())]
    );
    let (status, _) = env
        .post(&format!("/change-requests/{id}/plan/approve"), None)
        .await;
    assert_eq!(status, StatusCode::OK);

    // The builder is killed right after its first edit.
    let dying = agent(env.llm.clone(), &env.sdk, Some(1));
    assert_eq!(env.builder_jobs(&dying).await, [Outcome::Crashed]);
    let wt = SiteRepo::open(&env.builder.site)
        .unwrap()
        .worktree(&id)
        .unwrap();
    let wt_path = wt.path.clone();
    assert!(
        wt.read("modules/events/src/lib.rs")
            .unwrap()
            .contains("pub remaining")
    );
    assert!(
        !wt.read("modules/events/tests/rsvp.rs")
            .unwrap()
            .contains("places_left")
    );
    assert_eq!(env.cr(&id).await.status, "implementing");

    // A new builder starts: the change request shows `interrupted`.
    let restarted = agent(env.llm.clone(), &env.sdk, None);
    assert_eq!(
        restarted.recover(&env.builder).await.unwrap(),
        std::slice::from_ref(&id)
    );
    let c = env.cr(&id).await;
    assert_eq!(c.status, "interrupted");
    assert_eq!(c.interrupted_from.as_deref(), Some("implementing"));
    // Nothing runs until a human chooses resume (or discard).
    assert!(restarted.recover(&env.builder).await.unwrap().is_empty());
    assert_eq!(
        restarted.advance(&env.builder, &id).await.unwrap(),
        Outcome::Idle("interrupted".into())
    );

    let (status, body) = env
        .post(&format!("/change-requests/{id}/resume"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        env.builder_jobs(&restarted).await,
        [Outcome::Waiting("review".into())],
        "{:?}",
        env.cr(&id).await.failure
    );
    let c = env.cr(&id).await;
    assert_eq!(c.status, "ready");
    let wt = SiteRepo::open(&env.builder.site)
        .unwrap()
        .worktree(&id)
        .unwrap();
    assert_eq!(wt.path, wt_path, "the same worktree");
    let lib = wt.read("modules/events/src/lib.rs").unwrap();
    assert_eq!(
        lib.matches("pub remaining").count(),
        1,
        "the first edit ran once"
    );
    assert!(
        wt.read("modules/events/tests/rsvp.rs")
            .unwrap()
            .contains("places_left")
    );
    let events = cra::events(&env.state.pool, &id).await.unwrap();
    assert!(
        events
            .iter()
            .any(|e| e["to"] == "interrupted" && e["data"]["worktree"] == true),
        "{events:?}"
    );
}

/// The latest green checks report of a change request.
async fn green_checks(env: &Env, cr: &str) -> Value {
    sqlx::query_scalar(
        "SELECT report FROM builder_checks WHERE change_request = $1 AND ok
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(cr)
    .fetch_one(&env.state.pool)
    .await
    .unwrap()
}

fn step<'a>(report: &'a Value, name: &str, module: Option<&str>) -> &'a Value {
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name && s["module"].as_str() == module)
        .unwrap_or_else(|| panic!("no {name} step for {module:?}"))
}

/// M0.5 DoD 0.5.1 from scratch (`fixtures/llm/event-new-type.jsonl`): a site
/// made by `cms init` with no modules; one chat request becomes a plan with a
/// new `events` module; on approval the builder (not the agent) writes the
/// module's `Cargo.toml` and `module.toml` from the plan and regenerates
/// `site-types`; the agent writes schemas, code, tests and the event page;
/// a real local build goes green; step-up approval, merge and deploy; then the
/// admin CRUD API, validation, the public page and the capacity check all work
/// live, with no restart.
///
/// Re-key after a deliberate prompt or tool change:
/// `CMS_LLM_FIXTURE_MODE=rekey cargo test -p builder --test agent
/// one_chat_request_adds_an_event_type_from_scratch -- --exact`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_chat_request_adds_an_event_type_from_scratch() {
    let env = env_with("agent_new_type", "event-new-type.jsonl", common::site).await;
    let agent = agent(env.llm.clone(), &env.sdk, None);
    let pid = std::process::id();
    let admin_id = env.admin_id().await;
    let site = env.builder.site.clone();
    assert!(
        !site.join("modules/events").exists(),
        "no events module yet"
    );
    assert!(!site.join("site-types").exists());
    let (status, types) = env.get("/types").await;
    assert_eq!(status, StatusCode::OK);
    assert!(!types.to_string().contains("events.event"));

    // ── Chat → plan with a new module ───────────────────────────────────
    let (status, cr) = env
        .post(
            "/change-requests",
            Some(json!({ "message": "Add events to the site: people can RSVP, with a capacity limit per event." })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{cr}");
    let id = cr["id"].as_str().unwrap().to_string();
    assert_eq!(
        env.builder_jobs(&agent).await,
        [Outcome::Waiting("plan".into())],
        "{:?}",
        env.cr(&id).await.failure
    );
    let card = env.card(&id).await;
    let plan = &card["change_request"]["plan"];
    assert_eq!(card["change_request"]["status"], "planned");
    assert_eq!(plan["new_modules"][0]["id"], "events", "{plan}");
    assert_eq!(plan["migration_class"], "additive");
    assert_eq!(plan["compile_needed"], true);
    // The capability diff the human approves is exactly what the builder will
    // write into module.toml, and the plan shows that file.
    assert_eq!(
        plan["capability_diff"],
        json!(["events: objects:events.*:rw"])
    );
    let shown = plan["scaffold"]["module_toml"]["events"]
        .as_str()
        .unwrap()
        .to_string();
    let shown_manifest = cms_core::extension::Manifest::parse(&shown).unwrap();
    assert_eq!(shown_manifest.capabilities, ["objects:events.*:rw"]);
    assert_eq!(
        shown_manifest.provides.object_types,
        ["events.event", "events.rsvp"]
    );
    assert!(
        SiteRepo::open(&site).unwrap().worktree(&id).is_err(),
        "nothing is written before the plan is approved"
    );

    // ── [Approve plan] → scaffold → implement → green checks → ready ────
    let (status, body) = env
        .post(&format!("/change-requests/{id}/plan/approve"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        env.builder_jobs(&agent).await,
        [Outcome::Waiting("review".into())],
        "{:?}",
        env.cr(&id).await.failure
    );
    let card = env.card(&id).await;
    assert_eq!(card["change_request"]["status"], "ready", "{card}");
    assert_eq!(card["checks"]["ok"], true);
    assert_eq!(card["run"]["iterations"], 1, "green on the first run");
    assert_eq!(card["usage"]["calls"], 6);
    assert_eq!(
        changed_paths(&card),
        [
            "Cargo.toml",
            "modules/events/Cargo.toml",
            "modules/events/module.toml",
            "modules/events/schemas/events.event.toml",
            "modules/events/schemas/events.rsvp.toml",
            "modules/events/src/lib.rs",
            "modules/events/tests/host.toml",
            "modules/events/tests/rsvp.rs",
            "site-types/Cargo.toml",
            // Every site has the platform's commerce types (M9).
            "site-types/src/commerce.rs",
            "site-types/src/events.rs",
            "site-types/src/lib.rs",
            "themes/default/sections/event-details.jinja",
            "themes/default/templates/event.json",
        ]
    );
    // The manifests are the builder's, from the approved plan; the module's
    // capability features come from module.toml (none for objects only).
    let wt = SiteRepo::open(&site).unwrap().worktree(&id).unwrap();
    assert_eq!(wt.read("modules/events/module.toml").unwrap(), shown);
    let cargo: toml::Table =
        toml::from_str(&wt.read("modules/events/Cargo.toml").unwrap()).unwrap();
    let sdk = &cargo["dependencies"]["cms-sdk"];
    assert_eq!(sdk["path"].as_str(), Some(agent.config.sdk_path.as_str()));
    assert!(sdk.get("features").is_none(), "{sdk}");
    let ws: toml::Table = toml::from_str(&wt.read("Cargo.toml").unwrap()).unwrap();
    assert_eq!(
        ws["workspace"]["members"],
        toml::Value::Array(vec!["modules/*".into(), "site-types".into()])
    );
    // site-types is `cms codegen` of the schemas the agent proposed.
    let generated = builder::scaffold::site_types_files(
        &env.builder.core_schemas,
        &wt.path,
        &agent.config.sdk_path,
    )
    .unwrap();
    assert!(generated["src/events.rs"].contains("pub struct Rsvp"));
    for (rel, text) in &generated {
        assert_eq!(&wt.read(&format!("site-types/{rel}")).unwrap(), text);
    }
    // The scaffold is its own builder commit, before the agent's work.
    let repo = git2::Repository::open(&wt.path).unwrap();
    let mut walk = repo.revwalk().unwrap();
    walk.push_head().unwrap();
    let scaffold = walk
        .map(|oid| repo.find_commit(oid.unwrap()).unwrap())
        .find(|c| c.message().unwrap().contains("scaffold module events"))
        .expect("a scaffold commit");
    assert_eq!(scaffold.author().name().unwrap(), "wordrust builder");
    let files = scaffold.tree().unwrap();
    assert!(
        files
            .get_path(Path::new("modules/events/module.toml"))
            .is_ok()
    );
    assert!(files.get_path(Path::new("modules/events/src")).is_err());
    let events = cra::events(&env.state.pool, &id).await.unwrap();
    assert!(
        events
            .iter()
            .any(|e| e["to"] == "implementing"
                && e["data"]["scaffold"]["modules"] == json!(["events"])),
        "{events:?}"
    );
    // The module's own tests ran in the checks, natively and on the host.
    let report = green_checks(&env, &id).await;
    for name in ["clippy", "test-native", "build-wasm", "test-host"] {
        assert_eq!(step(&report, name, Some("events"))["status"], "passed");
    }
    assert_eq!(step(&report, "migrations", None)["status"], "passed");
    let native = step(&report, "test-native", Some("events"))["log"]
        .as_str()
        .unwrap();
    assert!(
        native.contains("rsvps_stop_at_capacity_and_a_full_event_writes_nothing"),
        "{native}"
    );
    let host = step(&report, "test-host", Some("events"))["log"]
        .as_str()
        .unwrap();
    assert!(host.contains("50 RSVPs for 10 places"), "{host}");

    // ── [Approve & deploy] with step-up → merge → live ──────────────────
    let release = env.approve_and_deploy(&agent, &id).await;
    assert_eq!(env.state.release().unwrap().id, release);
    let merged = env.cr(&id).await.merged_sha.unwrap();
    assert_eq!(SiteRepo::open(&site).unwrap().main_head().unwrap(), merged);
    assert!(site.join("modules/events/module.toml").is_file());

    // Generated admin CRUD: the type is listed and editable over the API.
    let (status, types) = env.get("/types").await;
    assert_eq!(status, StatusCode::OK);
    assert!(types.to_string().contains("events.event"), "{types}");
    let (status, created) = env
        .post(
            "/objects/events.event",
            Some(json!({ "title": "Rust meetup", "starts_at": "2027-03-01T18:00:00Z", "capacity": 3, "status": "published" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let ev = created["id"].as_str().unwrap().to_string();
    let (status, list) = env.get("/objects/events.event").await;
    assert_eq!(status, StatusCode::OK);
    assert!(list.to_string().contains("Rust meetup"), "{list}");
    // Validation from the schema.
    for bad in [
        json!({ "starts_at": "2027-03-01T18:00:00Z" }),
        json!({ "title": "Negative", "starts_at": "2027-03-01T18:00:00Z", "capacity": -1 }),
        json!({ "title": "Backwards", "starts_at": "2027-03-01T18:00:00Z", "ends_at": "2027-02-01T18:00:00Z" }),
    ] {
        let (status, body) = env.post("/objects/events.event", Some(bad.clone())).await;
        assert!(
            status.is_client_error(),
            "{bad} should be refused: {status} {body}"
        );
    }

    // The public page.
    let slug = created["slug"].as_str().unwrap();
    let (status, page) = call(
        &env.app,
        Method::GET,
        &format!("/events/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let html = page.as_str().unwrap();
    assert!(
        html.contains("Rust meetup") && html.contains("3 places"),
        "{html}"
    );

    // RSVP over HTTP, then over capacity.
    let (status, body) = env
        .post("/commands/events.rsvp@1", Some(json!({ "event_id": ev })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["remaining"], 2, "{body}");

    // Capacity holds under concurrency on the live release: 20 parallel RSVPs
    // for 5 places admit exactly 5; the rest get the module's `event_full`.
    let popular = event(&env.state, admin_id, "Popular", Some(5)).await;
    let mut tasks = Vec::new();
    for i in 0..20 {
        let user = users::create(
            &env.state.pool,
            users::NewUser {
                email: &format!("rsvp{i}@example.com"),
                display_name: "Guest",
                role: Role::Author,
                password: None,
            },
        )
        .await
        .unwrap();
        let state = env.state.clone();
        let event_id = popular.clone();
        tasks.push(tokio::spawn(async move {
            let actor = cms_core::objects::Actor {
                id: user.id,
                role: Role::Author,
            };
            let name = "events.rsvp@1";
            let entry =
                cms_core::extension::dispatch::command_entry(&state, name, Some(&actor)).unwrap();
            cms_core::extension::dispatch::run_command(
                &state,
                name,
                &entry,
                Some(&actor),
                None,
                json!({ "event_id": event_id }),
            )
            .await
            .unwrap()
        }));
    }
    let (mut ok, mut full) = (0, 0);
    for t in tasks {
        let r = t.await.unwrap();
        match r.status {
            StatusCode::OK => ok += 1,
            StatusCode::UNPROCESSABLE_ENTITY if r.body["error"]["code"] == "event_full" => {
                full += 1
            }
            other => panic!("unexpected {other}: {}", r.body),
        }
    }
    assert_eq!((ok, full), (5, 15));
    assert_eq!(
        env.count(&format!(
            "SELECT count(*) FROM obj_events_rsvp WHERE event_id = '{popular}' AND deleted_at IS NULL"
        ))
        .await,
        5
    );
    // One more over HTTP: the module's error, as a 422.
    let (status, body) = env
        .post(
            "/commands/events.rsvp@1",
            Some(json!({ "event_id": popular })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "event_full");
    assert_eq!(std::process::id(), pid, "same process: no restart");
}

/// The press-titles fixture plugin, zipped in its folder.
fn press_titles_zip() -> Vec<u8> {
    use std::io::Write;
    let dir = common::repo_root().join("fixtures/plugins/press-titles");
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = format!("press-titles/{}", e.file_name().to_string_lossy());
            w.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(&std::fs::read(e.path()).unwrap()).unwrap();
        }
        w.finish().unwrap();
    }
    buf.into_inner()
}

/// E16c-12: a WordPress plugin through the conversion pipeline, driven by a
/// recorded model (`fixtures/llm/press-titles-conversion.jsonl`): upload →
/// licence and inventory → the gate's decision → the goldens recorded with
/// the oracle → a change request whose agent reads the plugin, plans one
/// module, implements it → the checks, goldens included → ready, with the
/// module's licence, origin and conversion report written by the builder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wordpress_plugin_converts_through_the_pipeline() {
    let env = env_with(
        "agent_conversion",
        "press-titles-conversion.jsonl",
        common::site,
    )
    .await;
    let agent = agent(env.llm.clone(), &env.sdk, None);
    let admin_id = env.admin_id().await;
    let pool = &env.state.pool;

    let c = cms_core::plugin_conversions::upload(
        pool,
        admin_id,
        "press-titles.zip",
        press_titles_zip(),
    )
    .await
    .unwrap();
    assert_eq!(c.licence["class"], "gpl");
    let d = cms_core::plugin_conversions::Decision {
        mode: "source-informed".into(),
        attest: true,
        licence: None,
    };
    cms_core::plugin_conversions::decide(pool, admin_id, c.id, &d)
        .await
        .unwrap();
    // The goldens recorded with the oracle, as tools/oracle/selftest.sh keeps them.
    let goldens_dir = common::repo_root().join("examples/modules/press-titles/tests/goldens");
    let mut files = serde_json::Map::new();
    for e in std::fs::read_dir(&goldens_dir).unwrap().flatten() {
        let v: Value = serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap();
        files.insert(e.file_name().to_string_lossy().into_owned(), v);
    }
    let (status, body) = call(
        &env.app,
        Method::PUT,
        &format!("/api/v1/plugin-conversions/{}/goldens", c.id),
        Some(&env.admin),
        Some(json!({ "files": files })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // ── Convert → the agent reads the plugin and plans one module ────────
    let (status, body) = env
        .post(&format!("/plugin-conversions/{}/convert", c.id), None)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let id = body["change_request"].as_str().unwrap().to_string();
    let request = env.cr(&id).await.request.unwrap_or_default();
    assert!(
        request.contains("Mode: source-informed") && request.contains("plugin_source"),
        "{request}"
    );
    assert_eq!(
        env.builder_jobs(&agent).await,
        [Outcome::Waiting("plan".into())],
        "{:?}",
        env.cr(&id).await.failure
    );
    let card = env.card(&id).await;
    let plan = &card["change_request"]["plan"];
    assert_eq!(plan["new_modules"][0]["id"], "press_titles", "{plan}");
    // The manifest the human approves carries the conversion's licence and origin.
    let shown = plan["scaffold"]["module_toml"]["press_titles"]
        .as_str()
        .unwrap();
    let manifest = cms_core::extension::Manifest::parse(shown).unwrap();
    assert_eq!(manifest.license, "GPL-2.0-or-later");
    let origin = manifest.origin.unwrap();
    assert_eq!(origin.kind, "wp-conversion");
    assert_eq!(origin.mode.as_deref(), Some("source-informed"));
    assert_eq!(origin.source.as_deref(), Some("press-titles@1.0.0"));
    assert!(
        origin
            .attribution
            .unwrap()
            .starts_with("Based on Press Titles")
    );

    // ── [Approve plan] → scaffold (goldens, report) → implement → ready ──
    let (status, body) = env
        .post(&format!("/change-requests/{id}/plan/approve"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        env.builder_jobs(&agent).await,
        [Outcome::Waiting("review".into())],
        "{:?}",
        env.cr(&id).await.failure
    );
    let card = env.card(&id).await;
    assert_eq!(card["change_request"]["status"], "ready", "{card}");
    assert_eq!(card["checks"]["ok"], true);
    let step = |name: &str| {
        card["checks"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("no {name} step: {}", card["checks"]))
    };
    assert_eq!(step("goldens")["status"], "passed");
    assert_eq!(step("goldens")["summary"], "2 of 2 goldens pass (100.0%).");
    assert_eq!(step("conversion")["status"], "passed");
    let files = changed_paths(&card);
    for f in [
        "modules/press_titles/CONVERSION.md",
        "modules/press_titles/module.toml",
        "modules/press_titles/src/lib.rs",
        "modules/press_titles/tests/goldens/page-title-is-marked.json",
        "modules/press_titles/tests/goldens/setup.json",
    ] {
        assert!(files.iter().any(|p| p == f), "{f}: {files:?}");
    }
    let wt = SiteRepo::open(&env.builder.site)
        .unwrap()
        .worktree(&id)
        .unwrap();
    let report =
        std::fs::read_to_string(wt.path.join("modules/press_titles/CONVERSION.md")).unwrap();
    assert!(report.contains("**Mode:** source-informed"), "{report}");
    let (_, conv) = env.get(&format!("/plugin-conversions/{}", c.id)).await;
    assert_eq!(conv["change_request"], id.as_str());
}
