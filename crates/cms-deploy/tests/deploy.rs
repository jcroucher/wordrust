//! Releases end to end with real modules: the example `events` and `hostile`
//! modules compiled to wasm32-wasip2, assembled into artifacts, approved,
//! deployed into a running app and rolled back (E10-03, E10-05).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use cms_core::auth::Role;
use cms_core::extension::{Invocation, InvocationKind, Outcome};
use cms_core::releases::{self, DeployOptions, MonitorConfig, change_requests};
use cms_core::types::TypeRegistry;
use cms_core::{AppState, Config, db, server, users};
use cms_deploy::SiteLoader;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

const PASSWORD: &str = "correct horse battery";

/// The test database: `wordrust_test`, or `CMS_TEST_DB` so parallel runs
/// (several worktrees or agents) don't wipe each other's schemas.
pub fn test_db() -> String {
    std::env::var("CMS_TEST_DB").unwrap_or_else(|_| "wordrust_test".into())
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Builds the example modules once, one cargo invocation per module (Cargo
/// unifies features within one build).
fn wasm_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let examples = root().join("examples");
        let home = std::env::var("HOME").unwrap_or_default();
        let path = format!(
            "{home}/.cargo/bin:{}",
            std::env::var("PATH").unwrap_or_default()
        );
        for module in ["events", "hostile", "phases"] {
            let out = Command::new("cargo")
                .args([
                    "build",
                    "--release",
                    "--target",
                    "wasm32-wasip2",
                    "-p",
                    module,
                ])
                .current_dir(&examples)
                .env("PATH", &path)
                .env_remove("RUSTFLAGS")
                .env_remove("CARGO_TARGET_DIR")
                .output()
                .expect("running cargo for the example modules");
            assert!(
                out.status.success(),
                "building {module} failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        examples.join("target/wasm32-wasip2/release")
    })
}

fn base_options(db: &str) -> PgConnectOptions {
    let url = std::env::var("CMS_TEST_DATABASE_URL")
        .unwrap_or_else(|_| format!("postgres:///{db}?host=/tmp"));
    let options = PgConnectOptions::from_str(&url).expect("test database URL");
    let has_user = url
        .split_once("://")
        .is_some_and(|(_, rest)| rest.split(['/', '?']).next().unwrap_or("").contains('@'));
    let options = if has_user {
        options
    } else {
        options.username(&std::env::var("USER").unwrap_or_else(|_| "postgres".into()))
    };
    options.database(db)
}

struct Site {
    state: AppState,
    tmp: tempfile::TempDir,
}

async fn site(name: &str) -> Site {
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(base_options("postgres"))
        .await
        .expect("connect to postgres");
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1)")
            .bind(test_db())
            .fetch_one(&admin)
            .await
            .unwrap();
    if !exists {
        let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE DATABASE \"{}\"",
            test_db()
        )))
        .execute(&admin)
        .await;
    }
    let schema = format!("d_{name}");
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(base_options(&test_db()))
        .await
        .unwrap();
    // A drop takes a lock per object until it commits (hundreds per schema),
    // and many tests dropping at once overflow Postgres's shared lock table
    // ("out of shared memory") on a re-run, when the schemas exist: one at a
    // time. The statements run as one implicit transaction, so the lock is
    // held exactly as long as the drop's.
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "SELECT pg_advisory_xact_lock(7246001); \
         DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema};"
    )))
    .execute(&admin)
    .await
    .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(24)
        .connect_with(base_options(&test_db()).options([("search_path", schema.as_str())]))
        .await
        .unwrap();
    let types = TypeRegistry::load(&root().join("schemas")).unwrap();
    db::migrate(&pool, &types).await.unwrap();
    let data_dir = std::env::temp_dir().join("wordrust-deploy-test").join(name);
    let _ = std::fs::remove_dir_all(&data_dir);
    let config = Config {
        data_dir,
        base_url: "http://test.local".into(),
        schemas_dir: root().join("schemas"),
        admin_dir: root().join("target/no-admin-in-tests"),
        ..Config::default()
    };
    let state = AppState::new(config, pool, types);
    state.set_release_loader(Arc::new(SiteLoader));
    users::create(
        &state.pool,
        users::NewUser {
            email: "admin@example.com",
            display_name: "Admin",
            role: Role::Admin,
            password: Some(PASSWORD),
        },
    )
    .await
    .unwrap();
    Site {
        state,
        tmp: tempfile::tempdir().unwrap(),
    }
}

