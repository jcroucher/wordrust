//! "Import a WordPress theme" (E16b-06): an uploaded block theme is
//! converted into its change request's worktree, checked, and left `ready`
//! for a human, with the report's summary on the change request. A theme
//! that can't be converted fails the change request, saying why.

mod common;

use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use builder::service::{Builder, BuilderJob};
use cms_core::auth::{AuthUser, Role};
use cms_core::config::Config;
use cms_core::jobs::{BuilderJobQueue, JobQueue};
use cms_core::{AppState, appearance, users};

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

/// `dir` zipped under `top/`.
fn zip_dir(dir: &Path, top: &str) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        for e in walkdir::WalkDir::new(dir).into_iter().flatten() {
            if !e.file_type().is_file() {
                continue;
            }
            let rel = e.path().strip_prefix(dir).unwrap().display().to_string();
            w.start_file(
                format!("{top}/{rel}"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            w.write_all(&std::fs::read(e.path()).unwrap()).unwrap();
        }
        w.finish().unwrap();
    }
    buf.into_inner()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_uploaded_block_theme_arrives_as_a_reviewed_change_request() {
    let pool = common::main_pool("theme_import").await;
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
    let id = users::create(
        &pool,
        users::NewUser {
            email: "admin@example.com",
            display_name: "Admin",
            role: Role::Admin,
            password: Some("correct horse battery staple"),
        },
    )
    .await
    .unwrap()
    .id;
    let admin = AuthUser {
        id,
        email: "admin@example.com".into(),
        display_name: "Admin".into(),
        role: Role::Admin,
        csrf_token: String::new(),
        session_id: String::new(),
        stepped_up_at: None,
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

    let tt5 = zip_dir(
        &root.join("fixtures/themes/twentytwentyfive"),
        "twentytwentyfive",
    );
    let cr = appearance::import_theme(&state, &admin, "twentytwentyfive.1.5.zip", tt5)
        .await
        .unwrap();
    assert_eq!(run_builder_jobs(&pool, &b).await, ["builder.theme.import"]);
    let (status, request, failure): (String, String, Option<String>) =
        sqlx::query_as("SELECT status, request, failure FROM change_requests WHERE id = $1")
            .bind(&cr)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "ready", "{failure:?}");
    assert!(
        request.starts_with("Converted twentytwentyfive.1.5.zip: 8 templates, 100% mapped"),
        "{request}"
    );
    let wt = builder::worktree::SiteRepo::open(&site_path)
        .unwrap()
        .worktree(&cr)
        .unwrap();
    assert!(
        wt.path
            .join("themes/twenty-twenty-five/theme.toml")
            .is_file()
    );
    assert!(
        wt.path
            .join("themes/twenty-twenty-five/conversion-report.json")
            .is_file()
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM theme_uploads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "the upload is deleted once imported");

    // A classic theme (no theme.json): the change request fails, saying why.
    let classic_dir = tmp.path().join("classic");
    std::fs::create_dir_all(&classic_dir).unwrap();
    std::fs::write(classic_dir.join("style.css"), "/*\nTheme Name: Classic\n*/").unwrap();
    std::fs::write(classic_dir.join("index.php"), "<?php get_header();").unwrap();
    let cr2 = appearance::import_theme(
        &state,
        &admin,
        "classic.zip",
        zip_dir(&classic_dir, "classic"),
    )
    .await
    .unwrap();
    run_builder_jobs(&pool, &b).await;
    let (status, failure): (String, Option<String>) =
        sqlx::query_as("SELECT status, failure FROM change_requests WHERE id = $1")
            .bind(&cr2)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "failed");
    assert!(failure.unwrap().contains("not a block theme"));

    // Not a zip at all: refused before anything is stored.
    let err = appearance::import_theme(&state, &admin, "x.zip", b"hello".to_vec())
        .await
        .unwrap_err();
    assert_eq!(err.status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
}
