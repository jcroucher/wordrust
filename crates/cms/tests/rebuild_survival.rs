//! E09d-09, the process-level layer of the rebuild-survival e2e
//! (`docs/ops/persistence.md` §8). The compose layer (`scripts/rebuild-survival.sh`)
//! proves the same properties across `docker compose build --no-cache`,
//! `--force-recreate`, `down` and `down -v`; this test runs anywhere with
//! Postgres and a Rust toolchain, with no Docker.
//!
//! It runs the real `cms serve` and `builder serve` binaries on one data root:
//!
//! 1. `cms init`, the example events module committed to the site repo (as the
//!    owner would), an admin.
//! 2. Content and media over HTTP; the sha256 of every original.
//! 3. An AI change (recorded LLM, `fixtures/llm/event-change.jsonl`; never a
//!    provider) planned, approved, checked, approved with step-up and deployed.
//! 5. A draft: a draft post in the database, and a visual-editor draft saved
//!    through the editor API, which the builder commits to `drafts/<user>`
//!    in the site repo (E16a-08, DoD 6.4).
//! 4. A second change request, killed while its checks gate runs.
//!
//! Then both processes are killed (SIGKILL) and started fresh, and stopped
//! (SIGTERM) and started again. After each restart: content rows, upload bytes,
//! git refs and history, the active release (and that it still serves), the
//! draft, and the in-flight change request (`interrupted`) are checked. The
//! interrupted change request then resumes to `ready` in the same worktree.
//! Finally the database is dropped and recreated (a lost DB volume) next to the
//! populated data root, and `cms serve` and `cms init` must refuse.
//!
//! Each check prints a `PASS [...]` line; a failure panics with `FAIL [...]` and
//! the tail of both processes' logs.
//!
//! Database: `CMS_TEST_DATABASE_URL` (any database on the server), else the
//! local socket as `$USER`, like `tests/init.rs`. It builds `builder` and
//! `test-host` (a no-op after `cargo test --workspace`) and compiles the events
//! module several times in the unsandboxed local backend, so it takes minutes.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::postgres::{PgConnection, PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection};

const PASSWORD: &str = "correct horse battery";
const ADMIN: &str = "admin@example.com";
/// The two requests recorded in the fixture (`crates/builder/tests/agent.rs`).
const CR1_MESSAGE: &str = "When someone RSVPs to an event, tell them how many places are left.";
const CR2_MESSAGE: &str = "Add an online link to events, for events that also stream online.";
/// Tables whose rows are content (plus every `obj_*` table).
const CONTENT_TABLES: &[&str] = &[
    "theme_drafts",
    "media",
    "revisions",
    "routes",
    "taxonomies",
    "terms",
    "term_assignments",
];

// ---- Postgres (same conventions as tests/init.rs) ---------------------------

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

