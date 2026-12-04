//! The checks gate (E11-07), preview provisioning (E11-05) and the builder
//! service end to end: open → edit → checks → preview → merge → artifact.
//!
//! These run real cargo builds of the example events module on the local
//! (unsandboxed) backend, sharing `target/builder-tests` so reruns stay warm.

mod common;

use std::sync::Arc;
use std::time::Duration;

use builder::checks::{self, StepStatus};
use builder::merge::parse_trailers;
use builder::service::{Builder, BuilderJob};
use builder::worktree::{Author, SiteRepo};
use builder::{db, preview};
use cms_core::auth::Role;
use cms_core::objects::{self, Actor};
use serde_json::json;
use sqlx::Row;

fn agent() -> Author {
    Author {
        name: "wordrust agent".into(),
        email: "agent@wordrust.invalid".into(),
    }
}

#[tokio::test]
async fn the_gate_is_green_for_the_events_module_and_red_with_diagnostics_when_broken() {
    common::ensure_database().await;
    let tmp = tempfile::tempdir().unwrap();
    let site_path = common::site_with_events(tmp.path());
    let site = SiteRepo::open(&site_path).unwrap();
    let backend = common::local_backend();
    let config = common::checks_config(&site_path);

    // Green: the example module as it is.
    let wt = site.create_worktree("cr_gate_green").unwrap();
    let sha = wt.head().unwrap();
    let report = checks::run(&backend, "cr_gate_green", &wt.path, &sha, &config).await;
    let summary: Vec<String> = report
        .steps
        .iter()
        .map(|s| {
            format!(
                "{} {:?} {:?}: {}\n{}",
                s.name, s.module, s.status, s.summary, s.log
            )
        })
        .collect();
    assert!(report.ok, "{}", summary.join("\n"));
    let names: Vec<&str> = report.steps.iter().map(|s| s.name.as_str()).collect();
    for step in [
        "fmt",
        "clippy",
        "test-native",
        "build-wasm",
        "test-host",
        "migrations",
        "contracts",
        "theme-contract",
    ] {
        assert!(names.contains(&step), "missing step {step}: {names:?}");
    }
    let host = report.steps.iter().find(|s| s.name == "test-host").unwrap();
    assert_eq!(host.status, StepStatus::Passed, "{}", host.log);
    assert_eq!(report.artifacts.len(), 1);
    assert_eq!(report.artifacts[0].module, "events");
    assert!(report.artifacts[0].bytes > 10_000);
    assert_eq!(report.sha, sha);

    // Red: a clippy warning, a destructive schema change and (when gitleaks is
    // installed) a leaked token.
    let wt = site.create_worktree("cr_gate_red").unwrap();
    let lib = wt.read("modules/events/src/lib.rs").unwrap();
    wt.write(
        "modules/events/src/lib.rs",
        &format!("{lib}\npub fn unused_binding() {{\n    let x = 1;\n}}\n"),
    )
    .unwrap();
    let schema = wt.read("modules/events/schemas/events.venue.toml").unwrap();
    let without_website: String = schema
        .lines()
        .filter(|l| !l.starts_with("website"))
        .map(|l| format!("{l}\n"))
        .collect::<String>()
        .replace("version = 1", "version = 2");
    wt.write("modules/events/schemas/events.venue.toml", &without_website)
        .unwrap();
    // Built at runtime so this file itself never contains a token-shaped string.
    let token = format!(
        "ghp_{}{}",
        uuid::Uuid::now_v7().simple(),
        &uuid::Uuid::now_v7().simple().to_string()[28..]
    );
    wt.write(
        "docs/deploy-notes.md",
        &format!("# Notes\n\ngithub_token = \"{token}\"\n"),
    )
    .unwrap();
    let sha = wt.commit("Break things", &agent()).unwrap();
    let report = checks::run(&backend, "cr_gate_red", &wt.path, &sha, &config).await;
    assert!(!report.ok);
    let failed = |name: &str| {
        report
            .steps
            .iter()
            .find(|s| s.name == name && s.status == StepStatus::Failed)
    };
    let clippy = failed("clippy").expect("clippy should fail");
    assert!(
        clippy.diagnostics.iter().any(|d| {
            d.file.as_deref() == Some("modules/events/src/lib.rs")
                && d.message.contains("unused variable")
        }),
        "{:?}",
        clippy.diagnostics
    );
    let migrations = failed("migrations").expect("the destructive change should fail the dry-run");
    assert!(
        migrations.diagnostics[0].message.contains("destructive"),
        "{:?}",
        migrations.diagnostics
    );
    if config.gitleaks {
        let leaks = failed("gitleaks").expect("the token should fail gitleaks");
        assert!(
            leaks
                .diagnostics
                .iter()
                .any(|d| d.file.as_deref() == Some("docs/deploy-notes.md"))
        );
        let json = serde_json::to_string(&report).unwrap();
        assert!(
            !json.contains(&token),
            "the report must not contain the secret"
        );
    }
}

