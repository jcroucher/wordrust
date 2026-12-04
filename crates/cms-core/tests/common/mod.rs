//! Test harness: one Postgres schema per test in the `wordrust_test` database, so
//! tests run in parallel and re-runs start clean.
#![allow(dead_code)]

pub mod smtp;

use std::path::PathBuf;
use std::str::FromStr;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use cms_core::auth::Role;
use cms_core::types::TypeRegistry;
use cms_core::{AppState, Config, db, server, users};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tower::ServiceExt;

pub const PASSWORD: &str = "correct horse battery";

pub struct TestApp {
    pub state: AppState,
    pub app: Router,
}

/// The test database: `wordrust_test`, or `CMS_TEST_DB` so parallel runs
/// (several worktrees or agents) don't wipe each other's schemas.
pub fn test_db() -> String {
    std::env::var("CMS_TEST_DB").unwrap_or_else(|_| "wordrust_test".into())
}

fn base_options(db: &str) -> PgConnectOptions {
    // CI sets CMS_TEST_DATABASE_URL with a user (postgres://postgres:…@localhost/x);
    // locally the URL names no user, so use the OS user like psql does.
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
        // Parallel tests may race to create it; a duplicate error is fine.
        let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE DATABASE \"{}\"",
            test_db()
        )))
        .execute(&admin)
        .await;
    }
}

/// A fresh app on schema `t_<name>` with the core schemas applied.
pub async fn setup(name: &str) -> TestApp {
    setup_with_renderer(name, None).await
}

/// Like [`setup`], with a custom public renderer (the theme crate's tests).
pub async fn setup_with_renderer(
    name: &str,
    renderer: Option<std::sync::Arc<dyn cms_core::public::Renderer>>,
) -> TestApp {
    setup_full(name, renderer, |_| {}).await
}

/// Like [`setup`], with the config adjusted by `configure` (email transports).
pub async fn setup_with_config(name: &str, configure: impl FnOnce(&mut Config)) -> TestApp {
    setup_full(name, None, configure).await
}

/// Like [`setup_with_config`], with the authorization server built by
/// `oauth` (a fixture CIMD fetcher, a client policy).
#[allow(dead_code)]
pub async fn setup_with_oauth(
    name: &str,
    configure: impl FnOnce(&mut Config),
    oauth: impl FnOnce(
        &Config,
        &sqlx::PgPool,
    ) -> std::sync::Arc<dyn cms_core::oauth::AuthorizationServer>
    + 'static,
) -> TestApp {
    setup_inner(name, None, configure, Some(Box::new(oauth))).await
}

type OAuthBuilder = Box<
    dyn FnOnce(&Config, &sqlx::PgPool) -> std::sync::Arc<dyn cms_core::oauth::AuthorizationServer>,
>;

async fn setup_full(
    name: &str,
    renderer: Option<std::sync::Arc<dyn cms_core::public::Renderer>>,
    configure: impl FnOnce(&mut Config),
) -> TestApp {
    setup_inner(name, renderer, configure, None).await
}

async fn setup_inner(
    name: &str,
    renderer: Option<std::sync::Arc<dyn cms_core::public::Renderer>>,
    configure: impl FnOnce(&mut Config),
    oauth: Option<OAuthBuilder>,
) -> TestApp {
    ensure_database().await;
    let schema = format!("t_{name}");
    let admin = PgPoolOptions::new()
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
    .execute(&admin)
    .await
    .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(base_options(&test_db()).options([("search_path", schema.as_str())]))
        .await
        .unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let types = TypeRegistry::load(&root.join("schemas")).unwrap();
    db::migrate(&pool, &types).await.unwrap();
    let data_dir = std::env::temp_dir().join("wordrust-test").join(name);
    let _ = std::fs::remove_dir_all(&data_dir);
    let mut config = Config {
        data_dir,
        base_url: "http://test.local".into(),
        admin_dir: root.join("target/no-admin-in-tests"),
        schemas_dir: root.join("schemas"),
        themes_dir: root.join("themes"),
        ..Config::default()
    };
    configure(&mut config);
    let state = match (renderer, oauth) {
        (r, Some(oauth)) => {
            let oauth = oauth(&config, &pool);
            let r = r.unwrap_or_else(|| std::sync::Arc::new(cms_core::public::PlaceholderRenderer));
            AppState::with_oauth(config, pool, types, r, oauth)
        }
        (Some(r), None) => AppState::with_renderer(config, pool, types, r),
        (None, None) => AppState::new(config, pool, types),
    };
    TestApp {
        app: server::app(state.clone()),
        state,
    }
}

/// Points `config` at a plain-text SMTP server on localhost (a [`smtp::FakeSmtp`]).
pub fn use_smtp(config: &mut Config, port: u16, credentials: Option<(&str, &str)>) {
    config.email.transport = "smtp".into();
    config.email.smtp_host = Some("127.0.0.1".into());
    config.email.smtp_port = Some(port);
    config.email.smtp_tls = "none".into();
    config.email.smtp_timeout_secs = 5;
    config.email.from = "Test Site <site@test.local>".into();
    if let Some((user, pass)) = credentials {
        config.email.smtp_username = Some(user.into());
        config.email.smtp_password = Some(cms_core::email::Secret(pass.into()));
    }
}

/// A logged-in client.
#[derive(Clone, Debug)]
pub struct Session {
    pub cookie: String,
    pub csrf: String,
}

pub struct Res {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Res {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn location(&self) -> &str {
        self.headers[header::LOCATION].to_str().unwrap()
    }
}

impl TestApp {
    pub async fn user(&self, email: &str, role: Role) -> uuid::Uuid {
        users::create(
            &self.state.pool,
            users::NewUser {
                email,
                display_name: "",
                role,
                password: Some(PASSWORD),
            },
        )
        .await
        .unwrap()
        .id
    }

    pub async fn send(&self, req: Request<Body>) -> Res {
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let body = res.into_body().collect().await.unwrap().to_bytes().to_vec();
        Res {
            status,
            headers,
            body,
        }
    }

    pub async fn call(
        &self,
        method: Method,
        path: &str,
        session: Option<&Session>,
        body: Option<Value>,
    ) -> Res {
        let mut req = Request::builder().method(method).uri(path);
        if let Some(s) = session {
            req = req
                .header(header::COOKIE, &s.cookie)
                .header("x-csrf-token", &s.csrf);
        }
        let body = match body {
            Some(v) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        self.send(req.body(body).unwrap()).await
    }

    pub async fn get(&self, path: &str) -> Res {
        self.call(Method::GET, path, None, None).await
    }

    pub async fn login(&self, email: &str) -> Session {
        let res = self
            .call(
                Method::POST,
                "/api/v1/auth/login",
                None,
                Some(serde_json::json!({ "email": email, "password": PASSWORD })),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        let set_cookie = res.headers[header::SET_COOKIE].to_str().unwrap();
        let cookie = set_cookie.split(';').next().unwrap().to_string();
        Session {
            cookie,
            csrf: res.json()["csrf_token"].as_str().unwrap().to_string(),
        }
    }

    /// Re-enters the password for `s` (E02-04).
    pub async fn step_up(&self, s: &Session) {
        let res = self
            .call(
                Method::POST,
                "/api/v1/auth/step-up",
                Some(s),
                Some(serde_json::json!({ "password": PASSWORD })),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    }

    /// Creates `admin@example.com` and logs in as it.
    pub async fn admin(&self) -> Session {
        self.user("admin@example.com", Role::Admin).await;
        self.login("admin@example.com").await
    }
}