fn commit() -> String {
    let id = Uuid::now_v7().simple().to_string();
    format!("{id}{}", &id[..8])
}

/// Assembles, installs and approves an artifact with `modules`. `version`
/// overrides a module's version (a new build of the same code).
async fn approved(
    site: &Site,
    modules: &[&str],
    hostile_version: Option<&str>,
) -> (String, String) {
    let commit = commit();
    let mut inputs = Vec::new();
    for id in modules {
        // `phases@0.2.0`: the phases module at another version (a new build).
        let (id, version) = id.split_once('@').unwrap_or((id, ""));
        let id = &id;
        let mut dir = root().join("examples/modules").join(id);
        if *id == "phases" {
            // The fixture's schema lives with these tests, not in examples/
            // (so `examples/site-types` stays the events module's alone).
            let copy = site.tmp.path().join(format!("{id}-{commit}/{id}"));
            std::fs::create_dir_all(copy.join("schemas")).unwrap();
            let version = if version.is_empty() { "0.1.0" } else { version };
            let text = std::fs::read_to_string(dir.join("module.toml"))
                .unwrap()
                .replace("version = \"0.1.0\"", &format!("version = \"{version}\""));
            std::fs::write(copy.join("module.toml"), text).unwrap();
            std::fs::copy(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/phases.note.toml"),
                copy.join("schemas/phases.note.toml"),
            )
            .unwrap();
            dir = copy;
        }
        if *id == "hostile" {
            // The host-test fixture's wildcard on another module's namespace is
            // refused by the registry (E08-02); a site would name the type.
            let copy = site.tmp.path().join(format!("hostile-{commit}/hostile"));
            std::fs::create_dir_all(&copy).unwrap();
            let mut text = std::fs::read_to_string(dir.join("module.toml"))
                .unwrap()
                .replace("objects:events.*:rw", "objects:events.event:rw");
            if let Some(v) = hostile_version {
                text = text.replace("version = \"0.1.0\"", &format!("version = \"{v}\""));
            }
            std::fs::write(copy.join("module.toml"), text).unwrap();
            dir = copy;
        }
        inputs.push(cms_release::ModuleInput {
            dir,
            wasm: wasm_dir().join(format!("{id}.wasm")),
        });
    }
    let out = site.tmp.path().join(format!("build-{commit}"));
    cms_release::assemble(
        &cms_release::ArtifactInputs {
            commit: commit.clone(),
            modules: inputs,
            ..Default::default()
        },
        &out,
    )
    .unwrap();
    let m = releases::install_artifact(&site.state, &out).unwrap();
    let cr = change_requests::create(&site.state.pool, &format!("Modules {modules:?}"), None)
        .await
        .unwrap();
    change_requests::set_artifact(&site.state.pool, &cr.id, &commit, &m.artifact_hash())
        .await
        .unwrap();
    let mint = |confirm: Vec<String>| {
        let cr = cr.id.clone();
        async move {
            releases::approval::mint_with_password(
                &site.state,
                "admin@example.com",
                PASSWORD,
                &cr,
                &confirm,
            )
            .await
        }
    };
    // A release that removes a module whose data is set to be purged is
    // approved only with that module's id typed.
    let purges = cms_core::extension::lifecycle::purged_by(
        &site.state.pool,
        &releases::dir(&site.state, &commit),
    )
    .await
    .unwrap();
    if !purges.is_empty() {
        for wrong in [vec![], vec!["something else".to_string()]] {
            let err = mint(wrong).await.unwrap_err();
            assert_eq!(err.code, "purge_confirmation_required");
            assert!(
                purges.iter().all(|m| err.message.contains(m.as_str())),
                "{}",
                err.message
            );
        }
    }
    let token = mint(purges).await.unwrap().token;
    (token, commit)
}

fn quiet() -> DeployOptions {
    DeployOptions {
        monitor: Some(MonitorConfig {
            window: Duration::ZERO,
            ..Default::default()
        }),
        crash_at: None,
        backfill: Default::default(),
    }
}

