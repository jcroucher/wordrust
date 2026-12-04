//! M7 (E16b-04, E16b-05, E16b-07): a theme converted from Twenty Twenty-Five
//! renders every route, with its tree sections, its menus and its own fonts.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;

use axum::http::{Method, StatusCode};
use cms_theme::ThemeRenderer;
use common::{Session, TestApp, setup_with_renderer};
use serde_json::{Value, json};

fn doc(text: &str) -> Value {
    json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": text}]}]})
}

async fn create(app: &TestApp, s: &Session, ty: &str, body: Value) -> Value {
    let res = app
        .call(
            Method::POST,
            &format!("/api/v1/objects/{ty}"),
            Some(s),
            Some(body),
        )
        .await;
    assert!(res.status.is_success(), "{}", res.text());
    res.json()
}

#[tokio::test]
async fn a_converted_twenty_twenty_five_renders_every_route() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("warn")
        .with_test_writer()
        .try_init();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/themes/twentytwentyfive");
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("tt5");
    cms_themeconv::convert_block_theme(&src, &out, &Default::default()).unwrap();
    let app = setup_with_renderer(
        "converted_tt5",
        Some(Arc::new(ThemeRenderer::load(&out).unwrap())),
    )
    .await;
    let s = app.admin().await;

    let cat = app
        .call(
            Method::POST,
            "/api/v1/terms/core.category",
            Some(&s),
            Some(json!({"name": "Travel", "description": "Trips and walks."})),
        )
        .await
        .json();
    let post = create(
        &app,
        &s,
        "core.article",
        json!({
            "title": "Walking the coast", "status": "published", "body": doc("Sand & sea."),
            "categories": [cat["id"]]
        }),
    )
    .await;
    let page = create(
        &app,
        &s,
        "core.page",
        json!({"title": "About us", "status": "published", "body": doc("Who we are.")}),
    )
    .await;
    let no_title = create(&app, &s, "core.page", json!({
        "title": "Landing", "status": "published", "body": doc("Just the content."), "template": "no-title"
    })).await;

    let get = |path: String| {
        let app = &app;
        async move {
            let res = app.get(&path).await;
            (res.status, res.text())
        }
    };
    let (status, home) = get("/".into()).await;
    assert_eq!(status, StatusCode::OK);
    for needle in [
        r#"<header class="wp-header" data-cms-id="part/header">"#,
        r#"<p class="site-title"><a href="/" rel="home" aria-current="page">"#,
        r#"<nav class="t-nav t-nav--horizontal" aria-label="Main">"#,
        r#"<h1 class="t-heading t-align-left">Blog</h1>"#,
        r#"data-cms-id="home/query-1""#,
        "Walking the coast",
        r#"<footer class="wp-footer" data-cms-id="part/footer">"#,
        "Designed with <a href=\"https://wordpress.org\"",
    ] {
        assert!(home.contains(needle), "home lacks {needle}:\n{home}");
    }
    let (status, article) = get(post["path"].as_str().unwrap().into()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        article.contains(
            r#"<h1 class="wp-post-title" data-cms-id="article/post-title-1">Walking the coast</h1>"#
        ),
        "{article}"
    );
    assert!(article.contains("Sand &amp; sea."));
    assert!(article.contains(r#"href="/category/travel">Travel</a>"#));
    let (_, about) = get(page["path"].as_str().unwrap().into()).await;
    assert!(
        about
            .contains(r#"<h1 class="wp-post-title" data-cms-id="page/post-title-1">About us</h1>"#),
        "{about}"
    );
    let (_, landing) = get(no_title["path"].as_str().unwrap().into()).await;
    assert!(
        landing.contains("Just the content.") && !landing.contains("wp-post-title"),
        "{landing}"
    );
    let (status, archive) = get("/category/travel".into()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        archive.contains("<span class=\"wp-query-title__label\">Category:</span> Travel"),
        "{archive}"
    );
    assert!(archive.contains("Trips and walks."));
    let (status, search) = get("/search?q=coast".into()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(search.contains("Results for “coast”"), "{search}");
    assert!(search.contains(r#"<form class="t-search" role="search""#));
    let (status, missing) = get("/no-such-page".into()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(missing.contains("Page not found"), "{missing}");

    // No section failed to render anywhere.
    for (name, html) in [
        ("home", &home),
        ("article", &article),
        ("page", &about),
        ("archive", &archive),
        ("search", &search),
        ("404", &missing),
    ] {
        assert!(
            !html.contains("failed:"),
            "{name}: a section failed\n{html}"
        );
        assert!(
            !html.contains("style=\""),
            "{name}: an inline style would break the CSP"
        );
    }

    // The stylesheet: tokens, tree utilities, the converted styles, and the
    // theme's own fonts, served from the site.
    let start = home.find("<link rel=\"stylesheet\" href=\"").unwrap() + 29;
    let href = &home[start..start + home[start..].find('"').unwrap()];
    let css = app.get(href).await.text();
    assert!(css.contains("--color-accent-3: #503AA8;"));
    assert!(css.contains(".t-pt-50 { padding-top: var(--space-50); }"));
    let font = css
        .split("url(\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();
    assert!(
        font.starts_with("/_theme/Manrope-VariableFont_wght.") && font.ends_with(".woff2"),
        "{font}"
    );
    let res = app.get(&font).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["content-type"], "font/woff2");
    assert!(
        !css.contains("fonts.googleapis") && !css.contains("https://"),
        "no remote fonts"
    );
}
