//! Operator commands through the real binary (and the host script):
//!
//! - the CI restore drill (E10-11, DoD 1.11): seed, back up, verify, corrupt a
//!   copy (verify fails), destroy the data root and database, restore from an
//!   off-host copy, and check content, files, history and the install ID;
//! - `deploy/wordrust rebuild|upgrade` take a pre-flight backup first and stop
//!   when the dump fails (E09d-06);
//! - `cms reset` needs the site's name and leaves a final backup (E09d-08);
//! - `cms upgrade --postgres` from an older major (E09d-07), when an older
//!   PostgreSQL is installed (`CMS_TEST_PG_OLD_BIN`, or Homebrew's
//!   `postgresql@<major-1>`), else skipped.
//!
//! Databases: `wordrust_ops_cli_*` on `CMS_TEST_DATABASE_URL`'s server (else
//! the local socket), dropped at the end.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use sha2::{Digest, Sha256};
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

async fn sql(url: &str, statements: &[String]) {
    let mut conn = PgConnection::connect(url).await.expect("connect");
    for s in statements {
        sqlx::raw_sql(sqlx::AssertSqlSafe(s.clone()))
            .execute(&mut conn)
            .await
            .unwrap_or_else(|e| panic!("{s}: {e}"));
    }
}

async fn fresh_db(name: &str) -> String {
    sql(
        server_url().as_str(),
        &[
            format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"),
            format!("CREATE DATABASE {name}"),
        ],
    )
    .await;
    db_url(name)
}