/// Drops database `name` and, unless `drop_only`, creates it empty.
async fn reset_db(name: &str, drop_only: bool) {
    let mut admin = PgConnection::connect(server_url().as_str())
        .await
        .expect("connect to Postgres");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
    )))
    .execute(&mut admin)
    .await
    .expect("drop test database");
    if !drop_only {
        sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {name}")))
            .execute(&mut admin)
            .await
            .expect("create test database");
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

// ---- Output ------------------------------------------------------------------

fn pass(label: &str, what: &str) {
    eprintln!("PASS [{label}] {what}");
}

// ---- Binaries and processes --------------------------------------------------

struct Bins {
    cms: PathBuf,
    builder: PathBuf,
    test_host: PathBuf,
}

/// `cms` is this package's binary; `builder` and `test-host` are built here
/// (a no-op when `cargo test --workspace` already built them).
fn bins() -> Bins {
    let cms = PathBuf::from(env!("CARGO_BIN_EXE_cms"));
    let dir = cms.parent().unwrap().to_path_buf();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut build = Command::new(cargo);
    build
        .args(["build", "-q", "-p", "builder", "-p", "test-host"])
        .current_dir(repo());
    if dir.file_name().is_some_and(|n| n == "release") {
        build.arg("--release");
    }
    assert!(
        build.status().expect("run cargo build").success(),
        "building builder and test-host failed"
    );
    Bins {
        cms,
        builder: dir.join("builder"),
        test_host: dir.join("test-host"),
    }
}

/// A background process in its own process group, logging to a file.
struct Proc {
    name: &'static str,
    child: Child,
    log: PathBuf,
}

impl Proc {
    fn spawn(name: &'static str, mut cmd: Command, log: &Path) -> Self {
        let out = OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .unwrap();
        cmd.stdin(Stdio::null())
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .process_group(0);
        let child = cmd
            .spawn()
            .unwrap_or_else(|e| panic!("starting {name}: {e}"));
        Self {
            name,
            child,
            log: log.to_path_buf(),
        }
    }

    fn alive(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    /// Sends `signal` to the process group and waits for the process to exit
    /// (SIGKILL after 30 s).
    fn stop(&mut self, signal: i32) {
        let pgid = self.child.id() as i32;
        // SAFETY: killpg only sends a signal to the group this test started.
        unsafe { libc::killpg(pgid, signal) };
        let started = Instant::now();
        while self.alive() {
            if started.elapsed() > Duration::from_secs(30) {
                unsafe { libc::killpg(pgid, libc::SIGKILL) };
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn tail(&self) -> String {
        let text = std::fs::read_to_string(&self.log).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let from = lines.len().saturating_sub(60);
        format!(
            "---- {} ({}) last lines ----\n{}",
            self.name,
            self.log.display(),
            lines[from..].join("\n")
        )
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        if self.alive() {
            self.stop(libc::SIGKILL);
        }
    }
}

struct Stack {
    cms: Proc,
    builder: Proc,
}

impl Stack {
    fn stop(&mut self, signal: i32) {
        self.builder.stop(signal);
        self.cms.stop(signal);
    }

    fn logs(&self) -> String {
        format!("{}\n{}", self.cms.tail(), self.builder.tail())
    }
}

// ---- The site under test -------------------------------------------------------

struct Site {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    logs: PathBuf,
    sdk: PathBuf,
    db: String,
    preview_db: String,
    port: u16,
    bins: Bins,
}

impl Site {
    async fn new(name: &str) -> Self {
        let db = format!("wordrust_cms_test_{name}");
        let preview_db = format!("wordrust_cms_test_{name}_preview");
        reset_db(&db, false).await;
        reset_db(&preview_db, false).await;
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let logs = tmp.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        // The pinned SDK bundle as the builder image ships it (/opt/wordrust/sdk).
        let sdk = tmp.path().join("sdk");
        std::fs::create_dir_all(&sdk).unwrap();
        let root = repo();
        std::fs::copy(root.join("crates/cms-sdk/SDK.md"), sdk.join("SDK.md")).unwrap();
        std::fs::copy(root.join("wit/guest.wit"), sdk.join("guest.wit")).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        Self {
            _tmp: tmp,
            data,
            logs,
            sdk,
            db,
            preview_db,
            port,
            bins: bins(),
        }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn site(&self) -> PathBuf {
        self.data.join("site")
    }

    /// The environment both services share: one data root, one database.
    fn command(&self, bin: &Path) -> Command {
        let root = repo();
        let mut cmd = Command::new(bin);
        cmd.current_dir(&root)
            .env("CMS_DATABASE_URL", db_url(&self.db))
            .env("CMS_PREVIEW_DATABASE_URL", db_url(&self.preview_db))
            .env("CMS_DATA_DIR", &self.data)
            .env("CMS_SCHEMAS_DIR", root.join("schemas"))
            .env("RUST_LOG", "info,sqlx=warn")
            .env_remove("CMS_REQUIRE_MOUNT")
            .env_remove("CMS_CONFIG");
        cmd
    }

    fn cms_command(&self, args: &[&str]) -> Command {
        let root = repo();
        let mut cmd = self.command(&self.bins.cms);
        cmd.args(args)
            .env("CMS_BIND", format!("127.0.0.1:{}", self.port))
            .env("CMS_BASE_URL", self.base())
            .env("CMS_THEMES_DIR", root.join("themes"))
            .env("CMS_SITE_TEMPLATE_DIR", root.join("templates/site"))
            .env("CMS_ADMIN_DIR", root.join("target/no-admin-in-tests"));
        cmd
    }

    fn cms(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut cmd = self.cms_command(args);
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.output().expect("run cms")
    }

    /// `builder serve` with the recorded LLM and the local (unsandboxed)
    /// backend, which is what native dev runs use.
    fn builder_command(&self) -> Command {
        let root = repo();
        let mut cmd = self.command(&self.bins.builder);
        cmd.arg("serve")
            .env("BUILDER_SANDBOX", "local-unsafe-dev")
            // Jobs run outside the repo, where rustup wouldn't see
            // rust-toolchain.toml and would pick a toolchain without the SDK's
            // minimum Rust version or the wasm32-wasip2 target.
            .env("RUSTUP_TOOLCHAIN", pinned_toolchain(&root))
            .env("BUILDER_SANDBOX_SDK_PATH", root.join("crates/cms-sdk"))
            .env("BUILDER_ALLOW_UNSAFE_LOCAL", "1")
            .env("BUILDER_TEST_HOST", &self.bins.test_host)
            .env("BUILDER_CARGO_DENY", "0")
            // Survival, not speed: a shared CI runner's jitter could fail the
            // fixture's change on the perf budget (tested in builder's
            // perf_budget.rs).
            .env("BUILDER_PERF_BUDGET", "0")
            .env("BUILDER_SDK_DOCS", &self.sdk)
            .env("CMS_LLM_PROVIDER", "fixture")
            .env(
                "CMS_LLM_FIXTURE",
                root.join("fixtures/llm/event-change.jsonl"),
            )
            .env_remove("CMS_LLM_FIXTURE_MODE")
            .env_remove("CMS_LLM_MODEL")
            .env_remove("CMS_LLM_BASE_URL")
            .env_remove("CMS_LLM_API_KEY")
            .env_remove("CMS_LLM_API_KEY_FILE");
        cmd
    }

    async fn start(&self) -> Stack {
        let mut cms = Proc::spawn(
            "cms serve",
            self.cms_command(&["serve"]),
            &self.logs.join("cms.log"),
        );
        let builder = Proc::spawn(
            "builder serve",
            self.builder_command(),
            &self.logs.join("builder.log"),
        );
        let http = reqwest::Client::new();
        let started = Instant::now();
        loop {
            if let Ok(res) = http.get(format!("{}/healthz", self.base())).send().await
                && res.status().is_success()
            {
                break;
            }
            assert!(cms.alive(), "FAIL cms exited on start\n{}", cms.tail());
            assert!(
                started.elapsed() < Duration::from_secs(120),
                "FAIL cms isn't healthy after 120 s\n{}",
                cms.tail()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Stack { cms, builder }
    }

    async fn pool(&self) -> PgPool {
        PgPoolOptions::new()
            .max_connections(2)
            .connect(&db_url(&self.db))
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
    assert!(out.status.success(), "FAIL cms failed:\n{text}");
    text
}

fn copy_tree(from: &Path, to: &Path) {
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

fn signature(name: &str, email: &str) -> git2::Signature<'static> {
    git2::Signature::now(name, email).unwrap()
}

/// The example events module on main, committed as the owner would: the same
/// site `crates/builder/tests/common::site_with_events` makes, so the recorded
/// LLM sees the same repository.
fn add_events_module(site: &Path) {
    let root = repo();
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
    let repo = git2::Repository::open(site).unwrap();
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.update_all(["*"], None).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let sig = signature("Site Owner", "owner@example.invalid");
    repo.commit(
        Some("HEAD"),
        &sig,
        &sig,
        "Add the events module",
        &tree,
        &[&parent],
    )
    .unwrap();
}

/// A visual-editor draft saved through the editor API (E16a-04), and the
/// `drafts/<user>` commit the builder makes of it (E16a-08). Returns the
/// branch and its commit.
async fn editor_draft(api: &Api, site: &Path, stack: &Stack) -> (String, String) {
    let (status, me) = api.get("/auth/me").await;
    assert_eq!(status, 200, "FAIL /auth/me: {me}");
    let branch = format!("refs/heads/drafts/{}", me["user"]["id"].as_str().unwrap());
    let (status, saved) = api
        .send(
            reqwest::Method::PUT,
            "/editor/draft",
            Some(json!({ "files": { "overrides.json": DRAFT_OVERRIDES }, "revision": 0 })),
        )
        .await;
    assert_eq!(status, 200, "FAIL saving the editor draft: {saved}");
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let repo = git2::Repository::open(site).unwrap();
        if let Ok(c) = repo
            .find_reference(&branch)
            .and_then(|r| r.peel_to_commit())
        {
            return (branch, c.id().to_string());
        }
        assert!(
            Instant::now() < deadline,
            "FAIL the builder never committed {branch}\n{}",
            stack.logs()
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The editor draft: one style override.
const DRAFT_OVERRIDES: &str =
    r#"{"format": 1, "overrides": {"part/header": {"base": {"padding-block": "{space.5}"}}}}"#;

// ---- HTTP ------------------------------------------------------------------------

struct Api {
    http: reqwest::Client,
    base: String,
    cookie: String,
    csrf: String,
}

impl Api {
    async fn login(base: &str) -> Self {
        let http = reqwest::Client::new();
        let res = http
            .post(format!("{base}/api/v1/auth/login"))
            .header("content-type", "application/json")
            .body(json!({ "email": ADMIN, "password": PASSWORD }).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), 200, "FAIL login");
        let cookie = res
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let body: Value = serde_json::from_slice(&res.bytes().await.unwrap()).unwrap();
        Self {
            http,
            base: base.to_string(),
            cookie,
            csrf: body["csrf_token"].as_str().unwrap().to_string(),
        }
    }

    async fn send(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut req = self
            .http
            .request(method, format!("{}/api/v1{path}", self.base))
            .header("cookie", &self.cookie)
            .header("x-csrf-token", &self.csrf);
        if let Some(b) = body {
            req = req
                .header("content-type", "application/json")
                .body(b.to_string());
        }
        let res = req.send().await.unwrap();
        let status = res.status().as_u16();
        let bytes = res.bytes().await.unwrap();
        let v = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        (status, v)
    }

    async fn post(&self, path: &str, body: Option<Value>) -> (u16, Value) {
        self.send(reqwest::Method::POST, path, body).await
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        self.send(reqwest::Method::GET, path, None).await
    }

    async fn create(&self, type_id: &str, body: Value) -> Value {
        let (status, v) = self.post(&format!("/objects/{type_id}"), Some(body)).await;
        assert_eq!(status, 201, "FAIL creating {type_id}: {v}");
        v
    }

    async fn upload(&self, name: &str, bytes: &[u8]) -> Value {
        let boundary = "XSURVIVALBOUNDARYX";
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(
            format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"alt\"\r\n\r\nSurvives rebuilds\r\n--{boundary}--\r\n")
                .as_bytes(),
        );
        let res = self
            .http
            .post(format!("{}/api/v1/media", self.base))
            .header("cookie", &self.cookie)
            .header("x-csrf-token", &self.csrf)
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), 201, "FAIL uploading {name}");
        serde_json::from_slice(&res.bytes().await.unwrap()).unwrap()
    }

    /// A public GET (no session), raw bytes.
    async fn fetch(&self, path: &str) -> (u16, Vec<u8>) {
        let res = self
            .http
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .unwrap();
        let status = res.status().as_u16();
        (status, res.bytes().await.unwrap().to_vec())
    }
}

// ---- Change requests -------------------------------------------------------------

async fn cr_status(pool: &PgPool, id: &str) -> (String, Option<String>, Option<String>) {
    sqlx::query_as("SELECT status, failure, interrupted_from FROM change_requests WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn wait_status(pool: &PgPool, stack: &Stack, id: &str, want: &str, within: Duration) {
    let started = Instant::now();
    loop {
        let (status, failure, _) = cr_status(pool, id).await;
        if status == want {
            return;
        }
        assert!(
            status != "failed" && started.elapsed() < within,
            "FAIL {id} is {status} ({failure:?}), expected {want}\n{}",
            stack.logs()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn start_cr(api: &Api, pool: &PgPool, stack: &Stack, message: &str) -> String {
    let (status, cr) = api
        .post("/change-requests", Some(json!({ "message": message })))
        .await;
    assert_eq!(status, 201, "FAIL creating a change request: {cr}");
    let id = cr["id"].as_str().unwrap().to_string();
    wait_status(pool, stack, &id, "planned", Duration::from_secs(300)).await;
    let (status, body) = api
        .post(&format!("/change-requests/{id}/plan/approve"), None)
        .await;
    assert_eq!(status, 200, "FAIL approving the plan: {body}");
    id
}

// ---- Snapshots -----------------------------------------------------------------

/// Everything that must be identical across restarts.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    /// Table → md5 of its rows.
    content: BTreeMap<String, String>,
    /// Path under `uploads/originals` → sha256.
    uploads: BTreeMap<String, String>,
    /// Ref → commit.
    refs: BTreeMap<String, String>,
    /// Every commit reachable from any branch, sorted.
    commits: Vec<String>,
    /// The active release in the database.
    release: Option<String>,
}

async fn snapshot(pool: &PgPool, data: &Path) -> Snapshot {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT tablename::text FROM pg_tables
          WHERE schemaname = current_schema()
            AND (tablename LIKE 'obj\\_%' OR tablename = ANY($1))
          ORDER BY 1",
    )
    .bind(CONTENT_TABLES)
    .fetch_all(pool)
    .await
    .unwrap();
    let mut content = BTreeMap::new();
    for t in tables {
        let (count, hash): (i64, String) = sqlx::query_as(AssertSqlSafe(format!(
            "SELECT count(*), md5(coalesce(string_agg(r::text, E'\\n' ORDER BY r::text), ''))
               FROM {t} r"
        )))
        .fetch_one(pool)
        .await
        .unwrap();
        content.insert(t, format!("{count} rows, md5 {hash}"));
    }

    let originals = data.join("uploads/originals");
    let mut uploads = BTreeMap::new();
    for e in walkdir::WalkDir::new(&originals).into_iter().flatten() {
        if e.file_type().is_file() {
            let bytes = std::fs::read(e.path()).unwrap();
            let rel = e.path().strip_prefix(&originals).unwrap();
            uploads.insert(
                rel.display().to_string(),
                hex::encode(Sha256::digest(&bytes)),
            );
        }
    }

    let repo = git2::Repository::open(data.join("site")).unwrap();
    let mut refs = BTreeMap::new();
    let mut walk = repo.revwalk().unwrap();
    for r in repo.references().unwrap().flatten() {
        let name = r.name().unwrap_or_default().to_string();
        if let Ok(c) = r.peel_to_commit() {
            refs.insert(name, c.id().to_string());
            walk.push(c.id()).unwrap();
        }
    }
    let mut commits: Vec<String> = walk.flatten().map(|o| o.to_string()).collect();
    commits.sort();

    let release: Option<String> =
        sqlx::query_scalar("SELECT id::text FROM releases WHERE status = 'active'")
            .fetch_optional(pool)
            .await
            .unwrap();
    Snapshot {
        content,
        uploads,
        refs,
        commits,
        release,
    }
}

/// What the restarted processes must serve, recorded before the first restart.
struct Expect {
    before: Snapshot,
    media: Vec<(String, String)>,
    attendees_path: String,
    attendees: Value,
    draft_id: String,
    draft_branch: String,
    draft_commit: String,
    cr2: String,
    cr2_worktree: String,
}

async fn assert_intact(label: &str, site: &Site, stack: &Stack, pool: &PgPool, x: &Expect) {
    let now = snapshot(pool, &site.data).await;
    let b = &x.before;
    let logs = || stack.logs();
    assert_eq!(
        now.content, b.content,
        "FAIL [{label}] content rows changed"
    );
    pass(
        label,
        &format!("content rows identical ({} tables)", b.content.len()),
    );
    assert_eq!(
        now.uploads, b.uploads,
        "FAIL [{label}] upload bytes changed"
    );
    pass(
        label,
        &format!(
            "upload originals byte-identical ({} files)",
            b.uploads.len()
        ),
    );
    assert_eq!(now.refs, b.refs, "FAIL [{label}] git refs changed");
    assert_eq!(now.commits, b.commits, "FAIL [{label}] git history changed");
    pass(
        label,
        &format!(
            "site git HEAD {} and history ({} commits) unchanged",
            &b.refs["refs/heads/main"][..12],
            b.commits.len()
        ),
    );
    assert_eq!(
        now.release, b.release,
        "FAIL [{label}] release pointer changed"
    );

    let api = Api::login(&site.base()).await;
    let (status, releases) = api.get("/releases").await;
    assert_eq!(status, 200, "FAIL [{label}] {releases}");
    assert_eq!(
        releases["active_id"].as_str(),
        b.release.as_deref(),
        "FAIL [{label}] the serving process didn't load the active release\n{}",
        logs()
    );
    let (status, attendees) = api.get(&x.attendees_path).await;
    assert_eq!(
        (status, &attendees),
        (200, &x.attendees),
        "FAIL [{label}] the release's module doesn't serve the same answer\n{}",
        logs()
    );
    pass(
        label,
        "active release pointer unchanged, loaded and serving its module",
    );

    for (path, sha) in &x.media {
        let (status, bytes) = api.fetch(path).await;
        assert_eq!(status, 200, "FAIL [{label}] {path}");
        assert_eq!(
            &hex::encode(Sha256::digest(&bytes)),
            sha,
            "FAIL [{label}] {path} serves different bytes"
        );
    }
    pass(label, "media served byte-identical over HTTP");

    let (status, draft) = api
        .get(&format!("/objects/core.article/{}", x.draft_id))
        .await;
    assert_eq!(
        status, 200,
        "FAIL [{label}] the draft post is gone: {draft}"
    );
    assert_eq!(draft["status"], "draft", "FAIL [{label}] {draft}");
    assert_eq!(
        now.refs.get(&x.draft_branch),
        Some(&x.draft_commit),
        "FAIL [{label}] the {} commit is gone",
        x.draft_branch
    );
    let (status, editor) = api.get("/editor").await;
    assert_eq!(status, 200, "FAIL [{label}] the editor: {editor}");
    assert_eq!(
        editor["draft"]["files"]["overrides.json"], DRAFT_OVERRIDES,
        "FAIL [{label}] the editor draft is gone: {editor}"
    );
    pass(
        label,
        "draft post, editor draft and its drafts/<user> commit present",
    );

    let (status, _, from) = cr_status(pool, &x.cr2).await;
    assert_eq!(
        status,
        "interrupted",
        "FAIL [{label}] the in-flight change request is {status}\n{}",
        logs()
    );
    assert!(
        from.as_deref()
            .is_some_and(|f| f == "checks" || f == "implementing"),
        "FAIL [{label}] interrupted from {from:?}"
    );
    assert!(
        Path::new(&x.cr2_worktree).join(".git").exists(),
        "FAIL [{label}] the in-flight worktree is gone"
    );
    pass(
        label,
        &format!(
            "in-flight change request interrupted (from {}), worktree kept",
            from.unwrap()
        ),
    );
}

/// Waits until the builder's start-up recovery marked `cr` interrupted.
async fn wait_recovered(pool: &PgPool, stack: &Stack, cr: &str) {
    wait_status(pool, stack, cr, "interrupted", Duration::from_secs(120)).await;
}

// ---- The test --------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_site_survives_killed_and_restarted_processes() {
    let site = Site::new("rebuild_survival").await;

    // 1. Install.
    ok(&site.cms(&["init"], &[]));
    add_events_module(&site.site());
    ok(&site.cms(
        &[
            "user", "create", "--email", ADMIN, "--name", "Admin", "--role", "admin",
        ],
        &[("CMS_USER_PASSWORD", PASSWORD)],
    ));
    let mut stack = site.start().await;
    let pool = site.pool().await;
    let api = Api::login(&site.base()).await;
    pass("setup", "installed: cms init, events module on main, admin");

    // 2. Content and media.
    api.create(
        "core.article",
        json!({ "title": "Survives rebuilds", "status": "published", "excerpt": "Published before the restart." }),
    )
    .await;
    api.create(
        "core.page",
        json!({ "title": "About", "status": "published" }),
    )
    .await;
    let png: Vec<u8> = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
    .to_vec();
    let mut pdf = b"%PDF-1.4\n".to_vec();
    pdf.extend((0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8));
    pdf.extend_from_slice(b"\n%%EOF\n");
    let mut media = Vec::new();
    for (name, bytes) in [("photo.png", &png), ("brochure.pdf", &pdf)] {
        let m = api.upload(name, bytes).await;
        // The stored file's sha256: images are re-encoded on upload (E05-02).
        let stored = m["sha256"].as_str().unwrap().to_string();
        if name.ends_with(".pdf") {
            assert_eq!(
                stored,
                hex::encode(Sha256::digest(bytes)),
                "PDFs are stored as uploaded"
            );
        }
        media.push((m["path"].as_str().unwrap().to_string(), stored));
    }
    pass("setup", "content created, 2 files uploaded");

    // 3. An AI change, deployed: approved over HTTP with step-up.
    let cr1 = start_cr(&api, &pool, &stack, CR1_MESSAGE).await;
    wait_status(&pool, &stack, &cr1, "ready", Duration::from_secs(1800)).await;
    let (status, body) = api
        .post("/auth/step-up", Some(json!({ "password": PASSWORD })))
        .await;
    assert_eq!(status, 200, "FAIL step-up: {body}");
    let (status, body) = api
        .post(&format!("/change-requests/{cr1}/approve-deploy"), None)
        .await;
    assert_eq!(status, 202, "FAIL approve-deploy: {body}");
    wait_status(&pool, &stack, &cr1, "released", Duration::from_secs(600)).await;
    let event = api
        .create(
            "events.event",
            json!({ "title": "Rust meetup", "starts_at": "2027-03-01T18:00:00Z", "status": "published", "capacity": 3 }),
        )
        .await;
    let attendees_path = format!(
        "/queries/events.attendees@1?event_id={}",
        event["id"].as_str().unwrap()
    );
    let (status, attendees) = api.get(&attendees_path).await;
    assert_eq!(status, 200, "FAIL the deployed module: {attendees}");
    pass("setup", &format!("AI change {cr1} released and serving"));

    // 5. A draft.
    let draft = api
        .create(
            "core.article",
            json!({ "title": "Unpublished draft", "status": "draft" }),
        )
        .await;
    let draft_id = draft["id"].as_str().unwrap().to_string();
    let (draft_branch, draft_commit) = editor_draft(&api, &site.site(), &stack).await;
    pass(
        "setup",
        &format!("draft post, editor draft and {draft_branch} saved"),
    );

    // 4. A second change request, killed mid-flight: while its gate runs.
    let cr2 = start_cr(&api, &pool, &stack, CR2_MESSAGE).await;
    wait_status(&pool, &stack, &cr2, "checks", Duration::from_secs(600)).await;
    stack.stop(libc::SIGKILL);
    let (status, _, _) = cr_status(&pool, &cr2).await;
    assert_eq!(status, "checks", "FAIL the kill came too late");
    let run: String =
        sqlx::query_scalar("SELECT state FROM agent_runs WHERE change_request_id = $1")
            .bind(&cr2)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(run, "running");
    let cr2_worktree: String =
        sqlx::query_scalar("SELECT path FROM builder_worktrees WHERE change_request = $1")
            .bind(&cr2)
            .fetch_one(&pool)
            .await
            .unwrap();
    pass(
        "setup",
        &format!("{cr2} killed mid-gate (SIGKILL to cms and builder)"),
    );

    let expect = Expect {
        before: snapshot(&pool, &site.data).await,
        media,
        attendees_path,
        attendees,
        draft_id,
        draft_branch,
        draft_commit,
        cr2: cr2.clone(),
        cr2_worktree,
    };

    // 6. Restart after the SIGKILL, then a graceful stop and start.
    let mut stack = site.start().await;
    wait_recovered(&pool, &stack, &cr2).await;
    assert_intact("after SIGKILL + restart", &site, &stack, &pool, &expect).await;
    stack.stop(libc::SIGTERM);
    let stack = site.start().await;
    // Recovery has nothing left to do; give it time to (wrongly) act anyway.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_intact("after SIGTERM + restart", &site, &stack, &pool, &expect).await;

    // The interrupted change request resumes in the same worktree.
    let api = Api::login(&site.base()).await;
    let (status, body) = api
        .post(&format!("/change-requests/{cr2}/resume"), None)
        .await;
    assert_eq!(status, 200, "FAIL resume: {body}");
    wait_status(&pool, &stack, &cr2, "ready", Duration::from_secs(1800)).await;
    let path: String =
        sqlx::query_scalar("SELECT path FROM builder_worktrees WHERE change_request = $1")
            .bind(&cr2)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        path, expect.cr2_worktree,
        "FAIL resumed in another worktree"
    );
    let schema =
        std::fs::read_to_string(Path::new(&path).join("modules/events/schemas/events.event.toml"))
            .unwrap();
    assert!(schema.contains("online_url"), "FAIL {schema}");
    let main_now = snapshot(&pool, &site.data).await.refs["refs/heads/main"].clone();
    assert_eq!(
        main_now, expect.before.refs["refs/heads/main"],
        "FAIL main moved"
    );
    pass(
        "resume",
        &format!("{cr2} resumed via POST /resume and reached ready in the same worktree"),
    );

    // 7. A lost database next to a populated data root: cms refuses.
    let mut stack = stack;
    stack.stop(libc::SIGTERM);
    pool.close().await;
    let site_marker = std::fs::read_to_string(site.site().join(".git/cms-install-id")).unwrap();
    reset_db(&site.db, false).await;
    let mut serve = Proc::spawn(
        "cms serve (empty database)",
        site.cms_command(&["serve"]),
        &site.logs.join("cms-refused.log"),
    );
    let started = Instant::now();
    while serve.alive() {
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "FAIL cms serve is running on an empty database next to a populated data root\n{}",
            serve.tail()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let code = serve.child.wait().unwrap();
    let log = std::fs::read_to_string(&serve.log).unwrap();
    assert!(
        !code.success() && log.contains("refusing to start"),
        "FAIL cms serve didn't refuse:\n{log}"
    );
    pass("interlock", "cms serve refuses an empty database");
    let init = site.cms(&["init"], &[]);
    let stderr = String::from_utf8_lossy(&init.stderr);
    assert!(
        !init.status.success() && stderr.contains("refusing to start"),
        "FAIL cms init didn't refuse:\n{stderr}"
    );
    pass("interlock", "cms init refuses an empty database");
    let pool = site.pool().await;
    let install: i64 = sqlx::query_scalar("SELECT count(*) FROM settings WHERE key = 'install'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(install, 0, "FAIL the empty database was initialised");
    assert_eq!(
        std::fs::read_to_string(site.site().join(".git/cms-install-id")).unwrap(),
        site_marker,
        "FAIL the site marker changed"
    );
    let after = snapshot(&pool, &site.data).await;
    assert_eq!(after.uploads, expect.before.uploads);
    assert_eq!(
        after.refs["refs/heads/main"],
        expect.before.refs["refs/heads/main"]
    );
    pass(
        "interlock",
        "nothing initialised; data root untouched by the refusals",
    );
    pool.close().await;
    reset_db(&site.db, true).await;
    reset_db(&site.preview_db, true).await;
}

/// The channel pinned in the workspace's `rust-toolchain.toml`.
fn pinned_toolchain(root: &Path) -> String {
    let text = std::fs::read_to_string(root.join("rust-toolchain.toml")).unwrap();
    text.lines()
        .find_map(|l| l.trim().strip_prefix("channel"))
        .and_then(|rest| rest.split('"').nth(1))
        .expect("rust-toolchain.toml has a channel")
        .to_string()
}
