//! The visual editor's repo side (M6): a saved draft is committed to
//! `drafts/<user>` (E16a-08), and publishing makes exactly one release and
//! one commit on `main` with the draft's files (E16a-09, DoD 6.3).

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use builder::merge::parse_trailers;
use builder::service::{Builder, BuilderJob};
use builder::worktree::SiteRepo;
use cms_core::auth::{AuthUser, Role};
use cms_core::config::Config;
use cms_core::jobs::{BuilderJobQueue, JobQueue};
use cms_core::{AppState, editor, users};

const PASSWORD: &str = "correct horse battery staple";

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

fn blob_at(repo: &git2::Repository, commit: &git2::Commit, path: &str) -> Option<String> {
    let entry = commit
        .tree()
        .unwrap()
        .get_path(std::path::Path::new(path))
        .ok()?;
    let blob = repo.find_blob(entry.id()).ok()?;
    Some(String::from_utf8(blob.content().to_vec()).unwrap())
}

fn changed_paths(repo: &git2::Repository, from: &git2::Commit, to: &git2::Commit) -> Vec<String> {
    let diff = repo
        .diff_tree_to_tree(Some(&from.tree().unwrap()), Some(&to.tree().unwrap()), None)
        .unwrap();
    let mut out: Vec<String> = diff
        .deltas()
        .filter_map(|d| d.new_file().path().map(|p| p.display().to_string()))
        .collect();
    out.sort();
    out
}