async fn drop_db(name: &str) {
    sql(
        server_url().as_str(),
        &[format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)")],
    )
    .await;
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn cms(url: &str, data: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    cms_stdin(url, data, args, env, None)
}

fn cms_stdin(
    url: &str,
    data: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    stdin: Option<&str>,
) -> Output {
    let root = repo();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cms"));
    cmd.args(args)
        .current_dir(&root)
        .env("CMS_DATABASE_URL", url)
        .env("CMS_DATA_DIR", data)
        .env("CMS_SCHEMAS_DIR", root.join("schemas"))
        .env("CMS_THEMES_DIR", root.join("themes"))
        .env("CMS_SITE_TEMPLATE_DIR", root.join("templates/site"))
        .env("RUST_LOG", "error")
        .env_remove("CMS_REQUIRE_MOUNT")
        .env_remove("CMS_CONFIG")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("run cms");
    if let Some(input) = stdin {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    child.wait_with_output().unwrap()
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

fn failed(out: &Output) -> String {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.status.success(), "cms should have failed:\n{text}");
    text
}

/// A site with content and media: `cms init`, an admin, and the WordPress
/// fixture imported (posts, pages, terms, uploads).
fn seed(url: &str, data: &Path) {
    let root = repo();
    ok(&cms(url, data, &["init"], &[]));
    ok(&cms(
        url,
        data,
        &[
            "user",
            "create",
            "--email",
            "admin@example.com",
            "--password",
            "a-long-admin-password-1",
        ],
        &[],
    ));
    let wxr = root.join("fixtures/wp/basic-site.xml");
    let uploads = root.join("fixtures/wp/uploads");
    ok(&cms(
        url,
        data,
        &[
            "import",
            "wxr",
            wxr.to_str().unwrap(),
            "--uploads",
            uploads.to_str().unwrap(),
        ],
        &[],
    ));
}

/// Count and md5 of every table (the drill's "content is identical").
async fn sums(url: &str) -> BTreeMap<String, (i64, String)> {
    let mut conn = PgConnection::connect(url).await.unwrap();
    cms_core::ops::pg::checksums(&mut conn).await.unwrap()
}

fn hashes(dir: &Path) -> BTreeMap<String, String> {
    cms_core::ops::snapshot::walk(dir)
        .unwrap()
        .into_iter()
        .map(|rel| {
            let bytes = std::fs::read(dir.join(&rel)).unwrap();
            (rel, hex::encode(Sha256::digest(&bytes)))
        })
        .collect()
}

fn refs(site: &Path) -> BTreeMap<String, String> {
    let repo = git2::Repository::open(site).unwrap();
    repo.references()
        .unwrap()
        .flatten()
        .filter_map(|r| Some((r.name().ok()?.to_string(), r.target()?.to_string())))
        .collect()
}

fn copy_tree(from: &Path, to: &Path) {
    for rel in cms_core::ops::snapshot::walk(from).unwrap() {
        let dest = to.join(&rel);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::copy(from.join(&rel), dest).unwrap();
    }
}

/// E10-11 / DoD 1.11: the CI restore drill.
#[tokio::test]
async fn restore_drill() {
    let tmp = tempfile::tempdir().unwrap();
    let url = fresh_db("wordrust_ops_cli_drill").await;
    let data = tmp.path().join("data");
    seed(&url, &data);
    let before = sums(&url).await;
    assert!(before["obj_core_article"].0 > 0 && before["media"].0 > 0);
    let originals = hashes(&data.join("uploads/originals"));
    assert!(!originals.is_empty());
    let site_refs = refs(&data.join("site"));
    let install = std::fs::read_to_string(data.join("uploads/.install_id")).unwrap();

    // Back up, verify.
    ok(&cms(&url, &data, &["backup", "create"], &[]));
    let list = ok(&cms(&url, &data, &["backup", "list"], &[]));
    let id = list
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_string();
    let verify = ok(&cms(&url, &data, &["backup", "verify", &id], &[]));
    assert!(verify.contains("counts match"), "{verify}");

    // "Off-host": copy the backup and the store out of the data root.
    let offhost = tmp.path().join("offhost");
    copy_tree(&data.join("backups").join(&id), &offhost.join(&id));
    copy_tree(&data.join("backups/store"), &offhost.join("store"));

    // A corrupted copy fails verification.
    let corrupt = tmp.path().join("corrupt");
    copy_tree(&offhost, &corrupt);
    let blob = cms_core::ops::snapshot::walk(&corrupt.join("store/uploads/originals"))
        .unwrap()
        .remove(0);
    std::fs::write(
        corrupt.join("store/uploads/originals").join(blob),
        b"bit rot",
    )
    .unwrap();
    let out = cms(
        &url,
        &data,
        &["backup", "verify", corrupt.join(&id).to_str().unwrap()],
        &[],
    );
    assert!(failed(&out).contains("FAIL"));

    // Disaster: the data root and the database are gone.
    std::fs::remove_dir_all(&data).unwrap();
    drop_db("wordrust_ops_cli_drill").await;
    let url = fresh_db("wordrust_ops_cli_drill").await;

    // Restore from the off-host copy into the empty root.
    let out = ok(&cms(
        &url,
        &data,
        &["backup", "restore", offhost.join(&id).to_str().unwrap()],
        &[],
    ));
    assert!(out.contains("(same site)"), "{out}");
    // The interlock passes, and everything is as it was.
    ok(&cms(&url, &data, &["migrate"], &[]));
    let after = sums(&url).await;
    for (table, s) in &before {
        if table == "audit_log" {
            assert_eq!(after[table].0, s.0 + 1, "plus the restore's own entry");
        } else if table == "settings" {
            // The install row is rewritten (same ID, new timestamp).
            assert_eq!(after[table].0, s.0);
        } else {
            assert_eq!(&after[table], s, "{table}");
        }
    }
    assert_eq!(hashes(&data.join("uploads/originals")), originals);
    assert_eq!(refs(&data.join("site")), site_refs);
    assert_eq!(
        std::fs::read_to_string(data.join("uploads/.install_id")).unwrap(),
        install
    );
    drop_db("wordrust_ops_cli_drill").await;
}

/// A stand-in for `docker compose` that logs its arguments and runs
/// `run --rm [--profile x] <svc> <args…>` as the local cms binary.
fn fake_compose(dir: &Path, log: &Path) -> PathBuf {
    let path = dir.join("compose");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{log}'\nif [ \"$1\" = run ]; then shift 3; exec '{cms}' \"$@\"; fi\nexit 0\n",
            log = log.display(),
            cms = env!("CARGO_BIN_EXE_cms"),
        ),
    )
    .unwrap();
    make_executable(&path);
    path
}

fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn wordrust(url: &str, data: &Path, compose: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let root = repo();
    let mut cmd = Command::new(root.join("deploy/wordrust"));
    cmd.args(args)
        .current_dir(&root)
        .env("COMPOSE", compose)
        .env("CMS_DATABASE_URL", url)
        .env("CMS_DATA_DIR", data)
        .env("CMS_SCHEMAS_DIR", root.join("schemas"))
        .env("CMS_THEMES_DIR", root.join("themes"))
        .env("RUST_LOG", "error")
        .env_remove("CMS_REQUIRE_MOUNT")
        .env_remove("CMS_CONFIG");
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

/// E09d-06.
#[tokio::test]
async fn rebuild_and_upgrade_take_a_preflight_backup_first() {
    let tmp = tempfile::tempdir().unwrap();
    let url = fresh_db("wordrust_ops_cli_preflight").await;
    let data = tmp.path().join("data");
    ok(&cms(&url, &data, &["init"], &[]));
    let log = tmp.path().join("compose.log");
    let compose = fake_compose(tmp.path(), &log);

    ok(&wordrust(&url, &data, &compose, &["rebuild"], &[]));
    let calls = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(
        lines,
        [
            "run --rm cms backup create --kind preflight --reason rebuild",
            "build --no-cache",
            "up -d --force-recreate"
        ]
    );
    let root = cms_core::data_root::DataRoot::new(&data);
    let backups = cms_core::ops::backup::list(&root).unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].1.kind, "preflight");
    assert_eq!(backups[0].1.reason.as_deref(), Some("rebuild"));
    assert!(
        backups[0]
            .0
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("20")
    );

    // A backup that can't be written (the store is in the way): the upgrade
    // stops before pulling anything. (A dump failing part-way is covered in
    // cms-core's tests/ops.rs.)
    let store = data.join("backups/store");
    std::fs::rename(&store, data.join("backups/store-away")).unwrap();
    std::fs::write(&store, b"not a directory").unwrap();
    std::fs::remove_file(&log).unwrap();
    let out = wordrust(&url, &data, &compose, &["upgrade"], &[]);
    std::fs::remove_file(&store).unwrap();
    std::fs::rename(data.join("backups/store-away"), &store).unwrap();
    let text = failed(&out);
    assert!(text.contains("store"), "{text}");
    assert!(text.contains("nothing was changed"), "{text}");
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(
        !calls.contains("pull") && !calls.contains("up -d"),
        "{calls}"
    );
    assert_eq!(cms_core::ops::backup::list(&root).unwrap().len(), 1);
    drop_db("wordrust_ops_cli_preflight").await;
}

/// E09d-08.
#[tokio::test]
async fn reset_needs_the_site_name_and_keeps_a_final_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let url = fresh_db("wordrust_ops_cli_reset").await;
    let data = tmp.path().join("data");
    seed(&url, &data);
    let before = sums(&url).await;

    // A wrong name (typed, or passed) aborts with nothing changed.
    let out = cms_stdin(&url, &data, &["reset"], &[], Some("Not the site\n"));
    let text = failed(&out);
    assert!(text.contains("Type the site's name"), "{text}");
    assert!(text.contains("nothing was changed"), "{text}");
    failed(&cms(&url, &data, &["reset", "--confirm", "nope"], &[]));
    assert_eq!(sums(&url).await, before);
    let root = cms_core::data_root::DataRoot::new(&data);
    assert!(cms_core::ops::backup::list(&root).unwrap().is_empty());

    // The site's title (the WXR import set it) proceeds.
    let mut conn = PgConnection::connect(&url).await.unwrap();
    let title: String =
        sqlx::query_scalar("SELECT value #>> '{}' FROM settings WHERE key = 'site.title'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    let out = ok(&cms_stdin(
        &url,
        &data,
        &["reset"],
        &[],
        Some(&format!("{title}\n")),
    ));
    assert!(out.contains("Final backup"), "{out}");
    let backups = cms_core::ops::backup::list(&root).unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].1.kind, "reset");
    assert!(
        cms_core::ops::snapshot::walk(&data.join("uploads/originals"))
            .unwrap()
            .is_empty()
    );
    assert!(!data.join("site/.git").exists());

    // A fresh start works; restoring the final backup needs the stores empty,
    // so it goes first.
    let out = ok(&cms(
        &url,
        &data,
        &["backup", "restore", backups[0].0.to_str().unwrap()],
        &[],
    ));
    assert!(out.contains("(same site)"), "{out}");
    ok(&cms(&url, &data, &["migrate"], &[]));
    assert_eq!(
        sums(&url).await["obj_core_article"],
        before["obj_core_article"]
    );
    drop_db("wordrust_ops_cli_reset").await;
}

/// A throwaway PostgreSQL cluster of an older major, stopped on drop.
struct OldCluster {
    bin: PathBuf,
    dir: PathBuf,
    url: String,
}

