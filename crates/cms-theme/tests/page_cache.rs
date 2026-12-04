//! The anonymous full-page cache (E15-03) and its tag invalidation (E15-04):
//! cached pages are served, a signed-in visitor never gets one, and no write
//! that changes a page (publish, unpublish, trash, scheduled publish, menus,
//! redirects, terms, settings, theme or release swap, domain change) leaves a
//! stale page behind.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::cache::Caches;
use cms_core::state::Extensions;
use cms_theme::ThemeRenderer;
use common::{Res, Session, TestApp, setup_with_renderer};
use serde_json::{Value, json};

fn default_theme() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default")
}

/// An app with the default theme and the caches on.
async fn cached_app(name: &str) -> TestApp {
    let renderer = Arc::new(ThemeRenderer::load(&default_theme()).unwrap());
    let app = setup_with_renderer(name, Some(renderer)).await;
    Caches::enable(&app.state);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.state.cache.active() {
        assert!(Instant::now() < deadline, "the cache listener didn't start");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    app
}

fn x_cache(res: &Res) -> &str {
    res.headers
        .get("x-cache")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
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

fn item_url(item: &Value) -> String {
    format!(
        "/api/v1/objects/{}/{}",
        item["type"].as_str().unwrap(),
        item["id"].as_str().unwrap()
    )
}

async fn patch(app: &TestApp, s: &Session, item: &Value, mut body: Value) -> Value {
    let current = app
        .call(Method::GET, &item_url(item), Some(s), None)
        .await
        .json();
    body["version"] = current["version"].clone();
    let res = app
        .call(Method::PATCH, &item_url(item), Some(s), Some(body))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    res.json()
}

/// GETs `path` twice: the second answer must come from the cache.
async fn warm(app: &TestApp, path: &str) -> String {
    let first = app.get(path).await;
    assert_eq!(first.status, StatusCode::OK, "{path}: {}", first.text());
    let second = app.get(path).await;
    assert_eq!(x_cache(&second), "HIT", "{path} should be cached");
    assert_eq!(first.body, second.body);
    second.text()
}

/// Polls `path` until `pred` holds (writes that don't go through this app's
/// HTTP layer are seen through NOTIFY, within the 1 s of E15-04), returning
/// how long it took.
async fn eventually(app: &TestApp, path: &str, pred: impl Fn(&Res) -> bool) -> Duration {
    let start = Instant::now();
    loop {
        let res = app.get(path).await;
        if pred(&res) {
            return start.elapsed();
        }
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "{path} still stale after 1 s: {} {}",
            res.status,
            x_cache(&res)
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn anonymous_pages_are_cached_and_signed_in_visitors_never_get_them() {
    let app = cached_app("pcache_basic").await;
    let s = app.admin().await;
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Cached post", "status": "published", "published_at": "2025-01-02T03:04:05Z"}),
    )
    .await;
    let path = post["path"].as_str().unwrap().to_string();
    let miss = app.get(&path).await;
    assert_eq!(x_cache(&miss), "MISS");
    let etag = miss.headers[header::ETAG].to_str().unwrap().to_string();
    let cc = miss.headers[header::CACHE_CONTROL].to_str().unwrap();
    assert!(cc.starts_with("public"), "{cc}");
    let keys = miss.headers["surrogate-key"].to_str().unwrap();
    assert!(
        keys.contains(&format!(
            "obj:core.article:{}",
            post["id"].as_str().unwrap()
        )),
        "{keys}"
    );
    let hit = app.get(&path).await;
    assert_eq!(x_cache(&hit), "HIT");
    assert_eq!(hit.body, miss.body);

    // Conditional GET.
    let req = Request::builder()
        .uri(&path)
        .header(header::IF_NONE_MATCH, &etag)
        .body(Body::empty())
        .unwrap();
    let res = app.send(req).await;
    assert_eq!(res.status, StatusCode::NOT_MODIFIED);
    assert!(res.body.is_empty());

    // A signed-in visitor bypasses the cache, and their page isn't stored.
    for _ in 0..2 {
        let res = app.call(Method::GET, &path, Some(&s), None).await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(x_cache(&res), "BYPASS");
        assert_eq!(
            res.headers[header::CACHE_CONTROL].to_str().unwrap(),
            "private, no-store"
        );
    }
    // Even an invalid session cookie never gets a cached page.
    let req = Request::builder()
        .uri(&path)
        .header(header::COOKIE, "cms_session=not-a-session")
        .body(Body::empty())
        .unwrap();
    assert_eq!(x_cache(&app.send(req).await), "BYPASS");
    // Anonymous visitors still get the cached copy.
    assert_eq!(x_cache(&app.get(&path).await), "HIT");

    // Search pages (user input) and 404s are never cached.
    for p in ["/search?q=cached", "/?s=cached", "/no-such-page"] {
        app.get(p).await;
        let res = app.get(p).await;
        assert_ne!(x_cache(&res), "HIT", "{p}");
    }
    // POST to a public path isn't cached either.
    let res = app.call(Method::POST, &path, None, None).await;
    assert_ne!(x_cache(&res), "HIT");
}

#[tokio::test]
async fn publish_unpublish_and_trash_never_leave_a_stale_page() {
    let app = cached_app("pcache_publish").await;
    let s = app.admin().await;
    let about = create(
        &app,
        &s,
        "core.page",
        json!({"title": "About us", "status": "published"}),
    )
    .await;
    let about_path = about["path"].as_str().unwrap().to_string();
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Fresh news", "published_at": "2025-03-04T05:06:07Z"}),
    )
    .await;
    let html = warm(&app, "/").await;
    assert!(!html.contains("Fresh news"), "a draft isn't listed");
    warm(&app, &about_path).await;

    // Publish: the home list shows it on the very next request (the write
    // barrier waits for this node's invalidations).
    let post = patch(&app, &s, &post, json!({"status": "published"})).await;
    let res = app.get("/").await;
    assert_ne!(x_cache(&res), "HIT");
    assert!(res.text().contains("Fresh news"));
    // No unrelated entries are evicted: the page doesn't list articles.
    assert_eq!(x_cache(&app.get(&about_path).await), "HIT");

    let path = post["path"].as_str().unwrap().to_string();
    warm(&app, &path).await;
    warm(&app, "/").await;
    // An edit shows at once on the article and in the list.
    patch(&app, &s, &post, json!({"title": "Fresher news"})).await;
    assert!(app.get(&path).await.text().contains("Fresher news"));
    assert!(app.get("/").await.text().contains("Fresher news"));

    // Unpublish: the article is gone and off the list.
    warm(&app, &path).await;
    warm(&app, "/").await;
    patch(&app, &s, &post, json!({"status": "draft"})).await;
    assert_eq!(app.get(&path).await.status, StatusCode::NOT_FOUND);
    assert!(!app.get("/").await.text().contains("Fresher news"));

    // Trash.
    let post = patch(&app, &s, &post, json!({"status": "published"})).await;
    warm(&app, &path).await;
    warm(&app, "/").await;
    let res = app
        .call(Method::DELETE, &item_url(&post), Some(&s), None)
        .await;
    assert!(res.status.is_success(), "{}", res.text());
    assert_eq!(app.get(&path).await.status, StatusCode::NOT_FOUND);
    assert!(!app.get("/").await.text().contains("Fresher news"));

    // A write outside HTTP (a module, a job, SQL): seen through NOTIFY in < 1 s.
    warm(&app, &about_path).await;
    sqlx::query("UPDATE obj_core_page SET title = 'About them' WHERE id = $1::uuid")
        .bind(about["id"].as_str().unwrap())
        .execute(&app.state.pool)
        .await
        .unwrap();
    let took = eventually(&app, &about_path, |r| r.text().contains("About them")).await;
    eprintln!("[V] direct SQL write → fresh page in {took:?}");
}

#[tokio::test]
async fn scheduled_items_appear_when_due_and_when_the_scheduler_flips_them() {
    let app = cached_app("pcache_scheduled").await;
    let s = app.admin().await;
    let due = chrono::Utc::now() + chrono::Duration::milliseconds(1500);
    create(
        &app,
        &s,
        "core.article",
        json!({"title": "Coming soon", "status": "scheduled", "published_at": due.to_rfc3339()}),
    )
    .await;
    let html = warm(&app, "/").await;
    assert!(!html.contains("Coming soon"));
    // Visitors see a scheduled item from `published_at`, before the job runs:
    // the cache must not hide it.
    while chrono::Utc::now() < due {
        let res = app.get("/").await;
        assert!(!res.text().contains("Coming soon"));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let res = app.get("/").await;
    assert!(res.text().contains("Coming soon"), "{}", x_cache(&res));
    warm(&app, "/").await;
    // The scheduler job flips the status without an HTTP write.
    let n = cms_core::objects::publish_due(&app.state, chrono::Utc::now())
        .await
        .unwrap();
    assert_eq!(n, 1);
    eventually(&app, "/", |r| {
        r.text().contains("Coming soon") && x_cache(r) != "HIT"
    })
    .await;
}

#[tokio::test]
async fn menus_terms_settings_and_redirects_invalidate() {
    let app = cached_app("pcache_shared").await;
    let s = app.admin().await;
    let cat = app
        .call(
            Method::POST,
            "/api/v1/terms/core.category",
            Some(&s),
            Some(json!({"name": "Travel"})),
        )
        .await
        .json();
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "On the road", "status": "published", "published_at": "2025-01-01T00:00:00Z", "categories": [cat["id"]]}),
    )
    .await;
    let path = post["path"].as_str().unwrap().to_string();
    let page = create(
        &app,
        &s,
        "core.page",
        json!({"title": "Contact", "status": "published"}),
    )
    .await;

    // Menus: assigning one replaces the default navigation everywhere.
    warm(&app, &path).await;
    let menu = app
        .call(
            Method::POST,
            "/api/v1/menus",
            Some(&s),
            Some(json!({"name": "Main", "items": [{"kind": "url", "label": "Elsewhere", "url": "https://example.org/"}]})),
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
    assert!(app.get(&path).await.text().contains("Elsewhere"));
    // A menu item pointing at a page follows the page's title.
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/menus/{}", menu["id"].as_str().unwrap()),
            Some(&s),
            Some(json!({"version": 1, "items": [{"kind": "object", "type": "core.page", "target": page["id"]}]})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(app.get(&path).await.text().contains(">Contact<"));
    warm(&app, &path).await;
    patch(&app, &s, &page, json!({"title": "Write to us"})).await;
    assert!(app.get(&path).await.text().contains(">Write to us<"));

    // Terms: renaming the category shows on the article and its archive.
    warm(&app, &path).await;
    warm(&app, "/category/travel").await;
    let res = app
        .call(
            Method::PATCH,
            &format!(
                "/api/v1/terms/core.category/{}",
                cat["id"].as_str().unwrap()
            ),
            Some(&s),
            Some(json!({"name": "Journeys"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(app.get(&path).await.text().contains("Journeys"));
    assert!(
        app.get("/category/travel")
            .await
            .text()
            .contains("Journeys")
    );

    // Settings (outside HTTP): the site title is on every page.
    warm(&app, &path).await;
    cms_core::settings::set(&app.state.pool, "site.title", &json!("Renamed Site"))
        .await
        .unwrap();
    eventually(&app, &path, |r| r.text().contains("Renamed Site")).await;

    // Redirects: a 404 is never cached, so a new rule applies at once.
    assert_eq!(app.get("/old-contact").await.status, StatusCode::NOT_FOUND);
    let res = app
        .call(
            Method::POST,
            "/api/v1/redirects",
            Some(&s),
            Some(json!({"source": "/old-contact", "target": "/contact"})),
        )
        .await;
    assert!(res.status.is_success(), "{}", res.text());
    assert_eq!(
        app.get("/old-contact").await.status,
        StatusCode::MOVED_PERMANENTLY
    );
}

#[tokio::test]
async fn theme_switch_release_swap_and_domain_change_drop_cached_pages() {
    let app = cached_app("pcache_swap").await;
    let s = app.admin().await;
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Swapped", "status": "published", "published_at": "2025-01-01T00:00:00Z"}),
    )
    .await;
    let path = post["path"].as_str().unwrap().to_string();
    let html = warm(&app, &path).await;
    assert!(html.contains("skip-link"), "the default theme rendered it");

    // Theme switch / release swap: the live extensions change.
    let live = app.state.active();
    app.state.extensions.store(Arc::new(Extensions {
        runtime: live.runtime.clone(),
        registry: live.registry.clone(),
        types: live.types.clone(),
        renderer: Arc::new(cms_core::public::PlaceholderRenderer),
        theme_dir: None,
        release: live.release.clone(),
        metrics: live.metrics.clone(),
    }));
    let res = app.get(&path).await;
    assert_ne!(x_cache(&res), "HIT");
    assert!(
        !res.text().contains("skip-link"),
        "the new theme rendered it"
    );
    // And back.
    app.state.extensions.store(live);
    assert!(app.get(&path).await.text().contains("skip-link"));

    // A domain change (the settings and domain_changes writes).
    warm(&app, &path).await;
    app.step_up(&s).await;
    let res = app
        .call(
            Method::POST,
            "/api/v1/site/domain-change",
            Some(&s),
            Some(json!({"from": "http://old.example"})),
        )
        .await;
    assert!(res.status.is_success(), "{}", res.text());
    assert_ne!(x_cache(&app.get(&path).await), "HIT");
}

#[tokio::test]
async fn a_lost_listener_bypasses_the_cache_until_it_reconnects() {
    let app = cached_app("pcache_lost").await;
    let s = app.admin().await;
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Listener", "status": "published", "published_at": "2025-01-01T00:00:00Z"}),
    )
    .await;
    let path = post["path"].as_str().unwrap().to_string();
    warm(&app, &path).await;
    // Kill the LISTEN connection; a write made meanwhile is never notified.
    let killed: i64 = sqlx::query_scalar(
        r#"SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity
            WHERE query = 'LISTEN "cms_cache:' || current_schema() || '"'"#,
    )
    .fetch_one(&app.state.pool)
    .await
    .unwrap();
    assert_eq!(killed, 1);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.state.cache.active() {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    sqlx::query("UPDATE obj_core_article SET title = 'Missed' WHERE id = $1::uuid")
        .bind(post["id"].as_str().unwrap())
        .execute(&app.state.pool)
        .await
        .unwrap();
    // Whether or not it has reconnected yet, the old page is never served.
    let res = app.get(&path).await;
    assert!(res.text().contains("Missed"), "{}", x_cache(&res));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.state.cache.active() {
        assert!(Instant::now() < deadline, "the listener didn't reconnect");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let html = warm(&app, &path).await;
    assert!(html.contains("Missed"));
}

/// Sets a CSP: a fresh nonce per request when `nonce`, else a static one.
struct CspRenderer {
    nonce: bool,
    n: std::sync::atomic::AtomicU64,
}

impl cms_core::public::Renderer for CspRenderer {
    fn render<'a>(
        &'a self,
        _state: &'a cms_core::AppState,
        _page: cms_core::public::Page,
    ) -> cms_core::public::RenderFuture<'a> {
        Box::pin(async move {
            use axum::response::IntoResponse;
            let n = self.n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let csp = if self.nonce {
                format!("default-src 'self'; script-src 'self' 'nonce-n{n}'")
            } else {
                "default-src 'self'; script-src 'self' /_theme/app.abc123.js".to_string()
            };
            let mut r = axum::response::Html(format!("<p>render {n}</p>")).into_response();
            r.headers_mut().insert(
                header::CONTENT_SECURITY_POLICY,
                axum::http::HeaderValue::from_str(&csp).unwrap(),
            );
            r.headers_mut()
                .insert("x-theme", axum::http::HeaderValue::from_static("islands"));
            Ok(r)
        })
    }
}

async fn csp_app(name: &str, nonce: bool) -> TestApp {
    let renderer = Arc::new(CspRenderer {
        nonce,
        n: Default::default(),
    });
    let app = setup_with_renderer(name, Some(renderer)).await;
    Caches::enable(&app.state);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.state.cache.active() {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    app
}

#[tokio::test]
async fn pages_with_a_csp_nonce_are_never_shared_and_headers_replay_exactly() {
    let app = csp_app("pcache_nonce", true).await;
    let a = app.get("/").await;
    let b = app.get("/").await;
    assert_eq!(a.status, StatusCode::OK);
    assert_eq!(x_cache(&b), "BYPASS");
    let csp = |r: &Res| {
        r.headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .to_string()
    };
    assert_ne!(csp(&a), csp(&b), "every visitor gets their own nonce");
    assert_ne!(a.body, b.body);

    let app = csp_app("pcache_static_csp", false).await;
    let miss = app.get("/").await;
    let hit = app.get("/").await;
    assert_eq!(x_cache(&miss), "MISS");
    assert_eq!(x_cache(&hit), "HIT");
    assert_eq!(hit.body, miss.body);
    for name in [
        header::CONTENT_SECURITY_POLICY.as_str(),
        "x-theme",
        "content-type",
    ] {
        assert_eq!(hit.headers.get(name), miss.headers.get(name), "{name}");
    }
}