const OVERRIDES: &str =
    r#"{"format": 1, "overrides": {"home/posts": {"base": {"padding-block": "{space.6}"}}}}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_lives_on_its_branch_and_publishes_as_one_commit_and_one_release() {
    let pool = common::main_pool("design_publish").await;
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
    // The site's theme, as `cms serve` loads it from the repo at boot.
    let renderer =
        Arc::new(cms_theme::ThemeRenderer::load(&site_path.join("themes/default")).unwrap());
    let state = AppState::with_renderer(config, pool.clone(), types, renderer);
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
    let admin = |stepped_up: bool| AuthUser {
        id: admin_id,
        email: "admin@example.com".into(),
        display_name: "Admin".into(),
        role: Role::Admin,
        csrf_token: String::new(),
        session_id: String::new(),
        stepped_up_at: stepped_up.then(chrono::Utc::now),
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
    let repo = git2::Repository::open(&site_path).unwrap();
    let main_before = site.main_head().unwrap();

    // A draft: a darker accent, a style override and a hero on the home page.
    let theme_dir = site_path.join("themes/default");
    let tokens = std::fs::read_to_string(theme_dir.join("tokens.json"))
        .unwrap()
        .replace("\"accent\": \"#0b5cad\"", "\"accent\": \"#084887\"");
    let home = serde_json::json!({"sections": [
        {"id": "header", "type": "site-header"},
        {"id": "welcome", "type": "hero", "settings": {"heading": "Hello"}},
        {"id": "posts", "type": "post-list", "settings": {"heading": "Latest posts", "count": 10}},
        {"id": "footer", "type": "site-footer"}
    ]})
    .to_string();
    let files = BTreeMap::from([
        ("tokens.json".to_string(), tokens.clone()),
        ("overrides.json".to_string(), OVERRIDES.to_string()),
        ("templates/home.json".to_string(), home.clone()),
    ]);
    let draft = editor::save(&state, admin_id, files.clone(), Some(0))
        .await
        .unwrap()
        .unwrap();
    // Two saves before the builder runs: still one queued job.
    editor::save(&state, admin_id, files.clone(), Some(draft.revision))
        .await
        .unwrap();
    assert_eq!(run_builder_jobs(&pool, &b).await, ["builder.draft.commit"]);

    // drafts/<user>: one commit on main with the draft's files; main as it was.
    let branch = format!("refs/heads/drafts/{admin_id}");
    let tip = repo
        .find_reference(&branch)
        .unwrap()
        .peel_to_commit()
        .unwrap();
    assert_eq!(tip.parent_id(0).unwrap().to_string(), main_before);
    let main = repo
        .find_commit(git2::Oid::from_str(&main_before).unwrap())
        .unwrap();
    assert_eq!(
        changed_paths(&repo, &main, &tip),
        [
            "themes/default/overrides.json",
            "themes/default/templates/home.json",
            "themes/default/tokens.json"
        ]
    );
    assert_eq!(
        blob_at(&repo, &tip, "themes/default/overrides.json").as_deref(),
        Some(OVERRIDES)
    );
    assert_eq!(site.main_head().unwrap(), main_before);
    assert!(
        !theme_dir.join("overrides.json").exists(),
        "the checkout is untouched"
    );
    // Running it again changes nothing.
    b.handle(&BuilderJob::Draft { user: admin_id })
        .await
        .unwrap();
    assert_eq!(
        repo.find_reference(&branch)
            .unwrap()
            .peel_to_commit()
            .unwrap()
            .id(),
        tip.id()
    );

    // Publishing needs a fresh step-up.
    let revision = editor::get(&state, admin_id)
        .await
        .unwrap()
        .unwrap()
        .revision;
    let err = editor::publish(&state, &admin(false), revision)
        .await
        .unwrap_err();
    assert_eq!(err.code, "step_up_required", "{}", err.message);
    let releases_before: i64 = sqlx::query_scalar("SELECT count(*) FROM releases")
        .fetch_one(&pool)
        .await
        .unwrap();

    let published = editor::publish(&state, &admin(true), revision)
        .await
        .unwrap();
    assert_eq!(
        published.files,
        ["overrides.json", "templates/home.json", "tokens.json"]
    );
    // One release, live at once: the site renders the draft.
    let releases_after: i64 = sqlx::query_scalar("SELECT count(*) FROM releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(releases_after, releases_before + 1);
    assert_eq!(
        state.release().map(|r| r.commit),
        Some(published.commit_sha.clone())
    );
    let live = state.renderer().editor().unwrap();
    assert_eq!(live["templates"]["home"]["sections"][1]["id"], "welcome");
    assert_eq!(
        live["overrides"]["overrides"]["home/posts"]["base"]["padding-block"],
        "{space.6}"
    );
    // The draft is gone.
    assert!(editor::get(&state, admin_id).await.unwrap().is_none());

    // The builder records it: one commit on main with exactly those files,
    // and the draft branch is deleted.
    assert_eq!(
        run_builder_jobs(&pool, &b).await,
        ["builder.theme.commit", "builder.draft.commit"]
    );
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_count(), 1);
    assert_eq!(
        head.parent_id(0).unwrap().to_string(),
        main_before,
        "exactly one commit"
    );
    assert_eq!(
        changed_paths(&repo, &main, &head),
        [
            "themes/default/overrides.json",
            "themes/default/templates/home.json",
            "themes/default/tokens.json"
        ]
    );
    assert_eq!(
        std::fs::read_to_string(theme_dir.join("tokens.json")).unwrap(),
        tokens
    );
    assert_eq!(
        std::fs::read_to_string(theme_dir.join("templates/home.json")).unwrap(),
        home
    );
    let trailers = parse_trailers(head.message().unwrap());
    assert_eq!(trailers["Change-Request"], published.change_request_id);
    assert_eq!(trailers["Agent"], "human");
    assert!(
        head.message()
            .unwrap()
            .starts_with("Publish design changes to default")
    );
    assert!(
        repo.find_reference(&branch).is_err(),
        "the draft branch is deleted"
    );
    let recorded: Option<String> =
        sqlx::query_scalar("SELECT merged_sha FROM change_requests WHERE id = $1")
            .bind(&published.change_request_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(recorded, Some(head.id().to_string()));

    // Nothing to publish now.
    let err = editor::publish(&state, &admin(true), 1).await.unwrap_err();
    assert_eq!(err.code, "no_draft");
}