async fn post_command(state: &AppState, name: &str, body: Value) -> (StatusCode, Value) {
    let res = server::app(state.clone())
        .oneshot(
            Request::post(format!("/api/v1/commands/{name}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let bytes = http_body_util::BodyExt::collect(res.into_body())
        .await
        .unwrap()
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn echo(text: &str) -> Invocation {
    Invocation {
        module: "hostile".into(),
        kind: InvocationKind::Command,
        name: "hostile.echo@1".into(),
        input: cms_core::extension::codec::json_to_cbor(&json!({ "text": text })),
        caller: None,
        key: None,
        request_id: Uuid::now_v7(),
    }
}

#[tokio::test]
async fn a_release_goes_live_without_a_restart_and_in_flight_calls_finish_on_the_old_one() {
    let site = site("activate").await;
    let state = &site.state;
    let pid = std::process::id();

    // Before: no modules, no events types.
    assert!(state.registry().command("events.rsvp@1").is_none());
    let (token, commit) = approved(&site, &["events", "hostile"], None).await;
    let started = Instant::now();
    let first = releases::deploy(state, &token, Some(&commit), &quiet())
        .await
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "activation took {:?}",
        started.elapsed()
    );
    assert_eq!(state.release().unwrap().id, first);
    assert!(state.registry().command("events.rsvp@1").is_some());
    assert!(state.types().content("events.event").is_some());
    let (status, body) = post_command(state, "hostile.echo@1", json!({ "text": "hi" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["text"], "hi");

    // A second build of the same modules. While it deploys, callers holding
    // the old set keep calling it, and HTTP traffic keeps flowing.
    let (token, commit) = approved(&site, &["events", "hostile"], Some("0.1.1")).await;
    let old = state.active();
    let in_flight = {
        let state = state.clone();
        let old = old.clone();
        tokio::spawn(async move {
            let mut ok = 0;
            for i in 0..200 {
                match old.runtime.invoke(&state, echo(&i.to_string())).await {
                    Ok(Outcome::Ok(_)) => ok += 1,
                    other => panic!("in-flight call failed: {other:?}"),
                }
            }
            ok
        })
    };
    let traffic = {
        let state = state.clone();
        tokio::spawn(async move {
            for i in 0..40 {
                let (status, body) =
                    post_command(&state, "hostile.echo@1", json!({ "text": i.to_string() })).await;
                assert_eq!(status, StatusCode::OK, "{body}");
            }
        })
    };
    let second = releases::deploy(state, &token, Some(&commit), &quiet())
        .await
        .unwrap();
    assert_eq!(in_flight.await.unwrap(), 200);
    traffic.await.unwrap();
    assert_eq!(state.release().unwrap().id, second);
    assert_eq!(old.release.as_ref().unwrap().id, first);
    let versions: Vec<String> = state
        .runtime()
        .manifests()
        .iter()
        .filter(|m| m.id == "hostile")
        .map(|m| m.version.clone())
        .collect();
    assert_eq!(versions, ["0.1.1"]);
    assert_eq!(std::process::id(), pid, "same process: no restart");
}

#[tokio::test]
async fn a_release_that_traps_rolls_back_and_keeps_data_written_meanwhile() {
    let site = site("auto_rollback").await;
    let state = &site.state;
    let (token, commit) = approved(&site, &["events"], None).await;
    let good = releases::deploy(state, &token, Some(&commit), &quiet())
        .await
        .unwrap();

    let (token, commit) = approved(&site, &["events", "hostile"], None).await;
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
    let bad = releases::deploy(state, &token, Some(&commit), &watch)
        .await
        .unwrap();
    assert!(state.registry().command("hostile.trap@1").is_some());

    // Data written while the bad release is live.
    let admin = cms_core::objects::Actor {
        id: users::find_by_email(&state.pool, "admin@example.com")
            .await
            .unwrap()
            .unwrap()
            .id,
        role: Role::Admin,
    };
    let mut event = serde_json::Map::new();
    event.insert("title".into(), json!("Meanwhile"));
    event.insert("starts_at".into(), json!("2027-01-01T10:00:00Z"));
    event.insert("capacity".into(), json!(10));
    cms_core::objects::create(state, &admin, "events.event", &event)
        .await
        .unwrap();

    // Every call traps (500) until the monitor rolls the release back, after
    // which the command no longer exists (404).
    let started = Instant::now();
    let mut traps = 0;
    while state.release().map(|r| r.id) != Some(good) {
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "no rollback within 2 minutes"
        );
        let (status, _) = post_command(state, "hostile.trap@1", json!({})).await;
        match status {
            StatusCode::INTERNAL_SERVER_ERROR => traps += 1,
            StatusCode::NOT_FOUND => {}
            other => panic!("unexpected {other}"),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(traps >= 10, "rolled back after {traps} traps");
    let row = releases::get(&state.pool, bad).await.unwrap().unwrap();
    assert_eq!(row.status, "rolled_back");
    assert!(
        row.rollback_reason
            .as_deref()
            .unwrap_or_default()
            .contains("trap"),
        "{:?}",
        row.rollback_reason
    );
    assert!(state.registry().command("hostile.trap@1").is_none());
    let (status, _) = post_command(state, "hostile.trap@1", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the bad module is gone");
    let kept: i64 =
        sqlx::query_scalar("SELECT count(*) FROM obj_events_event WHERE title = 'Meanwhile'")
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(kept, 1, "data isn't rolled back");
}

async fn notes(state: &AppState) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT text FROM obj_phases_note WHERE deleted_at IS NULL ORDER BY created_at, text",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap()
}

async fn install_row(state: &AppState) -> Option<(String, String)> {
    sqlx::query_as("SELECT version, status FROM module_installs WHERE module = 'phases'")
        .fetch_optional(&state.pool)
        .await
        .unwrap()
}

async fn deploy_modules(site: &Site, modules: &[&str]) -> Uuid {
    let (token, commit) = approved(site, modules, None).await;
    releases::deploy(&site.state, &token, Some(&commit), &quiet())
        .await
        .unwrap()
}

#[tokio::test]
async fn lifecycle_phases_run_at_the_right_activations() {
    use cms_core::extension::lifecycle::Phase;
    let site = site("lifecycle").await;
    let state = &site.state;
    let runs = |phase| state.lifecycle_runs.count("phases", phase);

    // First activation: install (a write), then start (read-only: its
    // attempted write is refused).
    deploy_modules(&site, &["phases"]).await;
    assert_eq!(notes(state).await, ["Seeded by install"]);
    assert_eq!(
        install_row(state).await,
        Some(("0.1.0".into(), "installed".into()))
    );
    assert_eq!(
        (runs(Phase::Install), runs(Phase::Start), runs(Phase::Stop)),
        (1, 1, 0)
    );

    // Another build at the same version: no install or migrate; the outgoing
    // set stops and the new one starts, once each.
    deploy_modules(&site, &["phases"]).await;
    assert_eq!(notes(state).await, ["Seeded by install"]);
    assert_eq!((runs(Phase::Install), runs(Phase::Migrate)), (1, 0));
    assert_eq!((runs(Phase::Start), runs(Phase::Stop)), (2, 1));

    // A new version: migrate with the old version.
    deploy_modules(&site, &["phases@0.2.0"]).await;
    assert_eq!(
        notes(state).await,
        ["Seeded by install", "Migrated from 0.1.0"]
    );
    assert_eq!(
        install_row(state).await,
        Some(("0.2.0".into(), "installed".into()))
    );
    assert_eq!((runs(Phase::Migrate), runs(Phase::Start)), (1, 3));

    // Another node following the release starts it once, and installs nothing.
    let node = AppState::new(
        state.config.clone(),
        state.pool.clone(),
        TypeRegistry::load(&root().join("schemas")).unwrap(),
    );
    node.set_release_loader(Arc::new(SiteLoader));
    releases::sync_active(&node).await.unwrap();
    assert_eq!(
        (
            node.lifecycle_runs.count("phases", Phase::Start),
            node.lifecycle_runs.count("phases", Phase::Install),
            node.lifecycle_runs.count("phases", Phase::Migrate),
        ),
        (1, 0, 0)
    );
    releases::sync_active(&node).await.unwrap();
    assert_eq!(
        node.lifecycle_runs.count("phases", Phase::Start),
        1,
        "no new activation"
    );
    assert_eq!(notes(state).await.len(), 2, "start never wrote");
}

#[tokio::test]
async fn uninstall_keeps_the_data_unless_purge_was_chosen() {
    use cms_core::extension::lifecycle::{self, Phase, Retention};
    // Keep (the default): the uninstall hook runs, the table and rows stay.
    let kept = site("uninstall_keep").await;
    let state = &kept.state;
    deploy_modules(&kept, &["phases"]).await;
    deploy_modules(&kept, &[]).await;
    assert_eq!(state.lifecycle_runs.count("phases", Phase::Uninstall), 1);
    assert_eq!(notes(state).await, ["Seeded by install", "Uninstall ran"]);
    assert_eq!(
        install_row(state).await,
        Some(("0.1.0".into(), "uninstalled".into()))
    );
    // Coming back installs again, next to the kept data.
    deploy_modules(&kept, &["phases"]).await;
    assert_eq!(state.lifecycle_runs.count("phases", Phase::Install), 2);
    assert_eq!(notes(state).await.len(), 3);

    // Purge: the module's items are deleted; its table stays.
    let purged = site("uninstall_purge").await;
    let state = &purged.state;
    deploy_modules(&purged, &["phases"]).await;
    lifecycle::set_retention(&state.pool, "phases", Retention::Purge)
        .await
        .unwrap();
    // What else core keeps for the module: a setting, a job, an email; and
    // another module's setting, which must survive.
    for sql in [
        "INSERT INTO settings (key, value) VALUES ('module.phases.greeting', '\"hi\"')",
        "INSERT INTO settings (key, value) VALUES ('module.phasesx.greeting', '\"keep me\"')",
        "INSERT INTO jobs (id, name, module) VALUES (gen_random_uuid(), 'phases.remind', 'phases')",
        "INSERT INTO emails (id, module, template, to_addr) VALUES (gen_random_uuid(), 'phases', 't', 'someone@example.com')",
    ] {
        sqlx::query(sql).execute(&state.pool).await.unwrap();
    }
    // One item soft-deleted already: a purge erases it too.
    sqlx::query("UPDATE obj_phases_note SET deleted_at = now()")
        .execute(&state.pool)
        .await
        .unwrap();
    deploy_modules(&purged, &[]).await;
    let left = |sql: &'static str| async move {
        sqlx::query_scalar::<_, i64>(sql)
            .fetch_one(&state.pool)
            .await
            .unwrap()
    };
    assert_eq!(
        left("SELECT count(*) FROM obj_phases_note").await,
        0,
        "every row, deleted or not"
    );
    assert_eq!(
        left("SELECT count(*) FROM settings WHERE key LIKE 'module.phases.%'").await,
        0
    );
    assert_eq!(
        left("SELECT count(*) FROM settings WHERE key = 'module.phasesx.greeting'").await,
        1
    );
    assert_eq!(
        left("SELECT count(*) FROM jobs WHERE module = 'phases'").await,
        0
    );
    assert_eq!(
        left("SELECT count(*) FROM emails WHERE module = 'phases'").await,
        0
    );
    let table: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.tables
          WHERE table_schema = current_schema() AND table_name = 'obj_phases_note')",
    )
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert!(
        table,
        "tables are only dropped by the physical-cleanup action"
    );
    assert!(
        lifecycle::set_retention(&state.pool, "nobody", Retention::Keep)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_purge_happens_only_once_the_removing_release_is_committed() {
    use cms_core::extension::lifecycle::{self, Retention};
    let site = site("uninstall_crash").await;
    let state = &site.state;
    deploy_modules(&site, &["phases"]).await;
    lifecycle::set_retention(&state.pool, "phases", Retention::Purge)
        .await
        .unwrap();
    // Killed right after the pointer moved: the module is uninstalled (that
    // commits with the pointer) but nothing is purged.
    let (token, commit) = approved(&site, &[], None).await;
    let id = releases::begin(state, &token, Some(&commit)).await.unwrap();
    let opts = DeployOptions {
        crash_at: Some(releases::Stage::AfterCommit),
        ..quiet()
    };
    assert!(releases::run(state, id, &opts).await.is_err());
    assert_eq!(
        install_row(state).await,
        Some(("0.1.0".into(), "uninstalled".into()))
    );
    assert_eq!(notes(state).await, ["Seeded by install", "Uninstall ran"]);
}

/// A fresh database `wordrust_dpl_<name>` on the test server; its URL.
async fn fresh_database(name: &str) -> String {
    let db = format!("wordrust_dpl_{name}");
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(base_options("postgres"))
        .await
        .unwrap();
    for sql in [
        format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"),
        format!("CREATE DATABASE {db}"),
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&admin)
            .await
            .unwrap();
    }
    let raw = std::env::var("CMS_TEST_DATABASE_URL").unwrap_or_else(|_| {
        let user = std::env::var("USER").unwrap_or_else(|_| "postgres".into());
        format!("postgres://{user}@localhost/postgres?host=/tmp")
    });
    let mut url = url::Url::parse(&raw).unwrap();
    url.set_path(&format!("/{db}"));
    url.to_string()
}

async fn drop_database(name: &str) {
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(base_options("postgres"))
        .await
        .unwrap();
    let sql = format!("DROP DATABASE IF EXISTS wordrust_dpl_{name} WITH (FORCE)");
    let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&admin)
        .await;
}

fn copy_rows(dir: &Path, table: &str) -> String {
    std::fs::read_to_string(dir.join(format!("db/{table}.copy"))).unwrap()
}

#[tokio::test]
async fn a_purge_reaches_older_backups_and_a_restore_of_an_unreached_copy() {
    use cms_core::extension::lifecycle::{self, Retention};
    use cms_core::ops::{backup, bundle, purges, restore, snapshot};
    let site = site("purge_backups").await;
    let state = &site.state;
    let data_root = state.config.data_root();
    deploy_modules(&site, &["phases"]).await;
    sqlx::query(
        "INSERT INTO emails (id, module, template, to_addr)
         VALUES (gen_random_uuid(), 'phases', 't', 'someone@example.com')",
    )
    .execute(&state.pool)
    .await
    .unwrap();
    // Before the purge: a backup, an export bundle in data/backups/exports,
    // and a copy of that bundle somewhere the scrub can't reach.
    let older = backup::create(&state.config, &state.pool, "manual", None)
        .await
        .unwrap();
    assert!(copy_rows(&older.dir, "obj_phases_note").contains("Seeded by install"));
    assert!(copy_rows(&older.dir, "emails").contains("someone@example.com"));
    let (export, _) = bundle::export(&state.config, &state.pool, None)
        .await
        .unwrap();
    let elsewhere = site.tmp.path().join("elsewhere.zip");
    std::fs::copy(&export, &elsewhere).unwrap();

    lifecycle::set_retention(&state.pool, "phases", Retention::Purge)
        .await
        .unwrap();
    deploy_modules(&site, &[]).await;
    let ledger = purges::entries(&data_root).unwrap();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].module, "phases");
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs WHERE name = $1")
        .bind(purges::JOB)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(queued, 1, "the scrub is queued");
    // A backup taken after the purge has nothing to scrub.
    let newer = backup::create(&state.config, &state.pool, "manual", None)
        .await
        .unwrap();

    let scratch = fresh_database("purge_scratch").await;
    // The grace period (7 days by default): backups aren't touched yet, and
    // the queued scrub waits for it.
    let run_at: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT run_at FROM jobs WHERE name = $1")
            .bind(purges::JOB)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(run_at, ledger[0].due());
    assert_eq!((ledger[0].due() - ledger[0].at).num_days(), 7);
    assert!(
        purges::scrub(&state.config, &state.pool, Some(&scratch))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(copy_rows(&older.dir, "obj_phases_note").contains("Seeded by install"));
    let later = chrono::Utc::now() + chrono::Duration::days(8);
    // The off-host copy: a restic stand-in that fails first, then works.
    let log = site.tmp.path().join("restic.log");
    let fake = |name: &str, fail: bool| {
        let bin = site.tmp.path().join(name);
        let body = if fail {
            "echo 'repository unreachable' >&2\nexit 1".to_string()
        } else {
            format!(
                "if [ \"$1\" = snapshots ]; then echo '[{{\"id\":\"old1\",\"paths\":[\"{}\"]}}]'; fi\nexit 0",
                older.dir.display()
            )
        };
        std::fs::write(
            &bin,
            format!("#!/bin/sh\necho \"$*\" >> {}\n{body}\n", log.display()),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let password = site.tmp.path().join("restic.pw");
        std::fs::write(&password, "pw").unwrap();
        backup::Restic {
            repository: "s3:example/bucket".into(),
            password_file: password,
            bin,
        }
    };
    let err = purges::scrub_with(
        &state.config,
        &state.pool,
        Some(&scratch),
        Some(&fake("restic-down", true)),
        later,
    )
    .await
    .expect_err("the off-host replace failed");
    assert!(format!("{err:#}").contains("retried next run"), "{err:#}");
    let pending = data_root.backups().join(purges::OFFSITE_PENDING);
    assert_eq!(
        std::fs::read_to_string(&pending).unwrap().trim(),
        older.manifest.id,
        "the local copy is scrubbed; the off-host one is still owed"
    );
    // The next run has nothing left to scrub locally but replaces the copy.
    std::fs::write(&log, "").unwrap();
    let retried = purges::scrub_with(
        &state.config,
        &state.pool,
        Some(&scratch),
        Some(&fake("restic-up", false)),
        later,
    )
    .await
    .unwrap();
    assert!(retried.is_empty());
    assert!(!pending.exists());
    assert!(
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("forget --prune old1")
    );
    // The older backup: no notes, no email, the purge recorded, still valid.
    let m = snapshot::Manifest::read(&older.dir).unwrap();
    assert!(m.purges.contains(&ledger[0].id));
    assert_eq!(m.tables["obj_phases_note"].rows, 0);
    assert!(copy_rows(&older.dir, "obj_phases_note").is_empty());
    assert!(!copy_rows(&older.dir, "emails").contains("someone@example.com"));
    assert!(
        copy_rows(&older.dir, "users").contains("admin@example.com"),
        "everything else stays"
    );
    let verify = fresh_database("purge_verify").await;
    let checks = backup::verify(&state.config, &older.dir, Some(&verify))
        .await
        .unwrap();
    assert!(checks.iter().all(|c| c.ok), "{checks:?}");
    // The bundle in data/backups/exports too.
    let unpacked = site.tmp.path().join("unpacked");
    bundle::extract(&export, &unpacked).unwrap();
    assert!(copy_rows(&unpacked, "obj_phases_note").is_empty());
    // Done is done.
    assert!(
        purges::scrub_with(&state.config, &state.pool, Some(&scratch), None, later)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        snapshot::Manifest::read(&newer.dir).unwrap().purges,
        Vec::<Uuid>::new()
    );

    // The copy the scrub couldn't reach: restoring it on a host that has the
    // ledger applies the purge again.
    let target = fresh_database("purge_restore").await;
    let data2 = site.tmp.path().join("data2");
    std::fs::create_dir_all(data2.join("backups")).unwrap();
    std::fs::copy(
        purges::ledger(&data_root),
        data2.join("backups").join(purges::LEDGER),
    )
    .unwrap();
    let config2 = Config {
        database_url: target.clone(),
        data_dir: data2,
        base_url: "http://test.local".into(),
        schemas_dir: root().join("schemas"),
        admin_dir: root().join("target/no-admin-in-tests"),
        ..Config::default()
    };
    let types = TypeRegistry::load(&root().join("schemas")).unwrap();
    let report = restore::restore(&config2, &types, &elsewhere, &Default::default())
        .await
        .unwrap();
    assert_eq!(report.purges_replayed, ["phases"]);
    let restored = db::connect(&target).await.unwrap();
    let notes: i64 = sqlx::query_scalar("SELECT count(*) FROM obj_phases_note")
        .fetch_one(&restored)
        .await
        .unwrap();
    assert_eq!(notes, 0);
    restored.close().await;

    // A mistake: cancelling the purge stops the replay, so restoring that
    // copy brings the data back.
    let (_, rewritten) = purges::cancel(&data_root, ledger[0].id).unwrap();
    assert_eq!(rewritten, [older.manifest.id.as_str()]);
    let undo = fresh_database("purge_undo").await;
    let data3 = site.tmp.path().join("data3");
    std::fs::create_dir_all(data3.join("backups")).unwrap();
    std::fs::copy(
        purges::ledger(&data_root),
        data3.join("backups").join(purges::LEDGER),
    )
    .unwrap();
    let config3 = Config {
        database_url: undo.clone(),
        data_dir: data3,
        ..config2.clone()
    };
    let report = restore::restore(&config3, &types, &elsewhere, &Default::default())
        .await
        .unwrap();
    assert!(report.purges_replayed.is_empty());
    let restored = db::connect(&undo).await.unwrap();
    let notes: i64 = sqlx::query_scalar("SELECT count(*) FROM obj_phases_note")
        .fetch_one(&restored)
        .await
        .unwrap();
    assert!(notes > 0, "the data is back");
    restored.close().await;
    for name in [
        "purge_scratch",
        "purge_verify",
        "purge_restore",
        "purge_undo",
    ] {
        drop_database(name).await;
    }
}
