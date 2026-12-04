//! E04-13: the domain change flow. After the move, a 100-post fixture has no
//! internal link to the old host left (checked by crawling every public
//! page), the old host answers 301 to the same path on the new base, and the
//! rewrite resumes from its cursor after an interruption.

#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::domain;
use cms_core::jobs::worker::{Worker, WorkerConfig};
use cms_theme::ThemeRenderer;
use common::{TestApp, setup_with_renderer};
use regex::Regex;
use serde_json::{Value, json};

const OLD: &str = "https://old.example";

/// The default theme renders the rich text the crawler checks.
async fn setup(name: &str) -> TestApp {
    let theme = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default");
    let renderer = Arc::new(ThemeRenderer::load(&theme).unwrap());
    setup_with_renderer(name, Some(renderer)).await
}

/// A post body linking to the old host in every way rich text can: a link
/// mark, an image, a legacy HTML block (href and srcset), plus links that must
/// stay as they are.
fn body(i: usize) -> Value {
    json!({"type": "doc", "content": [
        {"type": "paragraph", "content": [
            {"type": "text", "text": "Read "},
            {"type": "text", "text": "the previous post", "marks": [{"type": "link", "attrs": {"href": format!("{OLD}/2026/09/post-{i}?ref=x#top")}}]},
            {"type": "text", "text": ", our partner "},
            {"type": "text", "text": "elsewhere", "marks": [{"type": "link", "attrs": {"href": "https://other.example/a"}}]},
            {"type": "text", "text": " and the old address written out: old.example."}
        ]},
        {"type": "image", "attrs": {"src": format!("http://old.example/media/{i}.png"), "alt": "A picture"}},
        {"type": "legacyHtml", "attrs": {"html": "<p><a href=\"//old.example/about\">About</a> <img src=\"https://old.example/a.png\" srcset=\"https://old.example/a.png 1x, https://cdn.example/a2.png 2x\" alt=\"\"></p><p><a href=\"https://old.example.evil/x\">not ours</a></p>"}}
    ]})
}

