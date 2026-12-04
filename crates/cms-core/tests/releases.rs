//! Releases (M0.5 group E): step-up, approval tokens, the deployer pipeline,
//! expand-only migrations, rollback, auto-rollback and startup recovery. Module
//! loading is faked here (no Wasmtime); `cms-deploy`'s tests run real modules.

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{Method, StatusCode};
use cms_core::AppState;
use cms_core::auth::Role;
use cms_core::error::ApiResult;
use cms_core::extension::{
    Invocation, InvocationKind, Manifest, ModuleRuntime, NoModules, Outcome, RuntimeFuture,
};
use cms_core::releases::{
    self, DeployOptions, LoadedRelease, MonitorConfig, ReleaseLoader, Stage, change_requests,
};
use common::*;
use serde_json::json;
use uuid::Uuid;

/// Loads releases without Wasmtime: no modules, except that commits listed in
/// `trapping` get a runtime whose every call traps.
#[derive(Default)]
struct FakeLoader {
    trapping: Mutex<Vec<String>>,
}

struct Trapping;

impl ModuleRuntime for Trapping {
    fn manifests(&self) -> Vec<Manifest> {
        Vec::new()
    }
    fn invoke<'a>(
        &'a self,
        _state: &'a AppState,
        _invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Outcome>> {
        Box::pin(async {
            Ok(Outcome::Trap {
                message: "unreachable executed".into(),
            })
        })
    }
}

impl ReleaseLoader for FakeLoader {
    fn load<'a>(
        &'a self,
        _state: &'a AppState,
        dir: &'a Path,
        _release_id: &'a str,
    ) -> RuntimeFuture<'a, anyhow::Result<LoadedRelease>> {
        Box::pin(async move {
            let commit = dir.file_name().unwrap().to_string_lossy().into_owned();
            let traps = self.trapping.lock().unwrap().contains(&commit);
            let runtime: Arc<dyn ModuleRuntime> = if traps {
                Arc::new(Trapping)
            } else {
                Arc::new(NoModules)
            };
            // A release that ships a theme gets a renderer, as `SiteLoader` does.
            let renderer: Option<Arc<dyn cms_core::public::Renderer>> =
                dir.join("theme").is_dir().then(|| {
                    Arc::new(cms_core::public::PlaceholderRenderer)
                        as Arc<dyn cms_core::public::Renderer>
                });
            Ok(LoadedRelease { runtime, renderer })
        })
    }
}

const NOTE_V1: &str = r#"
id = "site.note"
version = 1
class = "editorial"
label = { one = "Note", many = "Notes" }
permissions = { read = "public:published", write = "editor" }

[fields]
title = { type = "text", required = true, max = 200 }
"#;

const NOTE_V2: &str = r#"
id = "site.note"
version = 2
class = "editorial"
label = { one = "Note", many = "Notes" }
permissions = { read = "public:published", write = "editor" }

[fields]
title = { type = "text", required = true, max = 200 }
mood  = { type = "text", max = 40 }
"#;

/// v3 drops `mood`: destructive, refused.
const NOTE_V3_DESTRUCTIVE: &str = r#"
id = "site.note"
version = 3
class = "editorial"
label = { one = "Note", many = "Notes" }
permissions = { read = "public:published", write = "editor" }

[fields]
title = { type = "text", required = true, max = 200 }
"#;

/// v3 renames `mood` to `feeling` (add + backfill + alias, data-model §13.2).
const NOTE_V3_RENAME: &str = r#"
id = "site.note"
version = 3
class = "editorial"
label = { one = "Note", many = "Notes" }
permissions = { read = "public:published", write = "editor" }
aliases = { mood = "feeling" }

[fields]
title   = { type = "text", required = true, max = 200 }
feeling = { type = "text", max = 40, renamed_from = "mood" }
"#;

struct Site {
    app: TestApp,
    loader: Arc<FakeLoader>,
    tmp: tempfile::TempDir,
}

async fn site(name: &str) -> Site {
    let app = setup(name).await;
    app.user("admin@example.com", Role::Admin).await;
    let loader = Arc::new(FakeLoader::default());
    app.state.set_release_loader(loader.clone());
    Site {
        app,
        loader,
        tmp: tempfile::tempdir().unwrap(),
    }
}

fn commit() -> String {
    let id = Uuid::now_v7().simple().to_string();
    format!("{id}{}", &id[..8])
}

/// An installed artifact with one site schema; returns its commit and hash.
fn artifact(site: &Site, schema: &str) -> (String, String) {
    artifact_with_theme(site, schema, None)
}

/// Like [`artifact`], shipping `theme` (a theme directory) when given.
fn artifact_with_theme(
    site: &Site,
    schema: &str,
    theme: Option<std::path::PathBuf>,
) -> (String, String) {
    let commit = commit();
    let schemas = site.tmp.path().join(format!("schemas-{commit}"));
    std::fs::create_dir_all(&schemas).unwrap();
    std::fs::write(schemas.join("site.note.toml"), schema).unwrap();
    let out = site.tmp.path().join(format!("build-{commit}"));
    cms_release::assemble(
        &cms_release::ArtifactInputs {
            commit: commit.clone(),
            schemas_dir: Some(schemas),
            theme_dir: theme,
            ..Default::default()
        },
        &out,
    )
    .unwrap();
    let m = releases::install_artifact(&site.app.state, &out).unwrap();
    (commit, m.artifact_hash())
}

/// A change request for an artifact, approved with the admin's password.
async fn approved(site: &Site, schema: &str) -> (String, String) {
    approved_with_theme(site, schema, None).await
}

