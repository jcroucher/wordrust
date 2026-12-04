//! A theme switch in Appearance must survive later builder releases (E06-10):
//! the switch is recorded in the site repo's `site.toml` by the builder, change
//! requests opened before it can't merge without it, and the next release
//! built from the repo ships the switched theme.

mod common;

use std::sync::Arc;
use std::time::Duration;

use builder::merge::parse_trailers;
use builder::service::{Builder, BuilderJob};
use builder::worktree::SiteRepo;
use cms_core::auth::{AuthUser, Role};
use cms_core::config::Config;
use cms_core::jobs::{BuilderJobQueue, JobQueue};
use cms_core::releases::{self, DeployOptions, approval, change_requests};
use cms_core::{AppState, appearance, users};

const PASSWORD: &str = "correct horse battery staple";

fn live_theme(state: &AppState) -> Option<String> {
    state.renderer().info().map(|i| i.id)
}

/// Runs every queued builder job, as `builder serve` would.
async fn run_builder_jobs(pool: &sqlx::PgPool, b: &Builder) -> Vec<String> {
    let queue = BuilderJobQueue { pool: pool.clone() };
    let mut names = Vec::new();
    loop {
        let jobs = queue
            .claim("test-builder", Duration::from_secs(600), 1)
            .await
            .unwrap();
        let Some(job) = jobs.into_iter().next() else {
            return names;
        };
        let payload: BuilderJob = serde_json::from_slice(&job.payload).unwrap();
        assert_eq!(payload.name(), job.name);
        b.handle(&payload).await.unwrap();
        queue.complete(job.id, "test-builder").await.unwrap();
        names.push(job.name);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_theme_switch_survives_an_unrelated_builder_release() {
    let pool = common::main_pool("theme_switch").await;
    let tmp = tempfile::tempdir().unwrap();
    // The site repo lives where cms looks for it: `<data>/site`.
    let site_path = common::site(tmp.path());
    let root = common::repo_root();
    let config = Config {
        data_dir: tmp.path().to_path_buf(),
        base_url: "http://test.local".into(),
        schemas_dir: root.join("schemas"),
        themes_dir: root.join("themes"),
        admin_dir: root.join("target/no-admin-in-tests"),
        ..Config::default()
    };
    let types = cms_core::types::TypeRegistry::load(&root.join("schemas")).unwrap();
    let state = AppState::new(config, pool.clone(), types);
    state.set_release_loader(Arc::new(cms_deploy::SiteLoader));
    let admin_id = users::create(
        &pool,
        users::NewUser {
            email: "admin@example.com",
            display_name: "Admin",
            role: Role::Admin,
            password: Some(PASSWORD),
        },
    )
    .await
    .unwrap()
    .id;
    let admin = AuthUser {
        id: admin_id,
        email: "admin@example.com".into(),
        display_name: "Admin".into(),
        role: Role::Admin,
        csrf_token: String::new(),
        session_id: String::new(),
        stepped_up_at: Some(chrono::Utc::now()),
    };
    let b = Builder {
        pool: pool.clone(),
        site: site_path.clone(),
        releases: state.config.data_root().releases(),
        core_schemas: root.join("schemas"),
        preview_database_url: common::database_url(),
        backend: Arc::new(common::local_backend()),
        checks: common::checks_config(&site_path),
        masked_preview: None,
    };
    let site = SiteRepo::open(&site_path).unwrap();
    assert!(
        std::fs::read_to_string(site_path.join("site.toml"))
            .unwrap()
            .contains("active = \"default\"")
    );
    assert!(!site_path.join("themes/ledger").exists());

    // An unrelated change, opened before the switch (its branch has the old
    // site.toml).
    let cr = change_requests::create(&pool, "Add a colophon", Some(admin_id))
        .await
        .unwrap();
    b.open(&cr.id).await.unwrap();
    site.worktree(&cr.id)
        .unwrap()
        .write(
            "docs/colophon.md",
            "# Colophon\n\nSet in the site's theme.\n",
        )
        .unwrap();

    // Switch to Ledger (bundled with core, not in the repo): live at once.
    let switched = appearance::switch(&state, &admin, "ledger").await.unwrap();
    assert_eq!(live_theme(&state).as_deref(), Some("ledger"));

    // The builder records it on main: site.toml, the vendored theme, trailers.
    assert_eq!(run_builder_jobs(&pool, &b).await, ["builder.theme.commit"]);
    let toml = std::fs::read_to_string(site_path.join("site.toml")).unwrap();
    assert!(toml.contains("active = \"ledger\""), "{toml}");
    assert!(toml.contains("[egress]"), "the rest of site.toml is kept");
    assert!(site_path.join("themes/ledger/theme.toml").is_file());
    assert!(site_path.join("themes/default/theme.toml").is_file());
    let repo = git2::Repository::open(&site_path).unwrap();
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    let trailers = parse_trailers(head.message().unwrap());
    assert_eq!(trailers["Change-Request"], switched.change_request_id);
    assert_eq!(trailers["Agent"], "human");
    let recorded: Option<String> =
        sqlx::query_scalar("SELECT merged_sha FROM change_requests WHERE id = $1")
            .bind(&switched.change_request_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(recorded, Some(head.id().to_string()));
    // Re-running the job is a no-op (no second commit).
    b.handle(&BuilderJob::Theme {
        change_request: switched.change_request_id.clone(),
        theme: "ledger".into(),
        release: switched.commit_sha.clone(),
        files: Vec::new(),
    })
    .await
    .unwrap();
    assert_eq!(site.main_head().unwrap(), head.id().to_string());

    // The change opened before the switch can't merge as checked: main moved.
    let report = b.run_checks(&cr.id).await.unwrap();
    assert!(
        report.ok,
        "{:#?}",
        report.failed_steps().collect::<Vec<_>>()
    );
    let merge = |sha: String| BuilderJob::Merge {
        change_request: cr.id.clone(),
        approved_sha: sha,
        summary: "Add a colophon".into(),
        agent: "human".into(),
        model: "none".into(),
    };
    let err = b.handle(&merge(report.sha.clone())).await.unwrap_err();
    assert!(format!("{err:#}").contains("main has moved"), "{err:#}");

    // Updated from main and checked again, it merges and its release ships
    // Ledger.
    site.update_from_main(&cr.id).unwrap();
    let report = b.run_checks(&cr.id).await.unwrap();
    assert!(
        report.ok,
        "{:#?}",
        report.failed_steps().collect::<Vec<_>>()
    );
    b.handle(&merge(report.sha.clone())).await.unwrap();
    let merged = site.main_head().unwrap();
    let unsigned = builder::release::unsigned_dir(&b.releases, &merged);
    let theme_toml = std::fs::read_to_string(unsigned.join("theme/theme.toml")).unwrap();
    assert!(theme_toml.contains("id = \"ledger\""), "{theme_toml}");

    // Deployed through the normal approval: the live theme stays Ledger.
    let manifest = releases::install_artifact(&state, &unsigned).unwrap();
    change_requests::set_artifact(&pool, &cr.id, &merged, &manifest.artifact_hash())
        .await
        .unwrap();
    let minted = approval::mint(&state, &admin, &cr.id, &[]).await.unwrap();
    // While that change is deploying, another switch is refused: it would be
    // undone by a release built before it.
    let err = appearance::switch(&state, &admin, "default")
        .await
        .unwrap_err();
    assert_eq!(err.code, "deploy_in_progress", "{}", err.message);
    releases::deploy(
        &state,
        &minted.token,
        Some(&merged),
        &DeployOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(live_theme(&state).as_deref(), Some("ledger"));
}

#[tokio::test]
async fn a_release_whose_theme_is_missing_from_the_repo_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let site_path = common::site(tmp.path());
    let toml = std::fs::read_to_string(site_path.join("site.toml")).unwrap();
    std::fs::write(
        site_path.join("site.toml"),
        builder::theme::set_active(&toml, "ledger").unwrap(),
    )
    .unwrap();
    let report: builder::checks::ChecksReport = serde_json::from_value(serde_json::json!({
        "change_request": "cr_x", "sha": "abc1234", "ok": true, "sandbox": "local",
        "isolation": "none", "started_at": "2026-10-16T00:00:00Z", "duration_ms": 0,
        "modules": [], "steps": [], "artifacts": [],
    }))
    .unwrap();
    let err = builder::release::build_artifact(
        &tmp.path().join("releases"),
        &site_path,
        "abc1234",
        &report,
    )
    .unwrap_err();
    assert!(
        format!("{err:#}").contains("themes/ledger/theme.toml doesn't exist"),
        "{err:#}"
    );
}
