//! A site with `cms` and the builder in one process, local bare remotes and a
//! developer who pushes to them: for the remote push/pull (E09c-03) and
//! external-commit gate (E09c-04) tests.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use builder::service::{Builder, BuilderJob};
use cms_core::auth::{AuthUser, Role};
use cms_core::config::Config;
use cms_core::jobs::{BuilderJobQueue, JobQueue};
use cms_core::{AppState, remote, users};
use git2::{IndexAddOption, Repository, Signature};
use serde_json::Value;

const PASSWORD: &str = "correct horse battery staple";

/// One directory for every test's local remotes: the allow-list is an
/// environment variable, shared by the tests in a binary.
pub fn remotes_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root =
            std::env::temp_dir().join(format!("wordrust-m2d-remotes-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        // SAFETY: set once, before any test reads it, and never changed.
        unsafe { std::env::set_var(remote::LOCAL_REMOTES_ENV, &root) };
        root
    })
}

/// A new bare repository under the allowed root, its HEAD on `main`.
pub fn bare_remote(name: &str) -> PathBuf {
    let path = remotes_root().join(format!("{name}-{}.git", uuid::Uuid::now_v7().simple()));
    let repo = Repository::init_bare(&path).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    path
}

pub struct Site {
    pub _tmp: tempfile::TempDir,
    pub state: AppState,
    pub admin: AuthUser,
    pub builder: Builder,
    pub site: PathBuf,
}

/// `cms` (AppState, an admin with a fresh step-up) and a builder on the site
/// `make_site` creates under the data root (`<data>/site`).
pub async fn setup(name: &str, make_site: fn(&Path) -> PathBuf) -> Site {
    let pool = super::main_pool(name).await;
    let tmp = tempfile::tempdir().unwrap();
    let site = make_site(tmp.path());
    let root = super::repo_root();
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
    let id = users::create(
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
        id,
        email: "admin@example.com".into(),
        display_name: "Admin".into(),
        role: Role::Admin,
        csrf_token: String::new(),
        session_id: String::new(),
        stepped_up_at: Some(chrono::Utc::now()),
    };
    let builder = Builder {
        pool: pool.clone(),
        site: site.clone(),
        releases: state.config.data_root().releases(),
        core_schemas: root.join("schemas"),
        preview_database_url: super::database_url(),
        backend: Arc::new(super::local_backend()),
        checks: super::checks_config(&site),
        masked_preview: None,
    };
    // What `builder serve` does at startup.
    remote::handoff_key(&site).unwrap();
    Site {
        _tmp: tmp,
        state,
        admin,
        builder,
        site,
    }
}

/// Runs every queued builder job, as `builder serve` would; returns each
/// job's name and result.
pub async fn run_builder_jobs(s: &Site) -> Vec<(String, Result<(), String>)> {
    run_builder_jobs_limit(s, usize::MAX).await
}

/// Runs up to `limit` queued builder jobs.
pub async fn run_builder_jobs_limit(s: &Site, limit: usize) -> Vec<(String, Result<(), String>)> {
    let queue = BuilderJobQueue {
        pool: s.state.pool.clone(),
    };
    let mut done = Vec::new();
    while done.len() < limit {
        let jobs = queue
            .claim("test-builder", Duration::from_secs(600), 1)
            .await
            .unwrap();
        let Some(job) = jobs.into_iter().next() else {
            return done;
        };
        let payload: BuilderJob = serde_json::from_slice(&job.payload).unwrap();
        assert_eq!(payload.name(), job.name);
        let result = s
            .builder
            .handle(&payload)
            .await
            .map_err(|e| format!("{e:#}"));
        queue.complete(job.id, "test-builder").await.unwrap();
        done.push((job.name, result));
    }
    done
}

pub async fn configure(s: &Site, body: Value) -> Value {
    remote::configure(&s.state, &s.admin, &body).await.unwrap()
}

/// A developer's clone of `remote` with one new commit pushed to `main`:
/// `files` written (path, contents), as Jane Developer.
pub fn developer_pushes(remote: &Path, files: &[(&str, &str)], message: &str) -> String {
    let dev = remotes_root().join(format!("dev-{}", uuid::Uuid::now_v7().simple()));
    let repo = Repository::clone(remote.to_str().unwrap(), &dev).unwrap();
    for (file, text) in files {
        std::fs::create_dir_all(dev.join(file).parent().unwrap()).unwrap();
        std::fs::write(dev.join(file), text).unwrap();
    }
    let mut index = repo.index().unwrap();
    index.add_all(["*"], IndexAddOption::DEFAULT, None).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let sig = Signature::now("Jane Developer", "jane@example.invalid").unwrap();
    let oid = repo
        .commit(Some("HEAD"), &sig, &sig, message, &tree, &[&parent])
        .unwrap();
    let mut origin = repo.find_remote("origin").unwrap();
    origin
        .push(&["refs/heads/main:refs/heads/main"], None)
        .unwrap();
    oid.to_string()
}

/// A file as the remote's `main` has it.
pub fn remote_file(remote: &Path, path: &str) -> String {
    let repo = Repository::open_bare(remote).unwrap();
    let tree = repo
        .find_reference("refs/heads/main")
        .unwrap()
        .peel_to_commit()
        .unwrap()
        .tree()
        .unwrap();
    let blob = tree
        .get_path(Path::new(path))
        .unwrap()
        .to_object(&repo)
        .unwrap()
        .peel_to_blob()
        .unwrap();
    String::from_utf8(blob.content().to_vec()).unwrap()
}

pub fn remote_main(remote: &Path) -> Option<String> {
    Repository::open_bare(remote)
        .unwrap()
        .find_reference("refs/heads/main")
        .ok()
        .map(|r| r.peel_to_commit().unwrap().id().to_string())
}

pub async fn run_row(
    s: &Site,
    run: &str,
) -> (String, Option<String>, Option<String>, Option<String>) {
    sqlx::query_as(
        "SELECT status, commit_sha, change_request, detail FROM builder_remote_runs WHERE id = $1::uuid",
    )
    .bind(run)
    .fetch_one(&s.state.pool)
    .await
    .unwrap()
}

pub async fn status_of(s: &Site, cr: &str) -> String {
    sqlx::query_scalar("SELECT status FROM change_requests WHERE id = $1")
        .bind(cr)
        .fetch_one(&s.state.pool)
        .await
        .unwrap()
}