async fn post(t: &TestApp, s: &common::Session, title: &str, body: Value) -> Value {
    let res = t
        .call(
            Method::POST,
            "/api/v1/objects/core.article",
            Some(s),
            Some(json!({ "title": title, "body": body, "status": "published" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()
}

/// Every `href`, `src` and `srcset` URL in a page that points at `host`.
fn links_to(html: &str, host: &str) -> Vec<String> {
    let attr = Regex::new(r#"(?:href|src|srcset)="([^"]*)""#).unwrap();
    attr.captures_iter(html)
        .flat_map(|c| {
            c[1].split(',')
                .map(|u| u.trim().split(' ').next().unwrap_or("").to_string())
                .collect::<Vec<_>>()
        })
        .filter(|u| {
            let lower = u.to_ascii_lowercase();
            ["https://", "http://", "//"].iter().any(|p| {
                lower.strip_prefix(p).is_some_and(|rest| {
                    rest.strip_prefix(host)
                        .is_some_and(|r| r.is_empty() || r.starts_with(['/', '?', '#']))
                })
            })
        })
        .collect()
}

async fn get_with_host(t: &TestApp, host: &str, path: &str) -> common::Res {
    let req = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(header::HOST, host)
        .body(Body::empty())
        .unwrap();
    t.send(req).await
}

#[tokio::test]
async fn no_internal_link_to_the_old_domain_survives_and_the_old_host_redirects() {
    let t = setup("domain_change").await;
    let admin = t.admin().await;
    let mut posts = Vec::new();
    for i in 0..100 {
        let b = if i % 10 == 9 {
            json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "No links here."}]}]})
        } else {
            body(i)
        };
        posts.push(post(&t, &admin, &format!("Post {i}"), b).await);
    }
    // Before: the crawler finds old links.
    let path0 = posts[0]["path"].as_str().unwrap().to_string();
    let before = t.get(&path0).await.text();
    assert!(!links_to(&before, "old.example").is_empty(), "{before}");

    // The admin API needs a fresh step-up.
    let res = t
        .call(
            Method::POST,
            "/api/v1/site/domain-change",
            Some(&admin),
            Some(json!({ "from": OLD })),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.json()["error"]["code"], "step_up_required");
    let res = t
        .call(
            Method::POST,
            "/api/v1/auth/step-up",
            Some(&admin),
            Some(json!({ "password": common::PASSWORD })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    // The current address isn't a move.
    let res = t
        .call(
            Method::POST,
            "/api/v1/site/domain-change",
            Some(&admin),
            Some(json!({ "from": "http://test.local" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = t
        .call(
            Method::POST,
            "/api/v1/site/domain-change",
            Some(&admin),
            Some(json!({ "from": OLD })),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    let change_id: uuid::Uuid = res.json()["id"].as_str().unwrap().parse().unwrap();

    // The old host redirects at once, path and query kept.
    let res = get_with_host(&t, "old.example", &format!("{path0}?utm=1")).await;
    assert_eq!(res.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(res.location(), format!("http://test.local{path0}?utm=1"));
    let res = get_with_host(&t, "OLD.example", "/").await;
    assert_eq!(
        res.status,
        StatusCode::MOVED_PERMANENTLY,
        "hosts are case-insensitive"
    );
    // The current host and unknown hosts are served normally.
    assert_eq!(
        get_with_host(&t, "test.local", &path0).await.status,
        StatusCode::OK
    );
    assert_eq!(
        get_with_host(&t, "elsewhere.example", &path0).await.status,
        StatusCode::OK
    );

    // Interrupt after one batch, then let the worker (a "restart") finish:
    // nothing is scanned twice.
    assert!(!domain::run_batch(&t.state, change_id).await.unwrap());
    let mid = domain::get(&t.state.pool, change_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mid.status, "running");
    assert_eq!(mid.items_scanned, domain::BATCH);
    let worker = Worker::new(
        t.state.clone(),
        WorkerConfig {
            retry_base: Duration::ZERO,
            poll_interval: Duration::from_millis(10),
            ..WorkerConfig::default()
        },
    );
    let report = worker.tick().await.unwrap();
    assert_eq!(report.failed, 0, "{report:?}");
    let done = domain::get(&t.state.pool, change_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(done.status, "done");
    assert_eq!(done.items_scanned, 100, "every post once");
    assert_eq!(done.items_rewritten, 90);
    // Per post: link mark, image, legacy block.
    assert_eq!(done.links_rewritten, 90 * 3);

    // The crawl: no public page links to the old host.
    for p in &posts {
        let path = p["path"].as_str().unwrap();
        let res = t.get(path).await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        let left = links_to(&html, "old.example");
        assert!(left.is_empty(), "{path} still links to {left:?}");
    }
    let after = t.get(&path0).await.text();
    assert!(
        after.contains("http://test.local/2026/09/post-0?ref=x#top"),
        "{after}"
    );
    assert!(
        after.contains("https://other.example/a"),
        "other hosts untouched"
    );
    assert!(
        after.contains("https://old.example.evil/x"),
        "look-alike hosts untouched"
    );
    assert!(after.contains("https://cdn.example/a2.png 2x"));

    // Rewritten items have a new version; untouched ones don't.
    let rewritten = t
        .call(
            Method::GET,
            &format!(
                "/api/v1/objects/core.article/{}",
                posts[0]["id"].as_str().unwrap()
            ),
            Some(&admin),
            None,
        )
        .await
        .json();
    assert_eq!(rewritten["version"], 2);
    let untouched = t
        .call(
            Method::GET,
            &format!(
                "/api/v1/objects/core.article/{}",
                posts[9]["id"].as_str().unwrap()
            ),
            Some(&admin),
            None,
        )
        .await
        .json();
    assert_eq!(untouched["version"], 1);

    // One audit row records the change; the list shows its progress.
    let audits: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'site.domain_change'")
            .fetch_one(&t.state.pool)
            .await
            .unwrap();
    assert_eq!(audits, 1);
    let res = t
        .call(
            Method::GET,
            "/api/v1/site/domain-changes",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.json()["items"][0]["status"], "done");

    // Running it again is a no-op.
    let payload = serde_json::to_vec(&json!({ "change_id": change_id })).unwrap();
    domain::run_job(&t.state, &payload).await.unwrap();
    let again = domain::get(&t.state.pool, change_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.items_scanned, 100);
}

#[tokio::test]
async fn editors_cannot_change_the_domain() {
    let t = setup("domain_change_editor").await;
    t.user("editor@example.com", cms_core::auth::Role::Editor)
        .await;
    let s = t.login("editor@example.com").await;
    let res = t
        .call(
            Method::POST,
            "/api/v1/site/domain-change",
            Some(&s),
            Some(json!({ "from": OLD })),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_ne!(res.json()["error"]["code"], "step_up_required");
}
