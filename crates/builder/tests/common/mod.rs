//! Builder test helpers: a site repo from the real template, with the example
//! events module on `main`, and the `wordrust_test` database.
#![allow(dead_code)]

pub mod remote_env;

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use builder::checks::{ChecksConfig, MigrationDryRun, TestHostSetup};
use builder::sandbox::local::LocalUnsafeDev;
use git2::{IndexAddOption, Repository, Signature};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

/// The test database: `wordrust_test`, or `CMS_TEST_DB` so parallel runs
/// (several worktrees or agents) don't wipe each other's schemas.
pub fn test_db() -> String {
    std::env::var("CMS_TEST_DB").unwrap_or_else(|_| "wordrust_test".into())
}

pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// A fresh site repo at `<tmp>/site`, made by `cms init`'s code from the
/// template and the default theme.
pub fn site(tmp: &Path) -> PathBuf {
    let root = repo_root();
    let site = tmp.join("site");
    cms_core::site_repo::init(
        &site,
        &root.join("templates/site"),
        &root.join("themes/default"),
    )
    .unwrap();
    site
}

/// Records the site repo's current `main` as the builder's (E09c-04), as a
/// builder merge would: for tests that set `main` up with [`commit_main`]
/// after the builder has already looked at it.
pub async fn trust_main(pool: &PgPool, site: &Path) {
    let main = builder::worktree::SiteRepo::open(site)
        .unwrap()
        .main_head()
        .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    cms_core::remote::set_trusted_main(&mut conn, &main, None, "test setup")
        .await
        .unwrap();
}

/// Commits everything in the site repo's main checkout as someone with access
/// to the repo would. Once the builder has looked at the repo, that's a
/// commit it didn't make unless the test calls [`trust_main`].
pub fn commit_main(site: &Path, message: &str) -> String {
    let repo = Repository::open(site).unwrap();
    let mut index = repo.index().unwrap();
    index.add_all(["*"], IndexAddOption::DEFAULT, None).unwrap();
    index.update_all(["*"], None).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let sig = Signature::now("Site Owner", "owner@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &[&parent])
        .unwrap()
        .to_string()
}

pub fn copy_tree(from: &Path, to: &Path) {
    for entry in walkdir::WalkDir::new(from) {
        let entry = entry.unwrap();
        let rel = entry.path().strip_prefix(from).unwrap();
        if rel.components().any(|c| c.as_os_str() == "target") {
            continue;
        }
        let dst = to.join(rel);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&dst).unwrap();
        } else {
            std::fs::copy(entry.path(), &dst).unwrap();
        }
    }
}

/// A site with the example events module on main, as an owner would set it up:
/// the module, the generated `site-types`, and a workspace that builds them.
/// The SDK is referenced by absolute path (sites get it from the crate mirror
/// later, E11-09).
pub fn site_with_events(tmp: &Path) -> PathBuf {
    let site = site(tmp);
    let root = repo_root();
    let examples = root.join("examples");
    copy_tree(
        &examples.join("modules/events"),
        &site.join("modules/events"),
    );
    copy_tree(&examples.join("site-types"), &site.join("site-types"));
    std::fs::copy(examples.join("Cargo.lock"), site.join("Cargo.lock")).unwrap();
    let sdk = root.join("crates/cms-sdk").display().to_string();
    for manifest in ["modules/events/Cargo.toml", "site-types/Cargo.toml"] {
        let path = site.join(manifest);
        let text = std::fs::read_to_string(&path).unwrap();
        let text = text
            .replace("\"../../../crates/cms-sdk\"", &format!("\"{sdk}\""))
            .replace("\"../../crates/cms-sdk\"", &format!("\"{sdk}\""));
        std::fs::write(&path, text).unwrap();
    }
    std::fs::write(
        site.join("Cargo.toml"),
        r#"[workspace]
resolver = "3"
members = ["modules/*", "site-types"]

[workspace.package]
edition = "2024"
license = "Apache-2.0"

[profile.release]
opt-level = "z"
lto = "thin"
codegen-units = 16
strip = true
"#,
    )
    .unwrap();
    commit_main(&site, "Add the events module");
    site
}

