//! Smoke test per scenario endpoint, against the seeded `wordrust_spike_s6` database.
//! Needs Postgres (see S6_DATABASE_URL) and the guest built by `./run.sh build`.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use s6_server::*;
use tower::ServiceExt;

async fn app() -> axum::Router {
    let url = database_url();
    seed::ensure_database(&url).await.unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .unwrap();
    seed::seed(&pool).await.unwrap();
    router(Arc::new(AppState::new(pool, Config::from_env()).await))
}

async fn get(app: &axum::Router, uri: &str, cookie: Option<&str>) -> (StatusCode, String) {
    let mut req = Request::get(uri);
    if let Some(c) = cookie {
        req = req.header("cookie", c);
    }
    let res = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_scenario_endpoint_answers() {
    let app = app().await;

    // 1. Cached anonymous page: second request is a cache hit with identical bytes.
    let (s1, first) = get(&app, "/news/article-42", None).await;
    let (s2, second) = get(&app, "/news/article-42", None).await;
    assert_eq!((s1, s2), (StatusCode::OK, StatusCode::OK));
    assert_eq!(first, second);
    assert!(first.contains("<h1>Article number 42</h1>"));

    // 2. Uncached article page: 5 sections, rich text rendered, related list present.
    let (s, page) = get(&app, "/_uncached/news/article-4242", None).await;
    assert_eq!(s, StatusCode::OK);
    for id in ["header", "body", "related", "cta", "footer"] {
        assert!(
            page.contains(&format!("data-cms-id=\"{id}\"")),
            "missing section {id}"
        );
    }
    assert!(page.contains("<blockquote>") && page.contains("Article number 4242"));
    assert_eq!(
        get(&app, "/news/no-such-article", None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&app, "/news/Bad_Slug", None).await.0,
        StatusCode::NOT_FOUND
    );

    // 3. Logged-in page: personalised section and module-filtered nav; 401 without a session.
    let (s, page) = get(&app, "/account", Some("session=sess-7")).await;
    assert_eq!(s, StatusCode::OK);
    assert!(page.contains("Welcome back, Member 7"), "{page}");
    assert!(page.contains("<nav><ul><li><a href=\"/\">Home</a>"));
    assert_eq!(
        get(&app, "/account", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(&app, "/account", Some("session=forged")).await.0,
        StatusCode::UNAUTHORIZED
    );

    // 4. REST typed query: 20 rows, newest first.
    let (s, json) = get(&app, "/api/v1/content.latest?limit=20", None).await;
    assert_eq!(s, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["items"].as_array().unwrap().len(), 20);
    assert_eq!(v["items"][0]["slug"], "article-1");

    // 5. Module invocation: 204 and the in-process histogram counts it.
    assert_eq!(
        get(&app, "/bench/module", None).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, m) = get(&app, "/metrics/module", None).await;
    let m: serde_json::Value = serde_json::from_str(&m).unwrap();
    assert!(m["count"].as_u64().unwrap() >= 2, "{m}");
}
