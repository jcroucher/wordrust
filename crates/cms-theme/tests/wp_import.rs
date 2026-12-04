//! E14-06 with the real theme: the M5 fixture site imported, its WordPress
//! dynamic blocks rendering as live sections and its synced pattern inlined.

#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;

use axum::http::StatusCode;
use cms_core::auth::Role;
use cms_core::import::{self, Options};
use cms_theme::ThemeRenderer;
use common::{TestApp, setup_with_renderer};
use serde_json::Value;

async fn imported(name: &str) -> TestApp {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let renderer = Arc::new(ThemeRenderer::load(&root.join("themes/default")).unwrap());
    let app = setup_with_renderer(name, Some(renderer)).await;
    app.user("admin@example.com", Role::Admin).await;
    let site = root.join("fixtures/wp-site");
    import::run_local(
        &app.state,
        None,
        &site.join("site.xml"),
        Some(&site.join("uploads")),
        Options::default(),
    )
    .await
    .expect("import");
    app
}

async fn object(app: &TestApp, table: &str, slug: &str, ty: &str) -> Value {
    let id: uuid::Uuid = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM {table} WHERE slug = $1"
    )))
    .bind(slug)
    .fetch_one(&app.state.pool)
    .await
    .unwrap();
    cms_core::objects::get(&app.state, ty, id).await.unwrap()
}

#[tokio::test]
async fn dynamic_blocks_become_live_sections() {
    let app = imported("wp_import_sections").await;

    // The Archive Hub page: its text, then one section per dynamic block.
    let hub = object(&app, "obj_core_page", "archive-hub", "core.page").await;
    let kinds: Vec<&str> = hub["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["text", "latest-posts", "term-list", "term-list", "text"],
        "{:#}",
        hub["sections"]
    );

    let res = app.get("/archive-hub").await;
    assert_eq!(res.status, StatusCode::OK);
    let html = res.text();
    assert!(
        html.contains("Everything we have written"),
        "the text before the blocks"
    );
    assert!(html.contains("class=\"latest-posts container\""));
    // Five newest posts, linked, with dates (the block's displayPostDate).
    assert_eq!(html.matches("class=\"latest-posts container\"").count(), 1);
    assert!(html.contains("<time datetime="));
    assert!(
        html.contains("href=\"/category/news\""),
        "categories list links the archive"
    );
    assert!(html.contains("class=\"term-cloud\""), "the tag cloud");
    // The synced pattern at the end is inlined, not a placeholder.
    assert!(html.contains("Moving from WordPress?"));
    assert!(!html.contains("listed content live"));

    // A post gets sections too (core.article v3).
    let post = object(&app, "obj_core_article", "dynamic-blocks", "core.article").await;
    let kinds: Vec<&str> = post["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["type"].as_str().unwrap())
        .collect();
    // Its missing-plugin block after the list stays as (reported) text.
    assert_eq!(kinds, ["text", "latest-posts", "text"]);
    let path = post["path"].as_str().unwrap().to_string();
    let res = app.get(&path).await;
    assert_eq!(res.status, StatusCode::OK, "{path}");
    assert!(res.text().contains("class=\"latest-posts container\""));

    // The Home page's synced pattern, inlined into its body.
    let home = object(&app, "obj_core_page", "home", "core.page").await;
    assert!(home["body"].to_string().contains("Moving from WordPress?"));
}

/// E14-12: with the dump, WordPress's static front page and posts page carry
/// over: `/` is the Home page, `/home` redirects there, `/blog` lists posts.
#[tokio::test]
async fn reading_settings_come_from_the_dump() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let renderer = Arc::new(ThemeRenderer::load(&root.join("themes/default")).unwrap());
    let app = setup_with_renderer("wp_import_reading", Some(renderer)).await;
    app.user("admin@example.com", Role::Admin).await;
    let site = root.join("fixtures/wp-site");
    let (_, report) = import::run_local_with(
        &app.state,
        None,
        &site.join("site.xml"),
        Some(&site.join("uploads")),
        Some(&site.join("site.sql")),
        Options::default(),
    )
    .await
    .expect("import");
    assert_eq!(
        report.counts.get("front_page"),
        Some(&1),
        "{:?}",
        report.counts
    );
    assert_eq!(report.counts.get("posts_page"), Some(&1));
    let identity = cms_core::site_settings::identity(&app.state).await.unwrap();
    let home = object(&app, "obj_core_page", "home", "core.page").await;
    assert_eq!(
        identity.front_page.map(|i| i.to_string()),
        home["id"].as_str().map(str::to_string)
    );

    let res = app.get("/").await;
    assert_eq!(res.status, StatusCode::OK);
    let html = res.text();
    assert!(
        html.contains("<title>Fixture Site – A WordPress site for import tests</title>"),
        "{html}"
    );
    assert_eq!(app.get("/home").await.status, StatusCode::MOVED_PERMANENTLY);
    let blog = app.get("/blog").await;
    assert_eq!(blog.status, StatusCode::OK);
    assert!(blog.text().contains("<title>Blog – Fixture Site</title>"));
    // With a static front page, the post-list URLs go to the posts page.
    for (from, to) in [
        ("/author/eddie/", "/blog"),
        ("/2023/", "/blog"),
        ("/page/2/", "/blog?page=2"),
        ("/?page=2", "/blog?page=2"),
    ] {
        let res = app.get(from).await;
        assert_eq!(
            (res.status, res.location()),
            (StatusCode::MOVED_PERMANENTLY, to),
            "{from}"
        );
    }
    let page2 = app.get("/blog?page=2").await;
    assert_eq!(page2.status, StatusCode::OK);
    assert!(
        page2
            .text()
            .contains("<title>Blog – Page 2 – Fixture Site</title>")
    );
    // A Cyrillic address, as a browser sends it: the export links the page
    // as `?page_id=`, but WordPress serves it there too.
    let res = app.get("/%D0%BE-%D0%BD%D0%B0%D1%81/").await;
    assert_eq!(res.status, StatusCode::MOVED_PERMANENTLY);
    let to = res.location().to_string();
    let res = app.get(&to).await;
    assert_eq!(res.status, StatusCode::OK, "{to}");
    assert!(res.text().contains("Мы делаем быстрые сайты."));
}
