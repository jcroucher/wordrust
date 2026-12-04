//! M6 visual editor, server side: the draft store, its validation and the
//! preview canvas (E16a-03, E16a-04).
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::{Method, StatusCode, header};
use cms_core::auth::Role;
use cms_theme::ThemeRenderer;
use common::{Session, TestApp, setup_with_renderer};
use serde_json::{Value, json};

fn default_theme() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default")
}

async fn app(name: &str) -> TestApp {
    let renderer = Arc::new(ThemeRenderer::load(&default_theme()).unwrap());
    setup_with_renderer(name, Some(renderer)).await
}

fn home_with_hero(heading: &str) -> String {
    json!({"sections": [
        {"id": "header", "type": "site-header"},
        {"id": "welcome", "type": "hero", "settings": {"heading": heading}},
        {"id": "posts", "type": "post-list", "settings": {"heading": "Latest posts", "count": 10}},
        {"id": "footer", "type": "site-footer"}
    ]})
    .to_string()
}

const OVERRIDES: &str = r#"{"format": 1, "overrides": {
  "home/welcome": {"base": {"padding-block": "{space.6}"}, "md": {"text-align": "center"}}
}}"#;

async fn put_draft(app: &TestApp, s: &Session, files: Value, revision: Option<i32>) -> common::Res {
    let mut body = json!({ "files": files });
    if let Some(r) = revision {
        body["revision"] = json!(r);
    }
    app.call(Method::PUT, "/api/v1/editor/draft", Some(s), Some(body))
        .await
}

fn stylesheet_href(html: &str) -> String {
    let start = html.find("<link rel=\"stylesheet\" href=\"").unwrap() + 29;
    html[start..start + html[start..].find('"').unwrap()].to_string()
}