struct RemoveOnDrop(std::path::PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// E11-04: a new change request's first build starts from main's warm build,
/// and a one-line change rebuilds within the S3 budget (10 s).
#[tokio::test]
async fn a_new_change_request_starts_from_mains_warm_build() {
    use builder::sandbox::cache::BASE;
    use builder::sandbox::local::LocalUnsafeDev;
    use builder::sandbox::{SandboxBackend, SandboxJob};

    common::ensure_database().await;
    let tmp = tempfile::tempdir().unwrap();
    let site_path = common::site_with_events(tmp.path());
    let site = SiteRepo::open(&site_path).unwrap();
    // Its own cache, so the base starts missing. Under the repo, so the job
    // picks up its rust-toolchain.toml like the other tests' jobs.
    let cache = common::repo_root().join(format!(
        "target/builder-tests/warm-{}",
        uuid::Uuid::now_v7().simple()
    ));
    let backend = LocalUnsafeDev::new(true, &cache, Some(common::test_host())).unwrap();
    let _cleanup = RemoveOnDrop(cache.clone());
    let config = common::checks_config(&site_path);

    let refs = |_: &SiteRepo| -> Vec<String> {
        let repo = git2::Repository::open(&site_path).unwrap();
        let mut names: Vec<String> = repo
            .references()
            .unwrap()
            .flatten()
            .filter_map(|r| r.name().ok().map(str::to_string))
            .collect();
        names.sort();
        names
    };
    let before = refs(&site);
    let base = site.export_main(BASE).unwrap();
    assert!(!base.join(".git").exists());
    let warmed = checks::warm(&backend, BASE, &base, &config).await;
    assert_eq!(
        (warmed.modules, warmed.failed, &warmed.error),
        (1, 0, &None),
        "{warmed:?}"
    );
    site.remove_export(BASE).unwrap();
    assert_eq!(
        refs(&site),
        before,
        "the warm build leaves the repo's refs alone"
    );
    assert!(
        backend
            .host_target_dir(BASE)
            .join("wasm32-wasip2/release")
            .is_dir()
    );

    let wasm = |cr: &str| SandboxJob {
        change_request: cr.into(),
        program: builder::sandbox::Program::Cargo,
        args: [
            "build",
            "--offline",
            "--release",
            "--target",
            "wasm32-wasip2",
            "-p",
            "events",
        ]
        .map(String::from)
        .to_vec(),
        env: Vec::new(),
        timeout: std::time::Duration::from_secs(900),
        needs_database: false,
    };
    let wt = site.create_worktree("cr_warm").unwrap();
    let first = backend.run(&wasm("cr_warm"), &wt.path).await.unwrap();
    assert!(first.success, "{}", first.stderr);
    // Only the site's own crates compile; every dependency comes from the base.
    let compiled: Vec<&str> = first
        .stderr
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Compiling "))
        .collect();
    assert!(
        compiled
            .iter()
            .all(|c| c.starts_with("events ") || c.starts_with("site-types ")),
        "{compiled:?}"
    );

    let lib = wt.read("modules/events/src/lib.rs").unwrap();
    wt.write(
        "modules/events/src/lib.rs",
        &format!("{lib}\n// one more line\n"),
    )
    .unwrap();
    let again = backend.run(&wasm("cr_warm"), &wt.path).await.unwrap();
    assert!(again.success, "{}", again.stderr);
    eprintln!(
        "first build in a new change request: {} ms; after a one-line change: {} ms",
        first.elapsed_ms, again.elapsed_ms
    );
    assert!(again.elapsed_ms <= 10_000, "{} ms", again.elapsed_ms);
}

#[tokio::test]
async fn a_trap_in_a_host_scenario_leaves_its_coredump_in_the_report() {
    common::ensure_database().await;
    let tmp = tempfile::tempdir().unwrap();
    let site_path = common::site_with_events(tmp.path());
    let site = SiteRepo::open(&site_path).unwrap();
    let backend = common::local_backend();
    let config = common::checks_config(&site_path);

    // RSVPs trap in the component only, so native tests still pass.
    let wt = site.create_worktree("cr_coredump").unwrap();
    let lib = wt.read("modules/events/src/lib.rs").unwrap();
    let broken = lib.replacen(
        "    let user = ctx.user_id()?;\n",
        "    if cfg!(target_arch = \"wasm32\") {\n        panic!(\"broken rsvp\");\n    }\n    let user = ctx.user_id()?;\n",
        1,
    );
    assert_ne!(broken, lib);
    wt.write("modules/events/src/lib.rs", &broken).unwrap();
    let sha = wt.commit("Break RSVPs in the component", &agent()).unwrap();
    let report = checks::run(&backend, "cr_coredump", &wt.path, &sha, &config).await;

    let host = report.steps.iter().find(|s| s.name == "test-host").unwrap();
    assert_eq!(host.status, StepStatus::Failed, "{}", host.log);
    assert!(
        host.diagnostics
            .iter()
            .any(|d| d.message.contains("[coredump: events-events_rsvp_1-")),
        "{:?}\n{}",
        host.diagnostics,
        host.log
    );
    // 51 RSVPs trap across the scenarios; ten dumps are kept.
    assert_eq!(report.coredumps.len(), 10, "{:?}", report.coredumps);
    let store = config.artifacts_dir.join("cr_coredump").join(&sha);
    for dump in &report.coredumps {
        assert_eq!(dump.module, "events");
        assert!(dump.path.starts_with(&store), "{}", dump.path.display());
        let bytes = std::fs::read(&dump.path).unwrap();
        assert_eq!(&bytes[..4], b"\0asm");
        assert_eq!(bytes.len() as u64, dump.bytes);
    }
    // A file the diagnostics name is one the report kept.
    let named: Vec<&str> = host
        .diagnostics
        .iter()
        .flat_map(|d| d.message.split("[coredump: ").skip(1))
        .filter_map(|rest| rest.split_once(']').map(|(f, _)| f))
        .collect();
    assert!(
        named
            .iter()
            .any(|f| report.coredumps.iter().any(|d| d.file == *f)),
        "{named:?}"
    );
}

#[tokio::test]
async fn previews_get_synthetic_rows_and_no_production_data() {
    let production = common::main_pool("preview_prod").await;
    let types = db::load_types(
        &common::repo_root().join("schemas"),
        &common::repo_root().join("examples"),
    )
    .unwrap();
    // A production row that must never appear in the preview.
    let state = cms_core::AppState::new(
        cms_core::Config::default(),
        production.clone(),
        cms_core::types::TypeRegistry::load(&common::repo_root().join("schemas")).unwrap(),
    );
    let owner = cms_core::users::create(
        &production,
        cms_core::users::NewUser {
            email: "owner@example.com",
            display_name: "Owner",
            role: Role::Admin,
            password: None,
        },
    )
    .await
    .unwrap();
    let actor = Actor {
        id: owner.id,
        role: Role::Admin,
    };
    let prod = objects::create(
        &state,
        &actor,
        "core.article",
        json!({"title": "Secret production post", "status": "published"})
            .as_object()
            .unwrap(),
    )
    .await
    .unwrap();
    let prod_id = prod["id"].as_str().unwrap().to_string();

    let report = preview::provision(&common::database_url(), "cr_seed", types, None)
        .await
        .unwrap();
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    for ty in [
        "core.article",
        "core.page",
        "events.event",
        "events.venue",
        "events.rsvp",
    ] {
        assert!(
            report.rows.get(ty).copied().unwrap_or(0) >= preview::SEED_ROWS,
            "{ty}: {:?}",
            report.rows
        );
    }
    let pool = db::schema_pool(&common::database_url(), &report.schema)
        .await
        .unwrap();
    let ids: Vec<String> = sqlx::query("SELECT id::text AS id, title FROM obj_core_article")
        .fetch_all(&pool)
        .await
        .unwrap()
        .iter()
        .map(|r| {
            let title: String = r.get("title");
            assert!(
                !title.contains("Secret production"),
                "production data in the preview"
            );
            r.get("id")
        })
        .collect();
    assert_eq!(ids.len(), preview::SEED_ROWS);
    assert!(
        !ids.contains(&prod_id),
        "a production id appears in the preview"
    );
    let users: i64 =
        sqlx::query_scalar("SELECT count(*) FROM users WHERE email = 'owner@example.com'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(users, 0);
    pool.close().await;
    preview::teardown(&common::database_url(), "cr_seed")
        .await
        .unwrap();
}

#[tokio::test]
async fn the_builder_takes_a_change_request_from_worktree_to_merged_release() {
    let pool = common::main_pool("service_flow").await;
    let tmp = tempfile::tempdir().unwrap();
    let site_path = common::site_with_events(tmp.path());
    let releases = tmp.path().join("releases");
    let b = Builder {
        pool: pool.clone(),
        site: site_path.clone(),
        releases: releases.clone(),
        core_schemas: common::repo_root().join("schemas"),
        preview_database_url: common::database_url(),
        backend: Arc::new(common::local_backend()),
        checks: common::checks_config(&site_path),
        masked_preview: None,
    };
    let cr = "cr_flow";

    // Jobs round-trip through the queue's payload format.
    let job = BuilderJob::Open {
        change_request: cr.into(),
    };
    builder::service::enqueue(&pool, &job).await.unwrap();
    let claimed = cms_core::jobs::list(&pool, Some("builder.cr.open"), 5)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    b.handle(&job).await.unwrap();

    // The agent's edit, through the policy-checked API.
    let site = SiteRepo::open(&site_path).unwrap();
    let wt = site.worktree(cr).unwrap();
    let lib = wt.read("modules/events/src/lib.rs").unwrap();
    wt.write(
        "modules/events/src/lib.rs",
        &format!("//! Events: RSVPs with a capacity check.\n{lib}"),
    )
    .unwrap();
    // Preview before green checks is refused.
    assert!(b.preview(cr).await.is_err());

    let report = b.run_checks(cr).await.unwrap();
    assert!(
        report.ok,
        "{:#?}",
        report.failed_steps().collect::<Vec<_>>()
    );
    let head = report.sha.clone();

    b.handle(&BuilderJob::Preview {
        change_request: cr.into(),
    })
    .await
    .unwrap();
    let bundle = cms_core::preview::bundle_dir(&releases, cr);
    assert!(bundle.join("preview.json").is_file());
    assert!(bundle.join("modules/events/events.wasm").is_file());
    assert!(bundle.join("modules/events/module.toml").is_file());
    assert!(bundle.join("theme/theme.toml").is_file());

    // Approving anything but the checked head fails.
    let wrong = BuilderJob::Merge {
        change_request: cr.into(),
        approved_sha: site.main_head().unwrap(),
        summary: "x".into(),
        agent: "a".into(),
        model: "m".into(),
    };
    assert!(b.handle(&wrong).await.is_err());

    // The checked component lives in the builder's store, not the shared target.
    let stored = &report.artifacts[0];
    assert!(
        stored
            .path
            .starts_with(tmp.path().join("artifacts").join(cr).join(&head)),
        "{}",
        stored.path.display()
    );
    // Tampering with it after the checks: the artifact and the merge are refused,
    // and main doesn't move.
    let good = std::fs::read(&stored.path).unwrap();
    let mut evil = good.clone();
    evil.extend_from_slice(b"poisoned");
    std::fs::write(&stored.path, &evil).unwrap();
    let wt_path = site.worktree(cr).unwrap().path;
    let err = builder::release::build_artifact(&releases, &wt_path, &head, &report).unwrap_err();
    assert!(
        format!("{err:#}").contains("changed since the checks ran"),
        "{err:#}"
    );
    assert!(!builder::release::unsigned_dir(&releases, &head).exists());
    let main_before = site.main_head().unwrap();
    let merge_job = BuilderJob::Merge {
        change_request: cr.into(),
        approved_sha: head.clone(),
        summary: "Document the events module".into(),
        agent: "wordrust-agent/0.1".into(),
        model: "claude-opus-5-5".into(),
    };
    assert!(b.handle(&merge_job).await.is_err());
    assert_eq!(site.main_head().unwrap(), main_before);
    std::fs::write(&stored.path, &good).unwrap();

    b.handle(&BuilderJob::Merge {
        change_request: cr.into(),
        approved_sha: head.clone(),
        summary: "Document the events module".into(),
        agent: "wordrust-agent/0.1".into(),
        model: "claude-opus-5-5".into(),
    })
    .await
    .unwrap();
    let merged = site.main_head().unwrap();
    let repo = git2::Repository::open(&site_path).unwrap();
    let commit = repo
        .find_commit(git2::Oid::from_str(&merged).unwrap())
        .unwrap();
    let trailers = parse_trailers(commit.message().unwrap());
    assert_eq!(trailers["Change-Request"], cr);
    assert_eq!(trailers["Model"], "claude-opus-5-5");
    assert!(
        trailers["Tests"].starts_with("checks green"),
        "{}",
        trailers["Tests"]
    );

    // The unsigned release artifact for the merge commit, for the deployer.
    let artifact = builder::release::unsigned_dir(&releases, &merged);
    let manifest = cms_release::verify_unsigned(&artifact).unwrap();
    assert_eq!(manifest.commit, merged);
    assert_eq!(manifest.modules[0].id, "events");

    // Cleaned up: worktree, branch, preview build; state recorded.
    assert!(!wt.path.exists());
    assert!(!bundle.exists());
    let (status, merged_sha): (String, Option<String>) = sqlx::query_as(
        "SELECT status, merged_sha FROM builder_worktrees WHERE change_request = $1",
    )
    .bind(cr)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (status.as_str(), merged_sha.as_deref()),
        ("merged", Some(merged.as_str()))
    );
    let green: bool =
        sqlx::query_scalar("SELECT ok FROM builder_checks WHERE change_request = $1 AND sha = $2")
            .bind(cr)
            .bind(&head)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(green);
}

#[tokio::test]
async fn discarding_removes_everything() {
    let pool = common::main_pool("service_discard").await;
    let tmp = tempfile::tempdir().unwrap();
    let site_path = common::site(tmp.path());
    let b = Builder {
        pool: pool.clone(),
        site: site_path.clone(),
        releases: tmp.path().join("releases"),
        core_schemas: common::repo_root().join("schemas"),
        preview_database_url: common::database_url(),
        backend: Arc::new(common::local_backend()),
        checks: common::checks_config(&site_path),
        masked_preview: None,
    };
    b.open("cr_gone").await.unwrap();
    let site = SiteRepo::open(&site_path).unwrap();
    assert!(site.worktree("cr_gone").is_ok());
    // Its target directory (as a build would leave it) goes too.
    let target = b.backend.host_target_dir("cr_gone");
    std::fs::create_dir_all(target.join("debug")).unwrap();
    b.handle(&BuilderJob::Discard {
        change_request: "cr_gone".into(),
    })
    .await
    .unwrap();
    assert!(site.worktree("cr_gone").is_err());
    assert!(!target.exists());
    let status: String =
        sqlx::query_scalar("SELECT status FROM builder_worktrees WHERE change_request = 'cr_gone'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "discarded");
}

#[tokio::test]
async fn the_cms_worker_and_the_builder_never_take_each_others_jobs() {
    use cms_core::jobs::{BuilderJobQueue, JobQueue, NewJob, PgJobQueue};
    use std::time::Duration;

    let pool = common::main_pool("queue_scope").await;
    builder::service::enqueue(
        &pool,
        &BuilderJob::Open {
            change_request: "cr_q".into(),
        },
    )
    .await
    .unwrap();
    cms_core::jobs::enqueue(&pool, NewJob::new("core.email.send", b"{}".to_vec()))
        .await
        .unwrap();
    let core = PgJobQueue { pool: pool.clone() };
    let builder_q = BuilderJobQueue { pool: pool.clone() };
    let taken = core
        .claim("cms", Duration::from_secs(60), 10)
        .await
        .unwrap();
    assert_eq!(
        taken.iter().map(|j| j.name.as_str()).collect::<Vec<_>>(),
        ["core.email.send"]
    );
    let taken = builder_q
        .claim("builder", Duration::from_secs(60), 10)
        .await
        .unwrap();
    assert_eq!(
        taken.iter().map(|j| j.name.as_str()).collect::<Vec<_>>(),
        ["builder.cr.open"]
    );
}

/// On a fresh install the builder can start before `cms` has applied the
/// schema; its one-off startup steps (the mirror sync, recovery, the warm
/// build) wait for the schema rather than failing for good.
#[tokio::test]
async fn the_builder_waits_for_the_schema_before_its_startup_steps() {
    common::ensure_database().await;
    let schema = "b_wait_for_schema";
    let url = common::database_url();
    let admin = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with(common::with_user(&url))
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
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect_with(common::with_user(&url).options([("search_path", schema)]))
        .await
        .unwrap();

    // Stopping while it waits returns false.
    let (tx, mut rx) = tokio::sync::watch::channel(false);
    let waiting = {
        let pool = pool.clone();
        tokio::spawn(async move { builder::service::wait_for_schema(&pool, &mut rx).await })
    };
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!waiting.is_finished(), "no schema yet: still waiting");
    tx.send(true).unwrap();
    assert!(!waiting.await.unwrap());

    // Once cms applies the schema, it returns true.
    let (_tx, mut rx) = tokio::sync::watch::channel(false);
    let waiting = {
        let pool = pool.clone();
        tokio::spawn(async move { builder::service::wait_for_schema(&pool, &mut rx).await })
    };
    let types = cms_core::types::TypeRegistry::load(&common::repo_root().join("schemas")).unwrap();
    cms_core::db::migrate(&pool, &types).await.unwrap();
    let ready = tokio::time::timeout(Duration::from_secs(10), waiting)
        .await
        .expect("returns once the tables exist")
        .unwrap();
    assert!(ready);
}
