//! E14-12: a static front page (WordPress's "Your homepage displays: a static
//! page") in the default theme: `/` renders the chosen page, titled as the
//! home page; its own address redirects to `/`; the posts page lists the
//! latest posts at its address. Settings validate the choice.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;

use axum::http::{Method, StatusCode};
use cms_theme::ThemeRenderer;
use common::{Session, TestApp, setup_with_renderer};
use serde_json::{Value, json};

async fn app(name: &str) -> TestApp {
    let theme = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default");
    let renderer = Arc::new(ThemeRenderer::load(&theme).unwrap());
    setup_with_renderer(name, Some(renderer)).await
}

async fn create(t: &TestApp, s: &Session, ty: &str, title: &str) -> Value {
    let res = t
        .call(
            Method::POST,
            &format!("/api/v1/objects/{ty}"),
            Some(s),
            Some(json!({ "title": title, "status": "published" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()
}

#[tokio::test]
async fn front_page_and_posts_page() {
    let t = app("theme_front_page").await;
    let admin = t.admin().await;
    let settings =
        |body: Value| t.call(Method::PATCH, "/api/v1/settings", Some(&admin), Some(body));
    let res = settings(json!({"site": {"title": "Harbour", "tagline": "Arts by the sea"}})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let home = create(&t, &admin, "core.page", "Welcome aboard").await;
    let blog = create(&t, &admin, "core.page", "Journal").await;
    create(&t, &admin, "core.article", "Opening night").await;

    // Latest posts at `/`, titled "Site – Tagline" as WordPress does.
    let html = t.get("/").await.text();
    assert!(
        html.contains("<title>Harbour – Arts by the sea</title>"),
        "{html}"
    );
    assert!(html.contains("Opening night"));

    // Bad choices are refused.
    let res = settings(json!({"site": {"front_page": "not-a-uuid"}})).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = settings(json!({"site": {"front_page": uuid::Uuid::new_v4().to_string()}})).await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );
    let res = settings(json!({"site": {"front_page": home["id"], "posts_page": home["id"]}})).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    let res = settings(json!({"site": {"front_page": home["id"], "posts_page": blog["id"]}})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let doc = res.json();
    assert_eq!(doc["site"]["front_page"], home["id"]);
    assert_eq!(doc["site"]["posts_page"], blog["id"]);

    // `/` is the page, titled and addressed as the home page.
    let res = t.get("/").await;
    assert_eq!(res.status, StatusCode::OK);
    let html = res.text();
    assert!(
        html.contains("<title>Harbour – Arts by the sea</title>"),
        "{html}"
    );
    assert!(html.contains("Welcome aboard"));
    let canonical = html
        .split(r#"rel="canonical" href=""#)
        .nth(1)
        .and_then(|r| r.split('"').next())
        .expect("a canonical");
    assert!(canonical.ends_with("://test.local/"), "{canonical}");
    // Its own address redirects home.
    let res = t.get(home["path"].as_str().unwrap()).await;
    assert_eq!(res.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(res.location(), "/");
    // The posts page lists the latest posts under its own title.
    let res = t.get(blog["path"].as_str().unwrap()).await;
    assert_eq!(res.status, StatusCode::OK);
    let html = res.text();
    assert!(html.contains("<title>Journal – Harbour</title>"), "{html}");
    assert!(html.contains("Opening night"));

    // Back to the latest posts.
    let res = settings(json!({"site": {"front_page": null, "posts_page": null}})).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(t.get("/").await.text().contains("Opening night"));
    assert_eq!(
        t.get(home["path"].as_str().unwrap()).await.status,
        StatusCode::OK
    );

    // Paged-list redirects never point off-site, however the path is escaped.
    for evil in [
        "/%5Cevil.example/page/2/",
        "/%5C%5Cevil.example/page/2/",
        "/%09/evil.example/page/2/",
        "//evil.example/page/2/",
    ] {
        let res = t.get(evil).await;
        if res.status == StatusCode::MOVED_PERMANENTLY {
            let to = res.location();
            assert!(
                to.starts_with('/') && !to.starts_with("//") && !to.contains('\\'),
                "{evil} → {to}"
            );
        }
    }
}
