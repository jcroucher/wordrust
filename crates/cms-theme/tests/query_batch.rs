//! Per-request query batching (E03-14) and the declared-query result cache
//! (E15-06), counted from sqlx's statement log.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use cms_core::cache::Caches;
use cms_theme::ThemeRenderer;
use cms_theme::queries::{self, ContextArgs};
use cms_theme::richtext::RichTextCache;
use common::{Session, TestApp, setup_with_renderer};
use serde_json::{Value, json};
use tracing_subscriber::layer::SubscriberExt;

/// Counts `sqlx::query` events (one per statement sent to Postgres).
#[derive(Clone, Default)]
struct Statements {
    count: Arc<AtomicUsize>,
    sql: Arc<Mutex<Vec<String>>>,
}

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
            self.count.fetch_add(1, Ordering::SeqCst);
            self.sql.lock().unwrap().push(sql.0);
        }
    }
}

impl Statements {
    fn reset(&self) -> Vec<String> {
        self.count.store(0, Ordering::SeqCst);
        std::mem::take(&mut *self.sql.lock().unwrap())
    }
    fn count(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }
}

async fn app(name: &str) -> (TestApp, Arc<ThemeRenderer>) {
    let theme = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default");
    let renderer = Arc::new(ThemeRenderer::load(&theme).unwrap());
    let app = setup_with_renderer(name, Some(renderer.clone())).await;
    (app, renderer)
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

/// Seeds pages, articles, terms and a 10-item menu over two types and a
/// taxonomy, assigned to `primary`.
async fn seed(app: &TestApp) {
    let s = app.admin().await;
    let mut items = Vec::new();
    for i in 0..4 {
        let p = create(
            app,
            &s,
            "core.page",
            json!({"title": format!("Page {i}"), "status": "published"}),
        )
        .await;
        items.push(json!({"kind": "object", "type": "core.page", "target": p["id"]}));
    }
    for i in 0..4 {
        let a = create(
            app,
            &s,
            "core.article",
            json!({"title": format!("Post {i}"), "status": "published", "published_at": format!("2025-01-0{}T00:00:00Z", i + 1)}),
        )
        .await;
        items.push(json!({"kind": "object", "type": "core.article", "target": a["id"]}));
    }
    for name in ["News", "Travel"] {
        let t = app
            .call(
                Method::POST,
                "/api/v1/terms/core.category",
                Some(&s),
                Some(json!({"name": name})),
            )
            .await
            .json();
        items.push(json!({"kind": "term", "taxonomy": "core.category", "target": t["id"]}));
    }
    let menu = app
        .call(
            Method::POST,
            "/api/v1/menus",
            Some(&s),
            Some(json!({"name": "Main", "items": items})),
        )
        .await
        .json();
    let res = app
        .call(
            Method::PUT,
            "/api/v1/menu-locations/primary",
            Some(&s),
            Some(json!({"menu_id": menu["id"]})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
}

/// The home template's declared queries (navigation + post list) plus a
/// second list and a search: 4 distinct queries from 3 sections.
fn plan(renderer: &ThemeRenderer) -> Vec<queries::ResolvedQuery> {
    let theme = renderer.theme();
    let tpl = theme.template("home").unwrap();
    let ctx = ContextArgs {
        page_number: 1,
        path: "/".into(),
        ..Default::default()
    };
    let mut distinct = theme.plan_queries(tpl, &ctx).unwrap().distinct;
    assert_eq!(distinct.len(), 2, "{distinct:?}");
    let decl = |src: &str| -> cms_theme::section::QueryDecl { toml::from_str(src).unwrap() };
    distinct.push(
        queries::resolve(&decl(r#"name = "pages.top@1""#), &Default::default(), &ctx).unwrap(),
    );
    distinct.push(
        queries::resolve(
            &decl(
                r#"name = "content.search@1"
args = { q = "post" }"#,
            ),
            &Default::default(),
            &ctx,
        )
        .unwrap(),
    );
    distinct
}

#[tokio::test]
async fn a_page_s_declared_queries_take_at_most_two_round_trips() {
    let (app, renderer) = app("qb_batch").await;
    seed(&app).await;
    let statements = Statements::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(statements.clone()));
    let rich = RichTextCache::default();
    let distinct = plan(&renderer);
    statements.reset();
    let results = queries::execute_all(&app.state, &rich, &distinct)
        .await
        .unwrap();
    let sql = statements.reset();
    assert!(sql.len() <= 2, "{} round trips: {sql:#?}", sql.len());
    // The menu resolved all 10 items (no N+1: one batch for every target).
    let nav = &results[0]["items"];
    assert_eq!(results[0]["menu"], true);
    let titles: Vec<&str> = nav
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Page 0", "Page 1", "Page 2", "Page 3", "Post 0", "Post 1", "Post 2", "Post 3", "News",
            "Travel"
        ]
    );
    // Lists keep their order through the batch.
    let posts: Vec<&str> = results[1]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap())
        .collect();
    assert_eq!(posts, ["Post 3", "Post 2", "Post 1", "Post 0"]);
    assert_eq!(results[2]["items"].as_array().unwrap().len(), 4);
    assert_eq!(
        results[3]["items"].as_array().unwrap().len(),
        4,
        "{}",
        results[3]
    );

    // The same results as running the queries one at a time.
    for (q, batched) in distinct.iter().zip(&results) {
        let single = queries::execute(&app.state, &rich, q).await.unwrap();
        assert_eq!(&single, batched, "{}", q.name);
    }

    // A whole page: resolve + context + the batched queries.
    statements.reset();
    let res = app.get("/").await;
    assert_eq!(res.status, StatusCode::OK);
    let sql = statements.reset();
    eprintln!(
        "[V] home page, uncached: {} statements: {sql:#?}",
        sql.len()
    );
}

#[tokio::test]
async fn a_warm_query_cache_makes_no_round_trips_and_writes_invalidate_it() {
    let (app, renderer) = app("qb_cache").await;
    seed(&app).await;
    Caches::enable(&app.state);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.state.cache.active() {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Let the listener's startup queries finish.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let statements = Statements::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(statements.clone()));
    let rich = RichTextCache::default();
    let distinct = plan(&renderer);
    let first = queries::execute_all(&app.state, &rich, &distinct)
        .await
        .unwrap();
    assert!(statements.count() >= 1);
    statements.reset();
    let second = queries::execute_all(&app.state, &rich, &distinct)
        .await
        .unwrap();
    assert_eq!(statements.count(), 0, "{:#?}", statements.reset());
    assert_eq!(first, second);

    // A new article invalidates the post list (and only what depends on it).
    let s = app.login("admin@example.com").await;
    create(
        &app,
        &s,
        "core.article",
        json!({"title": "Newest", "status": "published", "published_at": "2026-01-01T00:00:00Z"}),
    )
    .await;
    let (hits_before, _) = app.state.cache.queries.stats();
    statements.reset();
    let third = queries::execute_all(&app.state, &rich, &distinct)
        .await
        .unwrap();
    assert!(statements.count() >= 1, "the list was re-read");
    assert_eq!(third[1]["items"][0]["title"], "Newest");
    let (hits_after, _) = app.state.cache.queries.stats();
    // The navigation (pages, terms; the menu's articles are unchanged) and
    // the top-pages list are still cached.
    assert!(
        hits_after - hits_before >= 1,
        "unrelated results stayed cached"
    );
}
