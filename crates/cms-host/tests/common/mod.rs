//! Harness for module-host tests: one Postgres schema per test in `wordrust_test`,
//! the core schemas plus the example events module's, and the example modules
//! compiled to `wasm32-wasip2` once per test run.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;
use std::sync::{Arc, OnceLock};

use cms_core::auth::Role;
use cms_core::extension::{Invocation, InvocationKind, Manifest, Outcome};
use cms_core::objects::Actor;
use cms_core::types::TypeRegistry;
use cms_core::{AppState, Config, db, users};
use cms_host::{LoadedModule, WasmRuntime};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

/// The test database: `wordrust_test`, or `CMS_TEST_DB` so parallel runs
/// (several worktrees or agents) don't wipe each other's schemas.
pub fn test_db() -> String {
    std::env::var("CMS_TEST_DB").unwrap_or_else(|_| "wordrust_test".into())
}

pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Builds `examples/` (the events and hostile modules) for wasm32-wasip2 once,
/// and returns the directory holding the `.wasm` files.
pub fn wasm_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let examples = root().join("examples");
        let home = std::env::var("HOME").unwrap_or_default();
        let path = format!(
            "{home}/.cargo/bin:{}",
            std::env::var("PATH").unwrap_or_default()
        );
        // One cargo invocation per module: Cargo unifies features across the
        // packages of one build, so building them together would give every
        // module the union of their `cms-sdk` capability features.
        for module in ["events", "hostile", "guard", "shaper"] {
            let out = Command::new("cargo")
                .args([
                    "build",
                    "--release",
                    "--target",
                    "wasm32-wasip2",
                    "-p",
                    module,
                ])
                .current_dir(&examples)
                .env("PATH", &path)
                .env_remove("RUSTFLAGS")
                .env_remove("CARGO_TARGET_DIR")
                .output()
                .expect("running cargo for the example modules");
            assert!(
                out.status.success(),
                "building {module} failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        examples.join("target/wasm32-wasip2/release")
    })
}

/// Builds `modules` against the simulated WIT major `cms@2` (E09-13) into
/// `examples/target/wit-v2/` once, and returns the directory.
#[allow(dead_code)]
pub fn wasm_dir_v2() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let examples = root().join("examples");
        let home = std::env::var("HOME").unwrap_or_default();
        let path = format!(
            "{home}/.cargo/bin:{}",
            std::env::var("PATH").unwrap_or_default()
        );
        let target = examples.join("target/wit-v2");
        for module in ["hostile", "guard"] {
            let out = Command::new("cargo")
                .args([
                    "build",
                    "--release",
                    "--target",
                    "wasm32-wasip2",
                    "-p",
                    module,
                    "--features",
                    "cms-sdk/wit-v2-preview",
                ])
                .current_dir(&examples)
                .env("PATH", &path)
                .env("CARGO_TARGET_DIR", &target)
                .env_remove("RUSTFLAGS")
                .output()
                .expect("running cargo for the v2 example modules");
            assert!(
                out.status.success(),
                "building {module} against cms@2 failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        target.join("wasm32-wasip2/release")
    })
}

#[allow(dead_code)]
pub fn wasm_v2(id: &str) -> Vec<u8> {
    std::fs::read(wasm_dir_v2().join(format!("{id}.wasm"))).expect("module wasm (cms@2)")
}

pub fn wasm(id: &str) -> Vec<u8> {
    std::fs::read(wasm_dir().join(format!("{id}.wasm"))).expect("module wasm")
}

pub fn manifest_text(id: &str) -> String {
    std::fs::read_to_string(root().join(format!("examples/modules/{id}/module.toml")))
        .expect("module.toml")
}

pub fn manifest(id: &str) -> Manifest {
    Manifest::parse(&manifest_text(id)).expect("manifest parses")
}

fn base_options(db: &str) -> PgConnectOptions {
    let url = std::env::var("CMS_TEST_DATABASE_URL")
        .unwrap_or_else(|_| format!("postgres:///{db}?host=/tmp"));
    let options = PgConnectOptions::from_str(&url).expect("test database URL");
    let has_user = url
        .split_once("://")
        .is_some_and(|(_, rest)| rest.split(['/', '?']).next().unwrap_or("").contains('@'));
    let options = if has_user {
        options
    } else {
        options.username(&std::env::var("USER").unwrap_or_else(|_| "postgres".into()))
    };
    options.database(db)
}