impl Drop for OldCluster {
    fn drop(&mut self) {
        let _ = Command::new(self.bin.join("pg_ctl"))
            .args(["-D", self.dir.to_str().unwrap(), "-m", "immediate", "stop"])
            .output();
    }
}

fn old_cluster(tmp: &Path, new_major: u32) -> Option<OldCluster> {
    let candidates: Vec<PathBuf> = match std::env::var("CMS_TEST_PG_OLD_BIN") {
        Ok(d) => vec![d.into()],
        Err(_) => (new_major.saturating_sub(3)..new_major)
            .rev()
            .flat_map(|m| {
                [
                    format!("/opt/homebrew/opt/postgresql@{m}/bin"),
                    format!("/usr/lib/postgresql/{m}/bin"),
                ]
            })
            .map(PathBuf::from)
            .collect(),
    };
    let bin = candidates
        .into_iter()
        .find(|d| d.join("initdb").is_file())?;
    let dir = tmp.join("pgold");
    let sock = tmp.join("sock");
    std::fs::create_dir_all(&sock).unwrap();
    let user = std::env::var("USER").unwrap_or_else(|_| "postgres".into());
    let out = Command::new(bin.join("initdb"))
        .args([
            "-D",
            dir.to_str().unwrap(),
            "-U",
            &user,
            "--auth=trust",
            "-E",
            "UTF8",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let port = 55000 + (std::process::id() % 1000) as u16;
    let opts = format!("-p {port} -k {} -c listen_addresses=", sock.display());
    let out = Command::new(bin.join("pg_ctl"))
        .args(["-D", dir.to_str().unwrap(), "-o", &opts, "-l"])
        .arg(tmp.join("pgold.log"))
        .args(["-w", "start"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = Command::new(bin.join("createdb"))
        .args([
            "-h",
            sock.to_str().unwrap(),
            "-p",
            &port.to_string(),
            "-U",
            &user,
            "wordrust",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(OldCluster {
        bin,
        dir,
        url: format!(
            "postgres://{user}@localhost/wordrust?host={}&port={port}",
            sock.display()
        ),
    })
}

/// E09d-07: an older major → the test server's major, verified.
#[tokio::test]
async fn postgres_major_upgrade_copies_and_verifies() {
    let mut conn = PgConnection::connect(server_url().as_str()).await.unwrap();
    let new_major = cms_core::ops::pg::server_major(&mut conn).await.unwrap();
    conn.close().await.unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let Some(old) = old_cluster(tmp.path(), new_major) else {
        // The nightly CI job sets this, so a missing old major fails there.
        assert!(
            std::env::var("CMS_TEST_REQUIRE_PG_OLD").is_err(),
            "no older PostgreSQL found (CMS_TEST_PG_OLD_BIN)"
        );
        eprintln!("skipping: no older PostgreSQL to upgrade from (set CMS_TEST_PG_OLD_BIN)");
        return;
    };
    let data = tmp.path().join("data");
    seed(&old.url, &data);
    let mut c = PgConnection::connect(&old.url).await.unwrap();
    let old_major = cms_core::ops::pg::server_major(&mut c).await.unwrap();
    c.close().await.unwrap();
    assert!(old_major < new_major);
    let before = sums(&old.url).await;

    let target = fresh_db("wordrust_ops_cli_pgnew").await;
    let out = ok(&cms(
        &old.url,
        &data,
        &["upgrade", "--postgres", "--target", &target],
        &[],
    ));
    assert!(out.contains("counts and checksums match"), "{out}");
    assert!(
        out.contains(&format!("{old_major} -> {new_major}")),
        "{out}"
    );
    assert_eq!(sums(&target).await, before);
    // Now populated, the target is refused.
    let again = cms(
        &old.url,
        &data,
        &["upgrade", "--postgres", "--target", &target],
        &[],
    );
    assert!(failed(&again).contains("isn't empty"));
    // The data root works against the new server: same install, interlock passes.
    ok(&cms(&target, &data, &["migrate"], &[]));
    // Without --postgres, `cms upgrade` points at the host script.
    assert!(failed(&cms(&old.url, &data, &["upgrade"], &[])).contains("deploy/wordrust upgrade"));
    drop(old);
    drop_db("wordrust_ops_cli_pgnew").await;
}
