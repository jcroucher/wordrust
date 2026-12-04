//! Statements one anonymous page costs (E15-08), counted from sqlx's statement
//! log: with every cache off, and as P2 runs it (page and fragment tiers off,
//! the query tier warm). Its own test binary: the cache settings come from
//! the environment, which must not change under other tests.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use cms_core::cache::Caches;
use cms_theme::ThemeRenderer;
use common::{Session, TestApp, setup_with_renderer};
use serde_json::{Value, json};
use tracing_subscriber::layer::SubscriberExt;

/// The `summary` of every `sqlx::query` event (one per statement sent).
#[derive(Clone, Default)]
struct Statements(Arc<Mutex<Vec<String>>>);

struct Sql(String);

impl tracing::field::Visit for Sql {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "summary" && self.0.is_empty() {
            self.0 = format!("{value:?}");
        }
    }
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "summary" && self.0.is_empty() {
            self.0 = value.to_string();
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Statements {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if event.metadata().target() == "sqlx::query" {
            let mut sql = Sql(String::new());
            event.record(&mut sql);
            self.0.lock().unwrap().push(sql.0);
        }
    }
}

impl Statements {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

async fn create(app: &TestApp, s: &Session, type_id: &str, body: Value) -> Value {
    let res = app
        .call(
            Method::POST,
            &format!("/api/v1/objects/{type_id}"),
            Some(s),
            Some(body),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()
}

/// Statements one request for `path` sends, after nothing else is in flight.
async fn cost(app: &TestApp, statements: &Statements, path: &str) -> Vec<String> {
    statements.take();
    let res = app.get(path).await;
    assert_eq!(res.status, StatusCode::OK, "{path}");
    let sql = statements.take();
    eprintln!("[V] {path}: {} statements: {sql:#?}", sql.len());
    sql
}

#[tokio::test]
async fn an_uncached_page_costs_few_statements() {
    // As P2 (scripts/perf/run.sh): page and fragment caches off. SAFETY: the
    // only test in this binary, before anything reads the environment.
    unsafe {
        std::env::set_var("CMS_PAGE_CACHE", "off");
        std::env::set_var("CMS_FRAGMENT_CACHE", "off");
    }
    let theme = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default");
    let renderer = Arc::new(ThemeRenderer::load(&theme).unwrap());
    let app = setup_with_renderer("page_statements", Some(renderer)).await;
    let s = app.admin().await;
    let mut tags = Vec::new();
    for name in ["Rust", "Postgres"] {
        let t = app
            .call(
                Method::POST,
                "/api/v1/terms/core.tag",
                Some(&s),
                Some(json!({"name": name})),
            )
            .await
            .json();
        tags.push(t["id"].clone());
    }
    let category = app
        .call(
            Method::POST,
            "/api/v1/terms/core.category",
            Some(&s),
            Some(json!({"name": "News"})),
        )
        .await
        .json();
    let article = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Counted", "status": "published", "tags": tags,
               "categories": [category["id"]],
               "body": {"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Hi"}]}]}}),
    )
    .await;
    let page = create(
        &app,
        &s,
        "core.page",
        json!({"title": "About us", "status": "published"}),
    )
    .await;
    let article_path = article["path"].as_str().unwrap().to_string();
    let page_path = page["path"].as_str().unwrap().to_string();

    let statements = Statements::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(statements.clone()));

    // Every cache off: the route, the item (with its path and term ids in the
    // same statement), the site title and tagline, the term names (one
    // statement for both terms fields), and the declared queries' two batches.
    // Pages and the home page read the site identity once more, in the
    // resolver, for the front page and posts page (E14-12); warm, it's cached.
    let article_cold = cost(&app, &statements, &article_path).await;
    assert_eq!(article_cold.len(), 6, "{article_cold:#?}");
    assert_eq!(cost(&app, &statements, &page_path).await.len(), 6);
    assert_eq!(cost(&app, &statements, "/").await.len(), 4);

    // Both tag groups render, names sorted within each.
    let html = app.get(&article_path).await.text();
    let rust = html.find(">Rust<").expect("tag link");
    let postgres = html.find(">Postgres<").expect("tag link");
    assert!(postgres < rust, "tags by name");
    assert!(html.contains(">News<"), "category link");

    // As P2: with the query tier warm, only the item itself is read.
    Caches::enable(&app.state);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.state.cache.active() {
        assert!(Instant::now() < deadline, "cache listener");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    for p in [article_path.as_str(), page_path.as_str(), "/"] {
        cost(&app, &statements, p).await;
    }
    let warm = cost(&app, &statements, &article_path).await;
    assert_eq!(warm.len(), 1, "{warm:#?}");
    assert!(warm[0].starts_with("SELECT to_jsonb(t)"), "{warm:#?}");
    assert_eq!(cost(&app, &statements, &page_path).await.len(), 1);
    assert_eq!(cost(&app, &statements, "/").await.len(), 0);

    // Writes still show: a renamed tag, a new title, a moved article.
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/terms/core.tag/{}", tags[0].as_str().unwrap()),
            Some(&s),
            Some(json!({"name": "Rustacean"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let res = app
        .call(
            Method::PATCH,
            "/api/v1/settings",
            Some(&s),
            Some(json!({"site": {"title": "Renamed site"}})),
        )
        .await;
    assert!(res.status.is_success(), "{}", res.text());
    let html = wait_for(&app, &article_path, |h| {
        h.contains(">Rustacean<") && h.contains("Renamed site")
    })
    .await;
    assert!(!html.contains(">Rust<"));
    let res = app
        .call(
            Method::PATCH,
            &format!(
                "/api/v1/objects/core.article/{}",
                article["id"].as_str().unwrap()
            ),
            Some(&s),
            Some(json!({"slug": "moved", "version": article["version"]})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let moved = res.json()["path"].as_str().unwrap().to_string();
    let res = app.get(&article_path).await;
    assert_eq!(
        res.status,
        StatusCode::MOVED_PERMANENTLY,
        "the old path redirects"
    );
    assert_eq!(app.get(&moved).await.status, StatusCode::OK);
}

/// The page once `ready` holds (a write's NOTIFY arrives asynchronously).
async fn wait_for(app: &TestApp, path: &str, ready: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let html = app.get(path).await.text();
        if ready(&html) {
            return html;
        }
        assert!(Instant::now() < deadline, "{html}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