async fn ensure_database() {
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(base_options("postgres"))
        .await
        .expect("connect to the postgres database");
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

pub struct Site {
    pub state: AppState,
    pub admin: Actor,
}

/// A fresh site on schema `h_<name>` with core + events schemas applied.
pub async fn site(name: &str) -> Site {
    site_with(name, |_| {}).await
}

/// [`site`] with `configure` applied to its config first.
pub async fn site_with(name: &str, configure: impl FnOnce(&mut Config)) -> Site {
    ensure_database().await;
    let schema = format!("h_{name}");
    let admin_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(base_options(&test_db()))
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
    .execute(&admin_pool)
    .await
    .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(24)
        .connect_with(base_options(&test_db()).options([("search_path", schema.as_str())]))
        .await
        .unwrap();
    let types = TypeRegistry::load_dirs(&[
        &root().join("schemas"),
        &root().join("examples/modules/events/schemas"),
    ])
    .unwrap();
    db::migrate(&pool, &types).await.unwrap();
    let data_dir = std::env::temp_dir().join("wordrust-host-test").join(name);
    let _ = std::fs::remove_dir_all(&data_dir);
    let mut config = Config {
        data_dir,
        base_url: "http://test.local".into(),
        ..Config::default()
    };
    configure(&mut config);
    let state = AppState::new(config, pool, types);
    let admin = user(&state, "admin@example.com", Role::Admin).await;
    Site { state, admin }
}

pub async fn user(state: &AppState, email: &str, role: Role) -> Actor {
    let u = users::create(
        &state.pool,
        users::NewUser {
            email,
            display_name: "",
            role,
            password: None,
        },
    )
    .await
    .unwrap();
    Actor { id: u.id, role }
}

/// A runtime with the given modules loaded from the example builds.
pub fn runtime(modules: &[(&str, Manifest)]) -> WasmRuntime {
    let mut rt = WasmRuntime::new(&Default::default(), "test-release").unwrap();
    for (id, manifest) in modules {
        let m = LoadedModule::load(rt.engine(), manifest.clone(), &wasm(id), None)
            .unwrap_or_else(|e| panic!("loading {id}: {e}"));
        rt.add(m).expect("unique module ids");
    }
    rt
}

pub fn encode<T: Serialize>(v: &T) -> Vec<u8> {
    cms_sdk::types::encode(v)
}

pub fn decode<T: DeserializeOwned>(b: &[u8]) -> T {
    cms_sdk::types::decode(b).expect("decodes")
}

pub fn invocation(
    module: &str,
    kind: InvocationKind,
    name: &str,
    input: Vec<u8>,
    caller: Option<Actor>,
) -> Invocation {
    Invocation {
        module: module.into(),
        kind,
        name: name.into(),
        input,
        caller,
        key: None,
        request_id: Uuid::now_v7(),
    }
}

pub async fn command(
    rt: &WasmRuntime,
    state: &AppState,
    module: &str,
    name: &str,
    input: Value,
    caller: Option<Actor>,
) -> Outcome {
    use cms_core::extension::ModuleRuntime;
    rt.invoke(
        state,
        invocation(
            module,
            InvocationKind::Command,
            name,
            cms_sdk::types::encode_json(&input),
            caller,
        ),
    )
    .await
    .expect("host error")
}

/// Creates a published event through core (as an admin would).
pub async fn event(state: &AppState, admin: &Actor, title: &str, capacity: Option<i32>) -> Uuid {
    let mut input = Map::new();
    input.insert("title".into(), json!(title));
    input.insert("starts_at".into(), json!("2027-01-15T09:30:00Z"));
    input.insert("capacity".into(), json!(capacity));
    input.insert("status".into(), json!("published"));
    let api = cms_core::objects::create(state, admin, "events.event", &input)
        .await
        .unwrap();
    api["id"].as_str().unwrap().parse().unwrap()
}

pub async fn count(state: &AppState, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .fetch_one(&state.pool)
        .await
        .unwrap()
}

pub fn arc(rt: WasmRuntime) -> Arc<WasmRuntime> {
    Arc::new(rt)
}