async fn approved_with_theme(
    site: &Site,
    schema: &str,
    theme: Option<std::path::PathBuf>,
) -> (String, String) {
    let (commit, hash) = artifact_with_theme(site, schema, theme);
    let cr = change_requests::create(&site.app.state.pool, "Add notes", None)
        .await
        .unwrap();
    change_requests::set_artifact(&site.app.state.pool, &cr.id, &commit, &hash)
        .await
        .unwrap();
    let token = releases::approval::mint_with_password(
        &site.app.state,
        "admin@example.com",
        PASSWORD,
        &cr.id,
        &[],
    )
    .await
    .unwrap()
    .token;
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

async fn status(state: &AppState, id: Uuid) -> String {
    releases::get(&state.pool, id)
        .await
        .unwrap()
        .unwrap()
        .status
}

async fn count(state: &AppState, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .fetch_one(&state.pool)
        .await
        .unwrap()
}

async fn step_up(app: &TestApp, s: &Session) {
    let res = app
        .call(
            Method::POST,
            "/api/v1/auth/step-up",
            Some(s),
            Some(json!({ "password": PASSWORD })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
}

#[tokio::test]
async fn approving_needs_an_admin_session_with_a_fresh_step_up() {
    let site = site("rel_step_up").await;
    let app = &site.app;
    let (commit, hash) = artifact(&site, NOTE_V1);
    let cr = change_requests::create(&app.state.pool, "Notes", None)
        .await
        .unwrap();
    change_requests::set_artifact(&app.state.pool, &cr.id, &commit, &hash)
        .await
        .unwrap();
    let path = format!("/api/v1/change-requests/{}/approve", cr.id);

    // The builder has no session: it can't mint.
    assert_eq!(
        app.call(Method::POST, &path, None, None).await.status,
        StatusCode::UNAUTHORIZED
    );
    // Editors can't approve.
    app.user("ed@example.com", Role::Editor).await;
    let ed = app.login("ed@example.com").await;
    assert_eq!(
        app.call(Method::POST, &path, Some(&ed), None).await.status,
        StatusCode::FORBIDDEN
    );
    // An admin without step-up.
    let admin = app.login("admin@example.com").await;
    let res = app.call(Method::POST, &path, Some(&admin), None).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.json()["error"]["code"], "step_up_required");

    // A wrong password doesn't step up.
    let res = app
        .call(
            Method::POST,
            "/api/v1/auth/step-up",
            Some(&admin),
            Some(json!({ "password": "nope" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    step_up(app, &admin).await;
    let me = app
        .call(Method::GET, "/api/v1/auth/me", Some(&admin), None)
        .await;
    assert!(me.json()["stepped_up_until"].is_string());
    let res = app.call(Method::POST, &path, Some(&admin), None).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(res.json()["token"].as_str().unwrap().starts_with("wra1."));
    assert_eq!(res.json()["commit_sha"], commit.as_str());

    // Every step-up is audited.
    assert_eq!(
        count(
            &app.state,
            "SELECT count(*) FROM audit_log WHERE action = 'auth.step_up'"
        )
        .await,
        1
    );

    // After the window it's needed again.
    sqlx::query("UPDATE sessions SET stepped_up_at = now() - interval '6 minutes'")
        .execute(&app.state.pool)
        .await
        .unwrap();
    let res = app.call(Method::POST, &path, Some(&admin), None).await;
    assert_eq!(res.json()["error"]["code"], "step_up_required");
}

#[tokio::test]
async fn a_token_binds_its_commit_and_is_single_use() {
    let site = site("rel_token").await;
    let app = &site.app;
    let admin = app.login("admin@example.com").await;
    let (token, commit) = approved(&site, NOTE_V1).await;

    // Commit B with commit A's token.
    let other = "f".repeat(40);
    let res = app
        .call(
            Method::POST,
            "/api/v1/releases",
            Some(&admin),
            Some(json!({ "token": token, "commit_sha": other })),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.text());
    assert_eq!(res.json()["error"]["code"], "approval_invalid");

    // A compromised builder forging a token with its own key, or sending none.
    let forged = format!("wra1.{}.{}", "e30", "AAAA");
    for body in [
        json!({ "token": forged }),
        json!({ "token": "" }),
        json!({}),
    ] {
        let res = app
            .call(Method::POST, "/api/v1/releases", Some(&admin), Some(body))
            .await;
        assert!(res.status.is_client_error(), "{}", res.text());
    }
    assert_eq!(count(&app.state, "SELECT count(*) FROM releases").await, 0);

    // The real token works once.
    let id = releases::deploy(&app.state, &token, Some(&commit), &quiet())
        .await
        .unwrap();
    assert_eq!(status(&app.state, id).await, "active");
    let again = releases::deploy(&app.state, &token, Some(&commit), &quiet()).await;
    assert_eq!(again.unwrap_err().code, "approval_invalid");
}

#[tokio::test]
async fn expired_and_rebuilt_approvals_are_refused() {
    let site = site("rel_expired").await;
    let state = &site.app.state;
    let (token, commit) = approved(&site, NOTE_V1).await;
    sqlx::query("UPDATE approvals SET expires_at = now() - interval '1 second'")
        .execute(&state.pool)
        .await
        .unwrap();
    let res = releases::deploy(state, &token, Some(&commit), &quiet()).await;
    assert_eq!(res.unwrap_err().code, "approval_invalid");

    // Rebuilt after approval: the change request now names another artifact.
    let (token, _) = approved(&site, NOTE_V1).await;
    let cr: String = sqlx::query_scalar(
        "SELECT change_request_id FROM approvals WHERE used_at IS NULL ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&state.pool)
    .await
    .unwrap();
    let (c2, h2) = artifact(&site, NOTE_V1);
    change_requests::set_artifact(&state.pool, &cr, &c2, &h2)
        .await
        .unwrap();
    let res = releases::deploy(state, &token, None, &quiet()).await;
    assert_eq!(res.unwrap_err().code, "approval_invalid");
    assert_eq!(count(state, "SELECT count(*) FROM releases").await, 0);
}

#[tokio::test]
async fn a_tampered_artifact_is_refused_before_anything_changes() {
    let site = site("rel_tamper").await;
    let state = &site.app.state;
    let (token, commit) = approved(&site, NOTE_V1).await;
    let dir = releases::dir(state, &commit);
    std::fs::write(dir.join("schemas/site.note.toml"), NOTE_V2).unwrap();
    let res = releases::deploy(state, &token, Some(&commit), &quiet()).await;
    assert_eq!(res.unwrap_err().code, "artifact_invalid");
    assert_eq!(count(state, "SELECT count(*) FROM releases").await, 0);
    assert_eq!(
        count(
            state,
            "SELECT count(*) FROM object_types WHERE id = 'site.note'"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn additive_releases_keep_data_and_destructive_ones_are_refused() {
    let site = site("rel_migrate").await;
    let state = &site.app.state;
    let before = state.active();
    let (t1, c1) = approved(&site, NOTE_V1).await;
    let r1 = releases::deploy(state, &t1, Some(&c1), &quiet())
        .await
        .unwrap();
    assert_eq!(state.release().unwrap().id, r1);
    assert!(
        state.types().content("site.note").is_some(),
        "types swapped without restart"
    );
    // A request that started before the swap still holds the old set.
    assert!(before.types.content("site.note").is_none());
    assert!(before.release.is_none());

    sqlx::query("INSERT INTO obj_site_note (id, title, status, translation_group) VALUES ($1, 'kept', 'draft', $1)")
        .bind(Uuid::now_v7())
        .execute(&state.pool)
        .await
        .unwrap();

    let (t2, c2) = approved(&site, NOTE_V2).await;
    let r2 = releases::deploy(state, &t2, Some(&c2), &quiet())
        .await
        .unwrap();
    assert_eq!(status(state, r1).await, "superseded");
    assert_eq!(status(state, r2).await, "active");
    let row = releases::get(&state.pool, r2).await.unwrap().unwrap();
    assert_eq!(row.previous_id, Some(r1));
    assert_eq!(
        count(
            state,
            "SELECT count(*) FROM obj_site_note WHERE title = 'kept' AND mood IS NULL"
        )
        .await,
        1,
        "existing rows keep their data and gain the new column"
    );
    let journal: Vec<(String, Option<i32>, i32, String)> = sqlx::query_as(
        "SELECT class, from_version, to_version, status FROM migration_runs
          WHERE release_id = $1",
    )
    .bind(r2)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        journal,
        [("additive".to_string(), Some(1), 2, "done".to_string())]
    );

    let (t3, c3) = approved(&site, NOTE_V3_DESTRUCTIVE).await;
    let err = releases::deploy(state, &t3, Some(&c3), &quiet())
        .await
        .unwrap_err();
    assert_eq!(err.code, "release_failed");
    assert!(
        err.message.contains("remove field `mood`"),
        "{}",
        err.message
    );
    let failed: (String, Option<String>) =
        sqlx::query_as("SELECT status, failure FROM releases WHERE commit_sha = $1")
            .bind(&c3)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(failed.0, "failed");
    assert_eq!(
        status(state, r2).await,
        "active",
        "the live release is untouched"
    );
    assert_eq!(state.release().unwrap().id, r2);
    assert_eq!(
        count(state, "SELECT count(*) FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = 'obj_site_note' AND column_name = 'mood'").await,
        1
    );
}

#[tokio::test]
async fn a_release_whose_calls_trap_rolls_back_automatically() {
    let site = site("rel_auto_rollback").await;
    let state = &site.app.state;
    let (t1, c1) = approved(&site, NOTE_V1).await;
    let good = releases::deploy(state, &t1, Some(&c1), &quiet())
        .await
        .unwrap();

    let (t2, c2) = approved(&site, NOTE_V1).await;
    site.loader.trapping.lock().unwrap().push(c2.clone());
    let watch = DeployOptions {
        monitor: Some(MonitorConfig {
            window: Duration::from_secs(30),
            interval: Duration::from_millis(50),
            min_samples: 10,
            ..Default::default()
        }),
        crash_at: None,
        backfill: Default::default(),
    };
    let bad = releases::deploy(state, &t2, Some(&c2), &watch)
        .await
        .unwrap();
    assert_eq!(state.release().unwrap().id, bad);

    // Traffic: every call traps. Data written meanwhile must survive the rollback.
    sqlx::query("INSERT INTO obj_site_note (id, title, status, translation_group) VALUES ($1, 'meanwhile', 'draft', $1)")
        .bind(Uuid::now_v7())
        .execute(&state.pool)
        .await
        .unwrap();
    for _ in 0..20 {
        let out = state
            .runtime()
            .invoke(
                state,
                Invocation {
                    module: "any".into(),
                    kind: InvocationKind::Command,
                    name: "any.thing@1".into(),
                    input: vec![],
                    caller: None,
                    key: None,
                    request_id: Uuid::now_v7(),
                },
            )
            .await;
        assert!(matches!(out, Ok(Outcome::Trap { .. })));
    }
    let started = std::time::Instant::now();
    while state.release().map(|r| r.id) != Some(good) {
        assert!(started.elapsed() < Duration::from_secs(10), "no rollback");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let row = releases::get(&state.pool, bad).await.unwrap().unwrap();
    assert_eq!(row.status, "rolled_back");
    assert!(
        row.rollback_reason
            .as_deref()
            .unwrap()
            .contains("trap rate 100.0%")
    );
    assert!(row.rolled_back_by.is_none());
    assert_eq!(status(state, good).await, "active");
    assert_eq!(
        count(
            state,
            "SELECT count(*) FROM obj_site_note WHERE title = 'meanwhile'"
        )
        .await,
        1
    );

    // The timeline shows the reason.
    let admin = site.app.login("admin@example.com").await;
    let res = site
        .app
        .call(Method::GET, "/api/v1/releases", Some(&admin), None)
        .await;
    let items = res.json()["items"].as_array().unwrap().clone();
    let entry = items.iter().find(|i| i["id"] == bad.to_string()).unwrap();
    assert_eq!(entry["status"], "rolled_back");
    assert_eq!(entry["rolled_back_automatically"], true);
    assert_eq!(entry["change_request"]["title"], "Add notes");
    assert_eq!(res.json()["active_id"], good.to_string());
}

#[tokio::test]
async fn manual_rollback_needs_step_up_and_repoints_quickly() {
    let site = site("rel_manual_rollback").await;
    let app = &site.app;
    let (t1, c1) = approved(&site, NOTE_V1).await;
    let first = releases::deploy(&app.state, &t1, Some(&c1), &quiet())
        .await
        .unwrap();
    let (t2, c2) = approved(&site, NOTE_V2).await;
    let second = releases::deploy(&app.state, &t2, Some(&c2), &quiet())
        .await
        .unwrap();

    let admin = app.login("admin@example.com").await;
    let path = format!("/api/v1/releases/{second}/rollback");
    let res = app.call(Method::POST, &path, Some(&admin), None).await;
    assert_eq!(res.json()["error"]["code"], "step_up_required");

    step_up(app, &admin).await;
    let started = std::time::Instant::now();
    let res = app
        .call(
            Method::POST,
            &path,
            Some(&admin),
            Some(json!({ "reason": "wrong colours" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(res.json()["active_id"], first.to_string());
    assert_eq!(app.state.release().unwrap().id, first);
    let row = releases::get(&app.state.pool, second)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.rollback_reason.as_deref(), Some("wrong colours"));
    assert!(row.rolled_back_by.is_some());
    // Rolling back the first release goes back to the boot configuration.
    let path = format!("/api/v1/releases/{first}/rollback");
    let res = app.call(Method::POST, &path, Some(&admin), None).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(res.json()["active_id"].is_null());
    assert!(app.state.release().is_none());
    // Not active any more.
    let res = app.call(Method::POST, &path, Some(&admin), None).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
}

/// A fresh process on the same database and data root (a restart).
fn restart(site: &Site) -> AppState {
    let old = &site.app.state;
    let types = cms_core::types::TypeRegistry::load(&old.config.schemas_dir).unwrap();
    let state = AppState::new(old.config.clone(), old.pool.clone(), types);
    state.set_release_loader(site.loader.clone());
    state
}

#[tokio::test]
async fn a_crash_at_any_step_recovers_to_a_consistent_release() {
    let site = site("rel_recover").await;
    let state = &site.app.state;
    let (t0, c0) = approved(&site, NOTE_V1).await;
    let live = releases::deploy(state, &t0, Some(&c0), &quiet())
        .await
        .unwrap();

    for stage in [
        Stage::Migrating,
        Stage::Compiling,
        Stage::Verifying,
        Stage::Swap,
    ] {
        let (t, c) = approved(&site, NOTE_V1).await;
        let opts = DeployOptions {
            crash_at: Some(stage),
            ..quiet()
        };
        let id = releases::begin(state, &t, Some(&c)).await.unwrap();
        assert!(releases::run(state, id, &opts).await.is_err());
        let half = status(state, id).await;
        assert_ne!(half, "active", "{stage:?}");
        // The process dies; a new one starts.
        let fresh = restart(&site);
        releases::recover(&fresh).await.unwrap();
        assert_eq!(status(state, id).await, "failed", "{stage:?}");
        assert_eq!(status(state, live).await, "active", "{stage:?}");
        assert_eq!(fresh.release().unwrap().id, live, "{stage:?}");
        let why: String = sqlx::query_scalar("SELECT failure FROM releases WHERE id = $1")
            .bind(id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
        assert!(why.contains("never activated"), "{why}");
    }

    // Killed after the pointer moved but before the in-memory swap: the
    // database is the truth, and recovery loads the new release.
    let (t, c) = approved(&site, NOTE_V2).await;
    let id = releases::begin(state, &t, Some(&c)).await.unwrap();
    let opts = DeployOptions {
        crash_at: Some(Stage::AfterCommit),
        ..quiet()
    };
    assert!(releases::run(state, id, &opts).await.is_err());
    assert_eq!(status(state, id).await, "active");
    assert_eq!(state.release().unwrap().id, live, "memory not swapped yet");
    releases::recover(state).await.unwrap();
    assert_eq!(state.release().unwrap().id, id);
    let fresh = restart(&site);
    releases::recover(&fresh).await.unwrap();
    assert_eq!(fresh.release().unwrap().id, id);
    assert!(fresh.types().content("site.note").is_some());
}

#[tokio::test]
async fn an_active_release_that_cannot_load_at_startup_is_rolled_back() {
    let site = site("rel_missing").await;
    let state = &site.app.state;
    let (t1, c1) = approved(&site, NOTE_V1).await;
    let first = releases::deploy(state, &t1, Some(&c1), &quiet())
        .await
        .unwrap();
    let (t2, c2) = approved(&site, NOTE_V2).await;
    let second = releases::deploy(state, &t2, Some(&c2), &quiet())
        .await
        .unwrap();
    // Someone edits the live artifact on disk.
    std::fs::write(releases::dir(state, &c2).join("migrations.lock"), "{}").unwrap();
    let fresh = restart(&site);
    releases::recover(&fresh).await.unwrap();
    assert_eq!(fresh.release().unwrap().id, first);
    let row = releases::get(&state.pool, second).await.unwrap().unwrap();
    assert_eq!(row.status, "rolled_back");
    assert!(row.rollback_reason.unwrap().contains("Couldn't be loaded"));
}

#[tokio::test]
async fn releases_api_is_for_admins() {
    let site = site("rel_api").await;
    let app = &site.app;
    app.user("ed@example.com", Role::Editor).await;
    let ed = app.login("ed@example.com").await;
    assert_eq!(
        app.call(Method::GET, "/api/v1/releases", Some(&ed), None)
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let admin = app.login("admin@example.com").await;
    let (token, commit) = approved(&site, NOTE_V1).await;
    let res = app
        .call(
            Method::POST,
            "/api/v1/releases",
            Some(&admin),
            Some(json!({ "token": token, "commit_sha": commit })),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    let id = res.json()["release_id"].as_str().unwrap().to_string();
    let started = std::time::Instant::now();
    loop {
        let r = app
            .call(
                Method::GET,
                &format!("/api/v1/releases/{id}"),
                Some(&admin),
                None,
            )
            .await;
        if r.json()["status"] == "active" {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "{}", r.text());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn other_processes_follow_deploys_and_rollbacks_through_notify() {
    let site = site("rel_notify").await;
    let state = &site.app.state;
    let other = restart(&site);
    let listener = releases::listen(other.clone());
    // Let the listener connect before the first notification.
    tokio::time::sleep(Duration::from_millis(300)).await;

    let wait_for = |want: Option<Uuid>| {
        let other = other.clone();
        async move {
            let started = std::time::Instant::now();
            while other.release().map(|r| r.id) != want {
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "the other process didn't follow"
                );
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
    };
    let (t1, c1) = approved(&site, NOTE_V1).await;
    let first = releases::deploy(state, &t1, Some(&c1), &quiet())
        .await
        .unwrap();
    wait_for(Some(first)).await;
    assert!(other.types().content("site.note").is_some());

    let (t2, c2) = approved(&site, NOTE_V2).await;
    let second = releases::deploy(state, &t2, Some(&c2), &quiet())
        .await
        .unwrap();
    wait_for(Some(second)).await;

    releases::rollback(state, second, "test", None)
        .await
        .unwrap();
    wait_for(Some(first)).await;
    releases::rollback(state, first, "test", None)
        .await
        .unwrap();
    wait_for(None).await;
    listener.abort();
}

#[tokio::test]
async fn email_templates_come_from_the_active_releases_theme() {
    let site = site("rel_email_theme").await;
    let state = &site.app.state;
    let subject = |e: cms_core::email::Email| e.subject.unwrap_or_default();
    let data = json!({ "sent_by": "G" });
    let send = || cms_core::email::send_now(state, "core.test", "a@example.com", &data);

    // Boot: the configured theme (no override of core.test): the built-in.
    let before = subject(send().await.unwrap());
    assert!(!before.contains("from the release"), "{before}");

    // A release whose theme overrides the subject.
    let theme = site.tmp.path().join("release-theme");
    std::fs::create_dir_all(theme.join("email")).unwrap();
    std::fs::write(theme.join("theme.toml"), "id = \"release\"\n").unwrap();
    std::fs::write(
        theme.join("email/core.test.subject"),
        "Hello from the release theme",
    )
    .unwrap();
    let (token, commit) = approved_with_theme(&site, NOTE_V1, Some(theme)).await;
    let r1 = releases::deploy(state, &token, Some(&commit), &quiet())
        .await
        .unwrap();
    assert_eq!(state.release().unwrap().id, r1);
    assert!(
        cms_core::email::theme_dir(state).starts_with(state.config.data_root().releases()),
        "{}",
        cms_core::email::theme_dir(state).display()
    );
    assert_eq!(
        subject(send().await.unwrap()),
        "Hello from the release theme"
    );

    // A release without a theme keeps the boot theme, for email as for pages.
    let (token, commit) = approved(&site, NOTE_V2).await;
    releases::deploy(state, &token, Some(&commit), &quiet())
        .await
        .unwrap();
    assert_eq!(subject(send().await.unwrap()), before);
}

/// E10-06: roll back three releases at once, roll forward again, and refuse a
/// release outside the window or one whose schema the database lacks.
#[tokio::test]
async fn rollback_to_any_release_in_the_window() {
    let site = site("rel_window").await;
    let app = &site.app;
    let mut ids = Vec::new();
    // 12 releases: the oldest two fall outside the default window of 10.
    for i in 0..12 {
        let schema = if i == 11 { NOTE_V2 } else { NOTE_V1 };
        let (t, c) = approved(&site, schema).await;
        ids.push(
            releases::deploy(&app.state, &t, Some(&c), &quiet())
                .await
                .unwrap(),
        );
    }
    let admin = app.login("admin@example.com").await;
    let list = app
        .call(Method::GET, "/api/v1/releases", Some(&admin), None)
        .await
        .json();
    assert_eq!(list["rollback_window"], releases::DEFAULT_WINDOW);
    let in_window = |id: Uuid| {
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id.to_string())
            .unwrap()["in_window"]
            .as_bool()
            .unwrap()
    };
    assert!(!in_window(ids[0]) && !in_window(ids[1]));
    assert!(ids[2..].iter().all(|&id| in_window(id)));

    // Step-up is required.
    let back3 = ids[8];
    let path = |id: Uuid| format!("/api/v1/releases/{id}/reactivate");
    let res = app
        .call(Method::POST, &path(back3), Some(&admin), None)
        .await;
    assert_eq!(res.json()["error"]["code"], "step_up_required");
    step_up(app, &admin).await;

    // Three releases back (ids[11] is live; 10 and 9 are skipped over).
    let res = app
        .call(
            Method::POST,
            &path(back3),
            Some(&admin),
            Some(json!({ "reason": "the last three broke the menu" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["replaced_id"], ids[11].to_string());
    assert_eq!(app.state.release().unwrap().id, back3);
    assert_eq!(status(&app.state, back3).await, "active");
    assert_eq!(status(&app.state, ids[11]).await, "rolled_back");
    assert_eq!(status(&app.state, ids[10]).await, "superseded");
    let row = releases::get(&app.state.pool, ids[11])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        row.rollback_reason.as_deref(),
        Some("the last three broke the menu")
    );
    assert!(row.rolled_back_by.is_some());
    // The data written by the newer releases' migrations stays (expand-only).
    let mood: i64 = count(
        &app.state,
        "SELECT count(*) FROM information_schema.columns WHERE table_schema = current_schema() AND column_name = 'mood'",
    )
    .await;
    assert_eq!(mood, 1);

    // Already live: refused.
    let res = app
        .call(Method::POST, &path(back3), Some(&admin), None)
        .await;
    assert_eq!(res.json()["error"]["code"], "already_active");

    // Outside the window: refused, nothing changes.
    let res = app
        .call(Method::POST, &path(ids[0]), Some(&admin), None)
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.json()["error"]["code"], "outside_window");
    assert_eq!(app.state.release().unwrap().id, back3);

    // A release whose schema the database lacks (an older database restored
    // under it) is refused before anything moves.
    sqlx::query("UPDATE object_types SET version = 1 WHERE id = 'site.note'")
        .execute(&app.state.pool)
        .await
        .unwrap();
    let res = app
        .call(Method::POST, &path(ids[11]), Some(&admin), None)
        .await;
    assert_eq!(
        res.json()["error"]["code"],
        "schema_missing",
        "{}",
        res.text()
    );
    sqlx::query("UPDATE object_types SET version = 2 WHERE id = 'site.note'")
        .execute(&app.state.pool)
        .await
        .unwrap();

    // Roll forward to the newest again (a rolled-back release is in the window).
    let res = app
        .call(Method::POST, &path(ids[11]), Some(&admin), None)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(app.state.release().unwrap().id, ids[11]);
    assert_eq!(status(&app.state, back3).await, "rolled_back");
    let actives: i64 = count(
        &app.state,
        "SELECT count(*) FROM releases WHERE status = 'active'",
    )
    .await;
    assert_eq!(actives, 1);

    // Editors can't.
    app.user("ed@example.com", Role::Editor).await;
    let ed = app.login("ed@example.com").await;
    let res = app.call(Method::POST, &path(back3), Some(&ed), None).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

/// The migration journal of `release`: (class, status, progress).
async fn journal(
    state: &AppState,
    release: Uuid,
) -> Vec<(String, String, Option<serde_json::Value>)> {
    sqlx::query_as(
        "SELECT class, status, progress FROM migration_runs WHERE release_id = $1 ORDER BY started_at",
    )
    .bind(release)
    .fetch_all(&state.pool)
    .await
    .unwrap()
}

/// DoD 2.3 (E10-08): a rename's backfill killed halfway resumes from its
/// checkpoint after a restart and completes with correct data; the release
/// goes live only then. Old-code writes made while it was stopped are kept
/// (the sync trigger), and new-code writes reach the old column (rollback).
#[tokio::test]
async fn a_killed_backfill_resumes_from_its_checkpoint_and_completes() {
    let site = site("rel_backfill").await;
    let state = &site.app.state;
    let (t1, c1) = approved(&site, NOTE_V2).await;
    let v2 = releases::deploy(state, &t1, Some(&c1), &quiet())
        .await
        .unwrap();
    // 2,400 notes with a mood, 100 without.
    sqlx::query(
        "INSERT INTO obj_site_note (id, translation_group, title, status, mood)
         SELECT id, id, 'Note ' || g, 'draft', CASE WHEN g <= 2400 THEN 'mood ' || g END
           FROM (SELECT gen_random_uuid() AS id, g FROM generate_series(1, 2500) g) s",
    )
    .execute(&state.pool)
    .await
    .unwrap();

    let (t2, c2) = approved(&site, NOTE_V3_RENAME).await;
    let id = releases::begin(state, &t2, Some(&c2)).await.unwrap();
    let killed = DeployOptions {
        backfill: cms_core::backfill::BackfillOptions {
            batch_size: 100,
            stop_after_batches: Some(12),
        },
        ..quiet()
    };
    // The process dies after 12 batches of 100: half the rows.
    assert!(releases::run(state, id, &killed).await.is_err());
    assert_eq!(status(state, id).await, "migrating");
    assert_eq!(state.release().unwrap().id, v2, "never activated half-done");
    let runs = journal(state, id).await;
    assert_eq!(runs.len(), 1);
    assert_eq!(
        (runs[0].0.as_str(), runs[0].1.as_str()),
        ("backfill", "running")
    );
    let progress = runs[0].2.clone().unwrap();
    assert_eq!(progress["rows"], 1200, "{progress}");
    assert!(progress["last_id"].is_string(), "{progress}");
    assert_eq!(
        count(
            state,
            "SELECT count(*) FROM obj_site_note WHERE feeling IS NOT NULL"
        )
        .await,
        1200
    );

    // The releases timeline shows how far the backfill got.
    let admin = site.app.login("admin@example.com").await;
    let list = site
        .app
        .call(Method::GET, "/api/v1/releases", Some(&admin), None)
        .await
        .json();
    let item = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id.to_string())
        .unwrap()
        .clone();
    assert_eq!(item["status"], "migrating");
    let m = &item["migrations"][0];
    assert_eq!(
        (
            &m["type_id"],
            &m["class"],
            &m["status"],
            &m["rows"],
            &m["step"],
            &m["steps"]
        ),
        (
            &json!("site.note"),
            &json!("backfill"),
            &json!("running"),
            &json!(1200),
            &json!(0),
            &json!(2)
        ),
        "{item}"
    );

    // Meanwhile the old release (v2 code) keeps writing `mood` only: an
    // update to a row the backfill already copied, and a new row.
    let copied: Uuid = sqlx::query_scalar(
        "SELECT id FROM obj_site_note WHERE feeling IS NOT NULL ORDER BY id LIMIT 1",
    )
    .fetch_one(&state.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE obj_site_note SET mood = 'changed meanwhile' WHERE id = $1")
        .bind(copied)
        .execute(&state.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO obj_site_note (id, translation_group, title, status, mood) VALUES ($1, $1, 'late', 'draft', 'late mood')")
        .bind(Uuid::now_v7())
        .execute(&state.pool)
        .await
        .unwrap();

    // A new process starts: recovery resumes the deploy, which finishes the
    // backfill from its checkpoint and activates the release.
    let fresh = restart(&site);
    let resumed = releases::recover_with(
        &fresh,
        &DeployOptions {
            backfill: cms_core::backfill::BackfillOptions {
                batch_size: 100,
                stop_after_batches: None,
            },
            ..quiet()
        },
    )
    .await
    .unwrap();
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].0, id);
    let (_, task) = resumed.into_iter().next().unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(status(state, id).await, "active");
    assert_eq!(fresh.release().unwrap().id, id);
    assert!(
        fresh
            .types()
            .content("site.note")
            .unwrap()
            .fields
            .contains_key("feeling")
    );

    let runs = journal(state, id).await;
    assert_eq!(runs.len(), 1, "the resumed deploy didn't migrate twice");
    assert_eq!(runs[0].1, "done");
    let progress = runs[0].2.clone().unwrap();
    // 1,200 before the kill + 1,200 after: the second half only (the late
    // row and the changed row were already synced by the trigger).
    assert_eq!(progress["rows"], 2400, "{progress}");
    assert_eq!(progress["step"], 2, "both steps done (copy, verify)");
    assert_eq!(
        count(
            state,
            "SELECT count(*) FROM obj_site_note WHERE mood IS DISTINCT FROM feeling"
        )
        .await,
        0,
        "every row agrees"
    );
    assert_eq!(
        count(
            state,
            "SELECT count(*) FROM obj_site_note WHERE feeling IS NOT NULL"
        )
        .await,
        2401
    );
    assert_eq!(
        count(state, &format!("SELECT count(*) FROM obj_site_note WHERE id = '{copied}' AND feeling = 'changed meanwhile'")).await,
        1
    );
    // New code writes `feeling`; `mood` follows, so rolling back to v2 sees it.
    sqlx::query("UPDATE obj_site_note SET feeling = 'from v3' WHERE id = $1")
        .bind(copied)
        .execute(&state.pool)
        .await
        .unwrap();
    assert_eq!(
        count(
            state,
            &format!(
                "SELECT count(*) FROM obj_site_note WHERE id = '{copied}' AND mood = 'from v3'"
            )
        )
        .await,
        1
    );

    // Resuming again is a no-op: the release is no longer migrating.
    releases::resume(&fresh, id, &quiet()).await.unwrap();
    assert_eq!(status(state, id).await, "active");
}

/// A backfill batch run twice changes nothing, and a finished run is left alone.
#[tokio::test]
async fn backfill_batches_are_idempotent() {
    let site = site("rel_backfill_idem").await;
    let state = &site.app.state;
    let (t1, c1) = approved(&site, NOTE_V2).await;
    releases::deploy(state, &t1, Some(&c1), &quiet())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO obj_site_note (id, translation_group, title, status, mood)
         SELECT id, id, 'Note', 'draft', 'm' FROM (SELECT gen_random_uuid() AS id FROM generate_series(1, 30)) s",
    )
    .execute(&state.pool)
    .await
    .unwrap();
    let (t2, c2) = approved(&site, NOTE_V3_RENAME).await;
    let id = releases::deploy(state, &t2, Some(&c2), &quiet())
        .await
        .unwrap();
    let run: Uuid = sqlx::query_scalar("SELECT id FROM migration_runs WHERE release_id = $1")
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    // Re-open the finished run at step 0 with no checkpoint: the copy finds
    // nothing left to do and verification passes again.
    sqlx::query(
        "UPDATE migration_runs SET status = 'running', progress = NULL, finished_at = NULL WHERE id = $1",
    )
    .bind(run)
    .execute(&state.pool)
    .await
    .unwrap();
    cms_core::backfill::run(&state.pool, run, &Default::default())
        .await
        .unwrap();
    let (status, progress): (String, serde_json::Value) =
        sqlx::query_as("SELECT status, progress FROM migration_runs WHERE id = $1")
            .bind(run)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(status, "done");
    assert_eq!(progress["rows"], 0, "nothing was copied twice");
    // A finished run returns at once.
    cms_core::backfill::run(&state.pool, run, &Default::default())
        .await
        .unwrap();
}

/// E10-10: the renamed-away column can be dropped only by an admin with a
/// fresh step-up, only once no release in the rollback window uses it, and
/// only after a backup (holding it) was taken and verified.
#[tokio::test]
async fn physical_cleanup_waits_for_the_window_and_backs_up_first() {
    let site = site("rel_cleanup").await;
    let state = &site.app.state;
    let (t, c) = approved(&site, NOTE_V2).await;
    let v2 = releases::deploy(state, &t, Some(&c), &quiet())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO obj_site_note (id, translation_group, title, status, mood)
         SELECT id, id, 'Note', 'draft', 'calm' FROM (SELECT gen_random_uuid() AS id FROM generate_series(1, 20)) s",
    )
    .execute(&state.pool)
    .await
    .unwrap();
    let (t, c) = approved(&site, NOTE_V3_RENAME).await;
    releases::deploy(state, &t, Some(&c), &quiet())
        .await
        .unwrap();

    let admin = site.app.login("admin@example.com").await;
    let list = |s| {
        let app = &site.app;
        async move {
            app.call(Method::GET, "/api/v1/schema/cleanup", Some(s), None)
                .await
                .json()
        }
    };
    let items = list(&admin).await["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
    assert_eq!(
        (&items[0]["type_id"], &items[0]["column"]),
        (&json!("site.note"), &json!("mood"))
    );
    assert_eq!(items[0]["blocked_by"], json!([format!("release {v2}")]));

    let drop = json!({ "type_id": "site.note", "column": "mood" });
    let path = "/api/v1/schema/cleanup";
    let res = site
        .app
        .call(Method::POST, path, Some(&admin), Some(drop.clone()))
        .await;
    assert_eq!(
        res.status,
        StatusCode::FORBIDDEN,
        "step-up first: {}",
        res.text()
    );
    step_up(&site.app, &admin).await;
    let res = site
        .app
        .call(Method::POST, path, Some(&admin), Some(drop.clone()))
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
    assert_eq!(res.json()["error"]["code"], "still_referenced");
    let backups = state.config.data_root().backups();
    let count_backups = || {
        std::fs::read_dir(&backups).map_or(0, |d| {
            d.flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with("preflight"))
                .count()
        })
    };
    assert_eq!(count_backups(), 0, "a blocked cleanup takes no backup");

    // Ten more releases push v2 out of the rollback window (10 by default).
    for _ in 0..releases::window_size() {
        let (t, c) = approved(&site, NOTE_V3_RENAME).await;
        releases::deploy(state, &t, Some(&c), &quiet())
            .await
            .unwrap();
    }
    let items = list(&admin).await["items"].clone();
    assert_eq!(items[0]["blocked_by"], json!([]), "{items}");

    // Editors can't, even with a step-up.
    site.app.user("ed@example.com", Role::Editor).await;
    let ed = site.app.login("ed@example.com").await;
    step_up(&site.app, &ed).await;
    let res = site
        .app
        .call(Method::POST, path, Some(&ed), Some(drop.clone()))
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(count(state, "SELECT count(*) FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = 'obj_site_note' AND column_name = 'mood'").await, 1);
    // The API verifies the backup into a scratch database next to the site's;
    // the test site lives in a schema, so verify into an empty schema instead.
    sqlx::raw_sql(
        "DROP SCHEMA IF EXISTS m2b_cleanup_verify CASCADE; CREATE SCHEMA m2b_cleanup_verify",
    )
    .execute(&state.pool)
    .await
    .unwrap();
    // The test database, on CI's server when CMS_TEST_DATABASE_URL names one
    // (it names the `postgres` database, not the test's).
    let base = match std::env::var("CMS_TEST_DATABASE_URL") {
        Ok(raw) => {
            let mut url = url::Url::parse(&raw).unwrap();
            url.set_path(&format!("/{}", test_db()));
            url.to_string()
        }
        Err(_) => format!(
            "postgres:///{}?host=/tmp&user={}",
            test_db(),
            std::env::var("USER").unwrap_or_else(|_| "postgres".into())
        ),
    };
    let scratch = format!(
        "{base}{}options=-csearch_path%3Dm2b_cleanup_verify",
        if base.contains('?') { "&" } else { "?" }
    );
    let admin_id: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@example.com'")
            .fetch_one(&state.pool)
            .await
            .unwrap();
    let dropped =
        releases::cleanup::drop_column_with(state, "site.note", "mood", admin_id, Some(&scratch))
            .await
            .unwrap();
    let backup = dropped.backup;
    // The backup was taken first and holds the column it dropped.
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(backups.join(&backup).join("manifest.json")).unwrap(),
    )
    .unwrap();
    assert!(
        manifest["tables"]["obj_site_note"]["columns"]
            .as_array()
            .unwrap()
            .contains(&json!("mood")),
        "{}",
        manifest["tables"]["obj_site_note"]
    );
    assert_eq!(count(state, "SELECT count(*) FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = 'obj_site_note' AND column_name = 'mood'").await, 0);
    assert_eq!(
        count(
            state,
            "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'obj_site_note'::regclass AND tgname LIKE 'cms_rename_%'"
        )
        .await,
        0
    );
    assert_eq!(count(state, "SELECT count(*) FROM audit_log WHERE action = 'schema.cleanup' AND target = 'site.note.mood'").await, 1);
    assert_eq!(
        count(
            state,
            "SELECT count(*) FROM obj_site_note WHERE feeling = 'calm'"
        )
        .await,
        20,
        "data kept"
    );

    // Writes still work, also through the old name (an alias).
    let res = site
        .app
        .call(
            Method::POST,
            "/api/v1/objects/site.note",
            Some(&admin),
            Some(json!({ "title": "After", "mood": "fine" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    assert_eq!(res.json()["feeling"], "fine");
    assert!(list(&admin).await["items"].as_array().unwrap().is_empty());
}
