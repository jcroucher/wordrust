//! E03-13: the public search page (`/search?q=`, WordPress's `/?s=`) in the
//! default theme: ranked public results across posts and pages, escaped
//! input, pagination, and noindex.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;

use axum::http::{Method, StatusCode};
use cms_theme::ThemeRenderer;
use common::{TestApp, setup_with_renderer};
use serde_json::json;

async fn app(name: &str) -> TestApp {
    let theme = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default");
    let renderer = Arc::new(ThemeRenderer::load(&theme).unwrap());
    setup_with_renderer(name, Some(renderer)).await
}

#[tokio::test]
async fn search_page_lists_public_matches_best_first() {
    let t = app("theme_search").await;
    let admin = t.admin().await;
    for (ty, title, body, status) in [
        ("core.article", "Saxophone tips", "Reeds.", "published"),
        ("core.page", "Lessons", "We teach saxophone.", "published"),
        ("core.page", "Saxophone secrets", "Hidden.", "draft"),
        ("core.article", "Cooking", "Soup.", "published"),
    ] {
        let res = t
            .call(
                Method::POST,
                &format!("/api/v1/objects/{ty}"),
                Some(&admin),
                Some(json!({ "title": title, "status": status, "body": {"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": body}]}]} })),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    }

    let res = t.get("/search?q=saxophone").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let html = res.text();
    assert!(html.contains("Results for “saxophone”"), "{html}");
    // The header's nav lists pages too, so look inside the results only.
    let results = &html[html.find("search-results").expect("the section renders")..];
    let tips = results.find("Saxophone tips").expect("the post is listed");
    let lessons = results.find(">Lessons<").expect("the page is listed");
    assert!(tips < lessons, "the title match comes first");
    assert!(!html.contains("Saxophone secrets"), "drafts stay private");
    assert!(!html.contains("Cooking"));
    assert!(
        html.contains(r#"<meta name="robots" content="noindex"#),
        "{html}"
    );
    assert!(html.contains(r#"role="search""#));
    assert!(html.contains(r#"<label for="#));

    // WordPress links land on the same page.
    let res = t.get("/?s=saxophone").await;
    assert!(res.text().contains("Saxophone tips"));

    // No query: just the form. No match: a message.
    let empty = t.get("/search").await.text();
    assert!(empty.contains(r#"name="q""#) && !empty.contains("Nothing matched"));
    let none = t.get("/search?q=zither").await.text();
    assert!(none.contains("Nothing matched your search"));

    // The query is escaped wherever it's echoed.
    let evil = t
        .get("/search?q=%3Cscript%3Ealert(1)%3C%2Fscript%3E")
        .await
        .text();
    assert!(!evil.contains("<script>alert(1)"), "{evil}");
    assert!(evil.contains("&lt;script&gt;"));
}

#[tokio::test]
async fn search_results_paginate() {
    let t = app("theme_search_pages").await;
    let admin = t.admin().await;
    for i in 0..12 {
        let res = t
            .call(
                Method::POST,
                "/api/v1/objects/core.article",
                Some(&admin),
                Some(json!({ "title": format!("Jazz night {i}"), "status": "published" })),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED);
    }
    let first = t.get("/search?q=jazz").await.text();
    assert_eq!(first.matches("<article>").count(), 10);
    assert!(
        first.contains(r#"href="/search?q=jazz&amp;page=2""#),
        "{first}"
    );
    let second = t.get("/search?q=jazz&page=2").await.text();
    assert_eq!(second.matches("<article>").count(), 2);
    assert!(second.contains(r#"rel="prev""#));
}