#[tokio::test]
async fn a_draft_is_validated_stored_and_previewed_without_touching_the_live_site() {
    let app = app("editor_draft").await;
    let s = app.admin().await;

    let res = app
        .call(Method::GET, "/api/v1/editor", Some(&s), None)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let body = res.json();
    assert!(body["draft"].is_null());
    let view = &body["view"];
    assert_eq!(view["theme"]["id"], "default");
    assert_eq!(view["templates"]["home"]["sections"][1]["id"], "posts");
    assert!(
        view["types"]["sections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["type"] == "hero")
    );
    assert_eq!(
        view["breakpoints"][0],
        json!({"name": "md", "width": "768px"})
    );
    assert!(
        view["properties"]
            .as_array()
            .unwrap()
            .contains(&json!("padding-block"))
    );
    assert!(view["live_files"]["templates/home.json"].is_string());
    assert!(view["stylesheet"].as_str().unwrap().starts_with("/_theme/"));

    // Save a draft: a new section and an override for it.
    let res = put_draft(
        &app,
        &s,
        json!({"templates/home.json": home_with_hero("Hello from the draft"), "overrides.json": OVERRIDES}),
        Some(0),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let saved = res.json();
    assert_eq!(saved["draft"]["revision"], 1);
    assert_eq!(saved["draft"]["stale"], false);
    assert_eq!(
        saved["view"]["templates"]["home"]["sections"][1]["id"],
        "welcome"
    );
    let stylesheet = saved["view"]["stylesheet"].as_str().unwrap().to_string();
    assert!(
        stylesheet.starts_with("/_cms/editor/asset/"),
        "{stylesheet}"
    );

    // The canvas shows the draft, never cached or indexed…
    let res = app
        .call(Method::GET, "/_cms/editor/preview/home", Some(&s), None)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(res.headers["x-robots-tag"], "noindex, nofollow");
    let html = res.text();
    assert!(html.contains("Hello from the draft"));
    assert!(html.contains(r#"data-cms-id="home/welcome""#));
    assert_eq!(stylesheet_href(&html), stylesheet);
    let css = app.call(Method::GET, &stylesheet, Some(&s), None).await;
    assert_eq!(css.status, StatusCode::OK);
    assert!(
        css.text()
            .contains(":root [data-cms-id=\"home/welcome\"] { padding-block: var(--space-6); }")
    );

    // …and the live site doesn't change.
    let live = app.get("/").await.text();
    assert!(!live.contains("Hello from the draft"));
    assert!(stylesheet_href(&live).starts_with("/_theme/"));
    assert_eq!(app.get(&stylesheet).await.status, StatusCode::UNAUTHORIZED);

    // The draft is in the database: a fresh GET returns it.
    let body = app
        .call(Method::GET, "/api/v1/editor", Some(&s), None)
        .await
        .json();
    assert_eq!(body["draft"]["revision"], 1);
    assert_eq!(
        body["view"]["templates"]["home"]["sections"][1]["settings"]["heading"],
        "Hello from the draft"
    );

    // An invalid draft isn't saved; the stored one is kept.
    let res = put_draft(
        &app,
        &s,
        json!({"overrides.json": r##"{"format": 1, "overrides": {"home/welcome": {"base": {"color": "#f00"}}}}"##}),
        Some(1),
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );
    let msg = res.text();
    assert!(
        msg.contains("overrides.json") && msg.contains("colour tokens"),
        "{msg}"
    );
    let res = put_draft(&app, &s, json!({"sections/hero.jinja": "x"}), Some(1)).await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );
    let body = app
        .call(Method::GET, "/api/v1/editor", Some(&s), None)
        .await
        .json();
    assert_eq!(body["draft"]["revision"], 1);

    // Another tab saved first: 409.
    let res = put_draft(
        &app,
        &s,
        json!({"templates/home.json": home_with_hero("Second")}),
        Some(7),
    )
    .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(
        res.json()["error"]["code"],
        "draft_changed",
        "{}",
        res.text()
    );

    // A draft started before another release is stale.
    sqlx::query("UPDATE theme_drafts SET base_release = 'older'")
        .execute(&app.state.pool)
        .await
        .unwrap();
    let body = app
        .call(Method::GET, "/api/v1/editor", Some(&s), None)
        .await
        .json();
    assert_eq!(body["draft"]["stale"], true);

    // Saving the live files back leaves nothing to keep: the draft goes.
    let live_home = std::fs::read_to_string(default_theme().join("templates/home.json")).unwrap();
    let res = put_draft(&app, &s, json!({"templates/home.json": live_home}), None).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(res.json()["draft"].is_null());

    // Discard.
    put_draft(&app, &s, json!({"overrides.json": OVERRIDES}), None).await;
    let res = app
        .call(Method::DELETE, "/api/v1/editor/draft", Some(&s), None)
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let body = app
        .call(Method::GET, "/api/v1/editor", Some(&s), None)
        .await
        .json();
    assert!(body["draft"].is_null());
}

#[tokio::test]
async fn only_admins_use_the_editor() {
    let app = app("editor_admins").await;
    app.user("editor@example.com", Role::Editor).await;
    let s = app.login("editor@example.com").await;
    for (method, path) in [
        (Method::GET, "/api/v1/editor"),
        (Method::GET, "/_cms/editor/preview/home"),
    ] {
        let res = app.call(method.clone(), path, Some(&s), None).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }
    let res = put_draft(&app, &s, json!({"overrides.json": OVERRIDES}), None).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(
        app.get("/_cms/editor/preview/home").await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn each_template_previews_with_a_page_that_uses_it() {
    let app = app("editor_samples").await;
    let s = app.admin().await;
    let doc = json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Body text."}]}]});
    for (ty, title) in [
        ("core.page", "Visit us"),
        ("core.article", "A post to preview"),
    ] {
        let res = app
            .call(
                Method::POST,
                &format!("/api/v1/objects/{ty}"),
                Some(&s),
                Some(json!({"title": title, "status": "published", "body": doc})),
            )
            .await;
        assert!(res.status.is_success(), "{}", res.text());
    }
    for (template, needle) in [
        ("home", "A post to preview"),
        ("article", "<h1>A post to preview</h1>"),
        ("page", "<h1>Visit us</h1>"),
        ("page.full-width", "<h1>Visit us</h1>"),
        ("search", "Search"),
        ("404", "Page not found"),
    ] {
        let res = app
            .call(
                Method::GET,
                &format!("/_cms/editor/preview/{template}"),
                Some(&s),
                None,
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{template}");
        assert!(res.text().contains(needle), "{template}: {}", res.text());
    }
    // The full-width variant renders its own template.
    let html = app
        .call(
            Method::GET,
            "/_cms/editor/preview/page.full-width",
            Some(&s),
            None,
        )
        .await
        .text();
    assert!(
        html.contains(r#"data-cms-id="page.full-width/entry""#),
        "{html}"
    );
    // No archive yet: a note, not an error.
    let html = app
        .call(Method::GET, "/_cms/editor/preview/archive", Some(&s), None)
        .await
        .text();
    assert!(html.contains("can't be previewed"), "{html}");
}
