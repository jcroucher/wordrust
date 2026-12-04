//! E07-11: the core update notice. Against a mocked feed the API reports the
//! newer release with notes and instructions (and caches the feed); with
//! checks off no request leaves the server.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::get;
use cms_core::auth::Role;
use cms_core::config::Config;
use cms_core::types::TypeRegistry;
use cms_core::{AppState, server};
use common::{Session, setup};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

/// A feed server on a free port that counts its hits.
async fn feed(body: Value) -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let app = Router::new().route(
        "/releases",
        get(move || {
            let counter = counter.clone();
            let body = body.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                axum::Json(body)
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/releases"), hits)
}

/// The test app's database with a config of our own.
fn app_with(t: &common::TestApp, tweak: impl FnOnce(&mut Config)) -> Router {
    let mut config = t.state.config.clone();
    tweak(&mut config);
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let types = TypeRegistry::load(&root.join("schemas")).unwrap();
    server::app(AppState::new(config, t.state.pool.clone(), types))
}

async fn get_json(app: &Router, path: &str, s: &Session) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(header::COOKIE, &s.cookie)
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_newer_release_in_the_feed_is_announced_with_notes() {
    let t = setup("updates_notice").await;
    let admin = t.admin().await;
    let (url, hits) = feed(json!([
        { "tag_name": "v99.1.0", "name": "wordrust 99.1", "body": "Faster pages.", "html_url": "https://example.org/r/99.1.0", "published_at": "2026-10-01T00:00:00Z" },
        { "tag_name": "v99.0.0", "body": "Big one." },
        { "tag_name": "v100.0.0-rc.1", "prerelease": true },
        { "tag_name": "v0.0.1", "body": "Ancient." }
    ]))
    .await;
    let app = app_with(&t, |c| c.update_feed = url);

    let (status, body) = get_json(&app, "/api/v1/updates", &admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], true);
    assert_eq!(body["current"], env!("CARGO_PKG_VERSION"));
    assert_eq!(body["update_available"], true);
    assert_eq!(body["latest"]["version"], "99.1.0");
    assert_eq!(body["latest"]["notes"], "Faster pages.");
    assert_eq!(body["latest"]["url"], "https://example.org/r/99.1.0");
    let versions: Vec<&str> = body["newer"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["version"].as_str().unwrap())
        .collect();
    assert_eq!(
        versions,
        ["99.1.0", "99.0.0"],
        "no pre-releases, nothing older"
    );
    assert!(
        body["instructions"]
            .as_str()
            .unwrap()
            .contains("cms upgrade")
    );

    // Cached: a second look doesn't fetch again.
    get_json(&app, "/api/v1/updates", &admin).await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Admins only.
    t.user("editor@example.com", Role::Editor).await;
    let editor = t.login("editor@example.com").await;
    let (status, _) = get_json(&app, "/api/v1/updates", &editor).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn no_outbound_call_when_checks_are_disabled() {
    let t = setup("updates_disabled").await;
    let admin = t.admin().await;
    let (url, hits) = feed(json!([{ "tag_name": "v99.0.0" }])).await;
    let app = app_with(&t, |c| {
        c.update_feed = url;
        c.update_check = false;
    });
    let (status, body) = get_json(&app, "/api/v1/updates", &admin).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["enabled"], false);
    assert_eq!(body["update_available"], false);
    assert_eq!(hits.load(Ordering::SeqCst), 0, "no request to the feed");
}

#[tokio::test]
async fn an_unreachable_or_bad_feed_is_reported_not_fatal() {
    let t = setup("updates_bad_feed").await;
    let admin = t.admin().await;
    let (url, _) = feed(json!({ "not": "a list" })).await;
    let app = app_with(&t, |c| c.update_feed = url);
    let (status, body) = get_json(&app, "/api/v1/updates", &admin).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["update_available"], false);
    assert!(
        body["error"].as_str().unwrap().contains("releases list"),
        "{body}"
    );

    // Nothing listens on port 9 of localhost.
    let app = app_with(&t, |c| c.update_feed = "http://127.0.0.1:9/releases".into());
    let (_, body) = get_json(&app, "/api/v1/updates", &admin).await;
    assert!(body["error"].is_string(), "{body}");
}
