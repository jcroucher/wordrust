//! The CPT UI types a WordPress migration found (E16c-03) arrive as a change
//! request: the schema files go into its worktree, the checks run (schema
//! validation, migration safety), and it waits `ready` for a human.

mod common;

use std::sync::Arc;
use std::time::Duration;

use builder::service::{Builder, BuilderJob};
use cms_core::auth::Role;
use cms_core::config::Config;
use cms_core::import::{migration, plugins::Found};
use cms_core::jobs::{BuilderJobQueue, JobQueue};
use cms_core::{AppState, users};

async fn run_builder_jobs(pool: &sqlx::PgPool, b: &Builder) -> Vec<String> {
    let queue = BuilderJobQueue { pool: pool.clone() };
    let mut names = Vec::new();
    loop {
        let jobs = queue
            .claim("test-builder", Duration::from_secs(900), 1)
            .await
            .unwrap();
        let Some(job) = jobs.into_iter().next() else {
            return names;
        };
        let payload: BuilderJob = serde_json::from_slice(&job.payload).unwrap();
        b.handle(&payload).await.unwrap();
        queue.complete(job.id, "test-builder").await.unwrap();
        names.push(job.name);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_migrations_plugin_types_arrive_as_a_reviewed_change_request() {
    let pool = common::main_pool("migration_schemas").await;
    let tmp = tempfile::tempdir().unwrap();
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
    let admin = users::create(
        &pool,
        users::NewUser {
            email: "admin@example.com",
            display_name: "Admin",
            role: Role::Admin,
            password: None,
        },
    )
    .await
    .unwrap()
    .id;

    // A migration whose dump had CPT UI and ACF.
    let id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO migrations (id, source, site_url, inventory, plan) VALUES ($1, 'site.xml', 'https://fixture.example.test', '{}', '{}')",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let found = Found::read_file(&root.join("fixtures/wp-plugins/site.sql")).unwrap();
    let dir = migration::dir(&state, id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugins.json"),
        serde_json::to_vec(&found).unwrap(),
    )
    .unwrap();

    let cr = migration::propose_schemas(&state, admin, id).await.unwrap();
    // Asking again while it's open gives the same change request.
    assert_eq!(
        migration::propose_schemas(&state, admin, id).await.unwrap(),
        cr
    );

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
    assert_eq!(run_builder_jobs(&pool, &b).await, ["builder.schemas.add"]);
    let (status, failure): (String, Option<String>) =
        sqlx::query_as("SELECT status, failure FROM change_requests WHERE id = $1")
            .bind(&cr)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "ready", "{failure:?}");
    let wt = builder::worktree::SiteRepo::open(&site_path)
        .unwrap()
        .worktree(&cr)
        .unwrap();
    for file in found.schemas.keys() {
        assert!(wt.path.join(file).is_file(), "{file}");
    }
}