/// A local (unsandboxed) backend whose target directory is shared across test
/// runs, so builds stay warm. Work copies are per change request, so tests
/// must use distinct change-request ids.
pub fn local_backend() -> LocalUnsafeDev {
    let cache = repo_root().join("target/builder-tests");
    prune(&cache, Duration::from_secs(2 * 60 * 60));
    LocalUnsafeDev::new(true, &cache, Some(test_host())).unwrap()
}

/// Every run makes new change-request ids, and each gets its own target
/// directory (~250 MB) and work copy: drop those older than `age`, so the cache
/// keeps only the shared base and the runs in progress.
fn prune(cache: &Path, age: Duration) {
    for sub in ["target", "work"] {
        let Ok(entries) = std::fs::read_dir(cache.join(sub)) else {
            continue;
        };
        for e in entries.flatten() {
            let stale = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d > age);
            if stale && e.file_name().to_string_lossy().starts_with("cr_") {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// The `test-host` binary, built on demand.
pub fn test_host() -> PathBuf {
    let root = repo_root();
    // Absolute: jobs run with the worktree copy as their working directory.
    let target = std::env::var("CARGO_TARGET_DIR")
        .map(|t| root.join(t))
        .unwrap_or_else(|_| root.join("target"));
    let bin = target.join("debug/test-host");
    if !bin.exists() {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let status = std::process::Command::new(cargo)
            .args(["build", "-q", "-p", "test-host"])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(status.success(), "building test-host failed");
    }
    bin
}

pub fn database_url() -> String {
    std::env::var("CMS_TEST_DATABASE_URL")
        .unwrap_or_else(|_| format!("postgres:///{}?host=/tmp", test_db()))
}

pub fn with_user(url: &str) -> PgConnectOptions {
    let options = PgConnectOptions::from_str(url).unwrap();
    let has_user = url
        .split_once("://")
        .is_some_and(|(_, rest)| rest.split(['/', '?']).next().unwrap_or("").contains('@'));
    if has_user {
        options
    } else {
        options.username(&std::env::var("USER").unwrap_or_else(|_| "postgres".into()))
    }
}

/// Creates the test database ([`test_db`]) if it's missing (other test binaries may race).
pub async fn ensure_database() {
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(with_user(&database_url()).database("postgres"))
        .await
        .unwrap();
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
}

/// A fresh schema `b_<name>` with the core tables (the builder's "production"
/// database in tests: the job queue and builder state).
pub async fn main_pool(name: &str) -> PgPool {
    ensure_database().await;
    let schema = format!("b_{name}");
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(with_user(&database_url()))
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
        .max_connections(4)
        .connect_with(with_user(&database_url()).options([("search_path", schema.as_str())]))
        .await
        .unwrap();
    let types = cms_core::types::TypeRegistry::load(&repo_root().join("schemas")).unwrap();
    cms_core::db::migrate(&pool, &types).await.unwrap();
    pool
}

pub fn gitleaks_available() -> bool {
    [
        "/opt/homebrew/bin/gitleaks",
        "/usr/local/bin/gitleaks",
        "/usr/bin/gitleaks",
    ]
    .iter()
    .any(|p| Path::new(p).is_file())
}

pub fn checks_config(site: &Path) -> ChecksConfig {
    let core = repo_root().join("schemas");
    ChecksConfig {
        artifacts_dir: site.parent().unwrap().join("artifacts"),
        step_timeout: Duration::from_secs(900),
        test_host: Some(TestHostSetup {
            database_url: database_url(),
            core_schemas: core.clone(),
            core_themes: Some(repo_root().join("themes")),
        }),
        migrations: Some(MigrationDryRun {
            database_url: database_url(),
            core_schemas: core,
            base_site: site.to_path_buf(),
            clone: None,
        }),
        cargo_deny: false,
        gitleaks: gitleaks_available(),
        // Tests that want the warm base ask for it.
        warm_base: false,
        mirror: None,
        perf: None,
    }
}
