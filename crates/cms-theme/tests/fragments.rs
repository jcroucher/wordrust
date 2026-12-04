//! The fragment cache (E15-05): signed-in pages reuse public fragments, a
//! `per-user` fragment is never served to another user, a `per-role` one
//! never to another role, and a `public` section can't see who is viewing.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use cms_core::auth::Role;
use cms_core::cache::Caches;
use cms_theme::ThemeRenderer;
use common::{Session, TestApp, setup_with_renderer};
use serde_json::{Value, json};

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

/// The default theme plus personalised sections on the article template.
fn personal_theme(name: &str) -> PathBuf {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default");
    let dir = std::env::temp_dir().join("wordrust-test-themes").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&src, &dir);
    let section = |file: &str, cache: &str, body: &str| {
        std::fs::write(
            dir.join("sections").join(file),
            format!("{{#- schema\nname = \"{file}\"\ncache = \"{cache}\"\n-#}}\n{body}"),
        )
        .unwrap();
    };
    section(
        "who.jinja",
        "per-user",
        r#"<p class="who">{% if viewer.signed_in %}user {{ viewer.id }}{% else %}guest{% endif %}</p>"#,
    );
    section(
        "role.jinja",
        "per-role",
        r#"<p class="role">{% if viewer.signed_in %}role {{ viewer.role }}{% else %}guest{% endif %}</p>"#,
    );
    section(
        "leaky.jinja",
        "public",
        r#"<p class="leaky">{% if viewer.signed_in %}SIGNED-IN {{ viewer.id }}{% else %}public{% endif %}</p>"#,
    );
    // Declared public, but it reads the per-request CSP nonce.
    section(
        "nonced.jinja",
        "public",
        r#"<script nonce="{{ csp_nonce }}" class="nonced">void 0</script>"#,
    );
    std::fs::write(
        dir.join("templates/article.json"),
        json!({"sections": [
            {"id": "header", "type": "site-header"},
            {"id": "entry", "type": "article-header"},
            {"id": "who", "type": "who"},
            {"id": "role", "type": "role"},
            {"id": "leaky", "type": "leaky"},
            {"id": "nonced", "type": "nonced"},
            {"id": "body", "type": "richtext-body"},
            {"id": "footer", "type": "site-footer"}
        ]})
        .to_string(),
    )
    .unwrap();
    dir
}

async fn app(name: &str) -> TestApp {
    let renderer = Arc::new(ThemeRenderer::load(&personal_theme(name)).unwrap());
    let app = setup_with_renderer(name, Some(renderer)).await;
    Caches::enable(&app.state);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.state.cache.active() {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    app
}

async fn create(app: &TestApp, s: &Session, body: Value) -> Value {
    let res = app
        .call(
            Method::POST,
            "/api/v1/objects/core.article",
            Some(s),
            Some(body),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()
}

#[tokio::test]
async fn per_user_fragments_never_cross_users_and_public_ones_are_shared() {
    let app = app("frag_users").await;
    let admin = app.admin().await;
    let a_id = app.user("a@example.com", Role::Editor).await;
    let b_id = app.user("b@example.com", Role::Editor).await;
    let a = app.login("a@example.com").await;
    let b = app.login("b@example.com").await;
    let post = create(
        &app,
        &admin,
        json!({"title": "Personal", "status": "published", "published_at": "2025-01-01T00:00:00Z"}),
    )
    .await;
    let path = post["path"].as_str().unwrap().to_string();

    let a1 = app.call(Method::GET, &path, Some(&a), None).await;
    assert_eq!(a1.status, StatusCode::OK);
    let a1 = a1.text();
    assert!(a1.contains(&format!("user {a_id}")), "{a1}");
    assert!(a1.contains("role editor"));
    assert!(a1.contains("<p class=\"leaky\">public</p>"));
    let (public_hits, _) = app.state.cache.fragments.stats();
    let (user_hits, _) = app.state.cache.user_fragments.stats();

    // B gets their own per-user fragment, and A's public fragments.
    let b1 = app.call(Method::GET, &path, Some(&b), None).await.text();
    assert!(b1.contains(&format!("user {b_id}")), "{b1}");
    assert!(!b1.contains(&a_id.to_string()), "A's fragment leaked to B");
    assert!(b1.contains("role editor"));
    assert!(b1.contains("<p class=\"leaky\">public</p>"));
    let (public_hits_b, _) = app.state.cache.fragments.stats();
    assert!(
        public_hits_b > public_hits,
        "B reused the public (and per-role) fragments"
    );
    assert_eq!(app.state.cache.user_fragments.stats().0, user_hits);

    // A again: their per-user fragment comes from the cache.
    let a2 = app.call(Method::GET, &path, Some(&a), None).await.text();
    assert!(a2.contains(&format!("user {a_id}")));
    assert!(!a2.contains(&b_id.to_string()));
    assert!(app.state.cache.user_fragments.stats().0 > user_hits);

    // A different role gets a different per-role fragment.
    let admin_page = app
        .call(Method::GET, &path, Some(&admin), None)
        .await
        .text();
    assert!(admin_page.contains("role admin"), "{admin_page}");
    assert!(!admin_page.contains("role editor"));

    // An anonymous visitor sees the guest versions (and gets a cached page).
    let anon = app.get(&path).await.text();
    assert!(anon.contains("<p class=\"who\">guest</p>"));
    assert!(anon.contains("<p class=\"role\">guest</p>"));
    assert!(!anon.contains("user "));

    // Fragments that read the page follow its edits.
    let current = app
        .call(
            Method::GET,
            &format!(
                "/api/v1/objects/core.article/{}",
                post["id"].as_str().unwrap()
            ),
            Some(&admin),
            None,
        )
        .await
        .json();
    let res = app
        .call(
            Method::PATCH,
            &format!(
                "/api/v1/objects/core.article/{}",
                post["id"].as_str().unwrap()
            ),
            Some(&admin),
            Some(json!({"version": current["version"], "title": "Personal, edited"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let a3 = app.call(Method::GET, &path, Some(&a), None).await.text();
    assert!(a3.contains("<h1>Personal, edited</h1>"), "{a3}");
    assert!(a3.contains(&format!("user {a_id}")));
}

/// A section that reads `csp_nonce` is never fragment-cached, whatever its
/// declared cacheability: each response carries its own nonce, and it matches
/// the CSP header.
#[tokio::test]
async fn sections_that_read_the_csp_nonce_are_never_cached() {
    let app = app("frag_nonce").await;
    let admin = app.admin().await;
    let post = create(
        &app,
        &admin,
        json!({"title": "Nonced", "status": "published", "published_at": "2025-01-01T00:00:00Z"}),
    )
    .await;
    let path = post["path"].as_str().unwrap().to_string();
    let mut seen = Vec::new();
    for _ in 0..3 {
        // Signed in, so the whole page isn't cached and only fragments could be.
        let res = app.call(Method::GET, &path, Some(&admin), None).await;
        assert_eq!(res.status, StatusCode::OK);
        let csp = res.headers["content-security-policy"]
            .to_str()
            .unwrap()
            .to_string();
        let html = res.text();
        let start = html.find("<script nonce=\"").expect("the section rendered") + 15;
        let nonce = html[start..start + html[start..].find('"').unwrap()].to_string();
        assert!(!nonce.is_empty());
        assert!(
            csp.contains(&format!("'nonce-{nonce}'")),
            "{csp} vs {nonce}"
        );
        seen.push(nonce);
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 3, "a fresh nonce every time: {seen:?}");
}
