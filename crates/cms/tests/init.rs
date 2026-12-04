//! `cms init`, the data-root layout and the install-ID interlock, driven through
//! the real binary against a throwaway database per test.
//!
//! Database: `CMS_TEST_DATABASE_URL` (any database on the server; CI sets
//! `postgres://postgres:postgres@localhost:5432/postgres`), else the local socket
//! as `$USER`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sqlx::Connection;
use sqlx::postgres::PgConnection;

fn server_url() -> url::Url {
    let raw = std::env::var("CMS_TEST_DATABASE_URL").unwrap_or_else(|_| {
        let user = std::env::var("USER").unwrap_or_else(|_| "postgres".into());
        format!("postgres://{user}@localhost/postgres?host=/tmp")
    });
    url::Url::parse(&raw).expect("CMS_TEST_DATABASE_URL")
}

fn db_url(name: &str) -> String {
    let mut url = server_url();
    url.set_path(&format!("/{name}"));
    url.to_string()
}

/// Drops and recreates database `name`.
async fn fresh_db(name: &str) {
    let mut admin = PgConnection::connect(server_url().as_str())
        .await
        .expect("connect to Postgres");
    for sql in [
        format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"),
        format!("CREATE DATABASE {name}"),
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut admin)
            .await
            .expect("recreate test database");
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Site {
    db: String,
    _dir: tempfile::TempDir,
    data: PathBuf,
}

impl Site {
    async fn new(name: &str) -> Self {
        let db = format!("wordrust_cms_test_{name}");
        fresh_db(&db).await;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        Self {
            db,
            _dir: dir,
            data,
        }
    }

    fn cms(&self, args: &[&str]) -> Output {
        self.cms_env(args, &[])
    }

    fn cms_env(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let root = repo();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cms"));
        cmd.args(args)
            .current_dir(&root)
            .env("CMS_DATABASE_URL", db_url(&self.db))
            .env("CMS_DATA_DIR", &self.data)
            .env("CMS_SCHEMAS_DIR", root.join("schemas"))
            .env("CMS_THEMES_DIR", root.join("themes"))
            .env("CMS_SITE_TEMPLATE_DIR", root.join("templates/site"))
            .env("RUST_LOG", "warn")
            .env_remove("CMS_REQUIRE_MOUNT")
            .env_remove("CMS_CONFIG");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.output().expect("run cms")
    }

    fn marker(&self, rel: &str) -> String {
        std::fs::read_to_string(self.data.join(rel))
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    async fn db_install_id(&self) -> String {
        let mut conn = PgConnection::connect(&db_url(&self.db)).await.unwrap();
        sqlx::query_scalar("SELECT value->>'id' FROM settings WHERE key = 'install'")
            .fetch_one(&mut conn)
            .await
            .unwrap()
    }
}

fn ok(out: &Output) -> String {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "cms failed:\n{text}");
    text
}

fn refused(out: &Output) -> String {
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success(), "cms should have refused:\n{text}");
    assert!(text.contains("refusing to start"), "{text}");
    text
}

fn commit_count(site: &Path) -> usize {
    let out = Command::new("git")
        .args(["rev-list", "--count", "HEAD"])
        .current_dir(site)
        .output()
        .expect("git");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or(0)
}

#[tokio::test]
async fn init_creates_the_layout_repo_and_markers() {
    let s = Site::new("init").await;
    let out = ok(&s.cms(&["init"]));
    assert!(out.contains("initialised install"), "{out}");

    for dir in [
        "uploads/originals",
        "uploads/variants",
        "uploads/.incoming",
        "releases",
        "cache/cwasm",
        "cache/crates",
        "cache/target",
        "secrets",
        "backups",
        "site/.git",
        "site/themes/default/theme.toml",
        "site/site.toml",
    ] {
        assert!(s.data.join(dir).exists(), "{dir} missing");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(s.data.join("secrets"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    assert_eq!(commit_count(&s.data.join("site")), 1);

    let id = s.db_install_id().await;
    assert_eq!(s.marker("uploads/.install_id"), id);
    assert_eq!(s.marker("site/.git/cms-install-id"), id);

    // Re-running is a no-op, and later commands accept the install.
    let again = ok(&s.cms(&["init"]));
    assert!(again.contains("already initialised"), "{again}");
    assert_eq!(commit_count(&s.data.join("site")), 1);
    ok(&s.cms(&["migrate"]));
}

#[tokio::test]
async fn an_empty_database_next_to_existing_data_refuses() {
    let s = Site::new("emptydb").await;
    ok(&s.cms(&["init"]));
    // The `down -v` accident: the database comes back empty, the data root doesn't.
    fresh_db(&s.db).await;
    let err = refused(&s.cms(&["migrate"]));
    assert!(err.contains("the database is empty"), "{err}");
    // Nothing was initialised on top: still no install row, site untouched.
    let mut conn = PgConnection::connect(&db_url(&s.db)).await.unwrap();
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM settings WHERE key = 'install'")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    assert_eq!(commit_count(&s.data.join("site")), 1);
}

#[tokio::test]
async fn mismatched_install_ids_refuse() {
    let s = Site::new("mismatch").await;
    ok(&s.cms(&["init"]));
    std::fs::write(
        s.data.join("uploads/.install_id"),
        "0190a1b2-0000-7000-8000-000000000000\n",
    )
    .unwrap();
    let err = refused(&s.cms(&["migrate"]));
    assert!(err.contains("different installs"), "{err}");
}

#[tokio::test]
async fn a_recreated_uploads_directory_refuses() {
    let s = Site::new("uploads").await;
    ok(&s.cms(&["init"]));
    std::fs::remove_dir_all(s.data.join("uploads")).unwrap();
    let err = refused(&s.cms(&["migrate"]));
    assert!(err.contains("uploads directory is empty"), "{err}");
}

#[tokio::test]
async fn a_clean_root_initialises_without_init() {
    // `cms migrate` on an empty root and database records an install too, so the
    // first `serve` is protected even if `cms init` was never run.
    let s = Site::new("clean").await;
    ok(&s.cms(&["migrate"]));
    let id = s.db_install_id().await;
    assert_eq!(s.marker("uploads/.install_id"), id);
    assert!(!s.data.join("site").exists());
    // `cms init` later joins the site repo to the same install.
    ok(&s.cms(&["init"]));
    assert_eq!(s.marker("site/.git/cms-install-id"), id);
}

#[tokio::test]
async fn require_mount_refuses_a_plain_directory() {
    let s = Site::new("mount").await;
    let out = s.cms_env(&["migrate"], &[("CMS_REQUIRE_MOUNT", "1")]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("is not a mount point"), "{err}");
}

#[tokio::test]
async fn healthcheck_fails_without_a_server() {
    let s = Site::new("health").await;
    let out = s.cms(&["healthcheck", "--addr", "127.0.0.1:1"]);
    assert!(!out.status.success());
}

#[tokio::test]
async fn init_into_an_empty_site_directory() {
    // compose's data-root service creates an empty site/ before `cms init` runs.
    let s = Site::new("emptysite").await;
    std::fs::create_dir_all(s.data.join("site")).unwrap();
    ok(&s.cms(&["migrate"]));
    assert!(
        !s.data.join("site/.git").exists(),
        "nothing written into the empty site dir"
    );
    ok(&s.cms(&["init"]));
    assert_eq!(commit_count(&s.data.join("site")), 1);
    assert_eq!(
        s.marker("site/.git/cms-install-id"),
        s.db_install_id().await
    );
}

#[tokio::test]
async fn an_install_from_before_the_interlock_is_adopted() {
    // Content-slice installs had data but no markers.
    let s = Site::new("adopt").await;
    ok(&s.cms(&["migrate"]));
    ok(&s.cms(&[
        "user",
        "create",
        "--email",
        "a@example.com",
        "--password",
        "pw-123456789",
    ]));
    let mut conn = PgConnection::connect(&db_url(&s.db)).await.unwrap();
    sqlx::query("DELETE FROM settings WHERE key = 'install'")
        .execute(&mut conn)
        .await
        .unwrap();
    std::fs::remove_file(s.data.join("uploads/.install_id")).unwrap();
    ok(&s.cms(&["migrate"]));
    let id = s.db_install_id().await;
    assert_eq!(s.marker("uploads/.install_id"), id);
}
