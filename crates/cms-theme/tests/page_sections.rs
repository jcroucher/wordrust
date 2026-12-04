//! Pages with a section-list body (E04-04): a page's own sections replace its
//! template's `body` section, rich-text pages still render, child pages and
//! template variants work, writes are checked against the theme, and the page
//! and fragment caches never serve stale or another page's sections.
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

fn theme(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../themes")
        .join(name)
}

async fn app(name: &str, cached: bool) -> TestApp {
    let renderer = Arc::new(ThemeRenderer::load(&theme("default")).unwrap());
    let app = setup_with_renderer(name, Some(renderer)).await;
    if cached {
        Caches::enable(&app.state);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !app.state.cache.active() {
            assert!(Instant::now() < deadline, "the cache listener didn't start");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    app
}

fn doc(text: &str) -> Value {
    json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": text}]}]})
}

async fn create(app: &TestApp, s: &Session, body: Value) -> Value {
    let res = app
        .call(
            Method::POST,
            "/api/v1/objects/core.page",
            Some(s),
            Some(body),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()
}

async fn patch(app: &TestApp, s: &Session, item: &Value, mut body: Value) -> (StatusCode, Value) {
    let url = format!("/api/v1/objects/core.page/{}", item["id"].as_str().unwrap());
    let current = app.call(Method::GET, &url, Some(s), None).await.json();
    body["version"] = current["version"].clone();
    let res = app.call(Method::PATCH, &url, Some(s), Some(body)).await;
    (res.status, res.json())
}

fn three_sections() -> Value {
    json!([
        {"id": "intro", "type": "hero", "settings": {
            "heading": "Art by the water", "text": "Talks & workshops",
            "button_label": "See what's on", "button_link": "/events"}},
        {"id": "story", "type": "text", "settings": {
            "heading": "Our story",
            "body": {"type": "doc", "content": [
                {"type": "paragraph", "content": [{"type": "text", "text": "Founded in 1990."}]},
                {"type": "legacyHtml", "attrs": {"html": "<script>alert(1)</script><b>kept</b>"}}
            ]}}},
        {"id": "rest", "type": "richtext-body"}
    ])
}

fn pos(html: &str, needle: &str) -> usize {
    html.find(needle)
        .unwrap_or_else(|| panic!("no {needle:?} in the page"))
}

#[tokio::test]
async fn a_page_with_three_sections_renders_them_in_place_of_its_body() {
    let app = app("psec_render", false).await;
    let s = app.admin().await;
    let page = create(
        &app,
        &s,
        json!({"title": "About us", "status": "published", "body": doc("The rich-text body."),
               "sections": three_sections()}),
    )
    .await;
    assert_eq!(page["sections"], three_sections(), "stored as sent");
    let res = app.get("/about-us").await;
    assert_eq!(res.status, StatusCode::OK);
    let html = res.text();
    // In order, after the entry header (still the one h1) and before the footer.
    // A page's sections are addressed as `page:<id>/<section>` (E16a-01).
    let id = page["id"].as_str().unwrap();
    let h1 = pos(&html, "<h1>About us</h1>");
    let hero = pos(&html, &format!("data-cms-id=\"page:{id}/intro\""));
    let text = pos(&html, &format!("data-cms-id=\"page:{id}/story\""));
    let body = pos(&html, &format!("data-cms-id=\"page:{id}/rest\""));
    let footer = pos(&html, "class=\"site-footer");
    assert!(
        h1 < hero && hero < text && text < body && body < footer,
        "{html}"
    );
    assert_eq!(html.matches("<h1").count(), 1);
    assert!(
        html.contains("<h2 id=\"page-intro-title\" class=\"hero__title\">Art by the water</h2>")
    );
    assert!(
        html.contains("Talks &amp; workshops"),
        "text settings are escaped"
    );
    assert!(html.contains("<a class=\"button\" href=\"/events\">See what&#x27;s on</a>"));
    // Rich-text settings render through cms-richtext: sanitised HTML.
    assert!(html.contains("<p>Founded in 1990.</p>"));
    assert!(html.contains("<b>kept</b>"));
    assert!(!html.contains("<script>alert(1)"), "{html}");
    // A Body section places the rich-text body among the sections.
    assert!(html.contains("<p>The rich-text body.</p>"));
    // The page JSON the templates get never carries the section ASTs.
    assert!(!html.contains("legacyHtml"));
}

#[tokio::test]
async fn rich_text_pages_child_routes_and_template_variants_still_work() {
    let app = app("psec_compat", false).await;
    let s = app.admin().await;
    // No sections (and an empty list): the rich-text body renders as before.
    let parent = create(
        &app,
        &s,
        json!({"title": "Parent", "status": "published", "body": doc("Plain body."), "sections": []}),
    )
    .await;
    let html = app.get("/parent").await.text();
    assert!(html.contains("<p>Plain body.</p>"));
    assert!(html.contains("data-cms-id=\"page/body\""));
    let child = create(
        &app,
        &s,
        json!({"title": "Child", "status": "published", "parent": parent["id"],
               "sections": [{"id": "hi", "type": "hero", "settings": {"heading": "Hello child"}}]}),
    )
    .await;
    assert_eq!(child["path"], "/parent/child");
    let res = app.get("/parent/child").await;
    assert_eq!(res.status, StatusCode::OK);
    let html = res.text();
    assert!(html.contains("Hello child"));
    assert!(
        !html.contains("data-cms-id=\"page/body\""),
        "the sections replace body"
    );
    assert!(html.contains("<header class=\"entry-header container\""));
    // Switching the template changes the layout around the same sections.
    let (status, _) = patch(&app, &s, &child, json!({"template": "full-width"})).await;
    assert_eq!(status, StatusCode::OK);
    let html = app.get("/parent/child").await.text();
    assert!(
        html.contains("<header class=\"entry-header container wide\""),
        "{html}"
    );
    assert!(html.contains("Hello child"));
}

#[tokio::test]
async fn sections_are_checked_against_the_theme_on_save() {
    let app = app("psec_validate", false).await;
    let s = app.admin().await;
    for (sections, needle) in [
        (
            json!([{"id": "a", "type": "carousel"}]),
            "no \"carousel\" section",
        ),
        (
            json!([{"id": "a", "type": "site-header"}]),
            "can't be used on a page",
        ),
        (
            json!([{"id": "a", "type": "post-list"}]),
            "can't be used on a page",
        ),
        (
            json!([{"id": "a", "type": "hero", "settings": {"style": "neon"}}]),
            "not an option",
        ),
        (
            json!([{"id": "a", "type": "hero", "settings": {"button_link": "javascript:x"}}]),
            "site path",
        ),
        (
            json!([{"id": "a", "type": "hero", "settings": {"colour": "red"}}]),
            "unknown setting",
        ),
        (
            json!([{"id": "a", "type": "text", "settings": {"body": "<p>raw</p>"}}]),
            "rich-text document",
        ),
        (json!([{"id": "A", "type": "hero"}]), "give it an id"),
        (json!({"id": "a"}), "list of sections"),
    ] {
        let res = app
            .call(
                Method::POST,
                "/api/v1/objects/core.page",
                Some(&s),
                Some(json!({"title": "Bad", "sections": sections})),
            )
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{sections}");
        let msg = res.json()["error"]["fields"]["sections"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(msg.contains(needle), "{sections}: {msg}");
    }
    // Updates are checked too; null clears the list.
    let page = create(
        &app,
        &s,
        json!({"title": "Fine", "sections": [{"id": "a", "type": "hero"}]}),
    )
    .await;
    let (status, _) = patch(
        &app,
        &s,
        &page,
        json!({"sections": [{"id": "a", "type": "nope"}]}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, body) = patch(&app, &s, &page, json!({"sections": null})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn the_section_list_for_the_editor() {
    let app = app("psec_types", false).await;
    let admin = app.admin().await;
    let res = app
        .call(
            Method::GET,
            "/api/v1/appearance/sections",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let body = res.json();
    let types: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        types,
        [
            "richtext-body",
            "term-list",
            "form",
            "hero",
            "latest-posts",
            "text"
        ],
        "main-region sections pages may use, by name"
    );
    let hero = &body["items"][3];
    assert_eq!(hero["name"], "Hero");
    let style = hero["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "style")
        .unwrap();
    assert_eq!(style["type"], "select");
    assert_eq!(style["options"], json!(["tinted", "plain"]));
    assert_eq!(style["label"], "Background");
    assert!(
        body["colors"]
            .as_array()
            .unwrap()
            .contains(&json!("accent"))
    );
    // Editors use it; authors (no pages) and anonymous visitors don't.
    app.user("ed@example.com", Role::Editor).await;
    let ed = app.login("ed@example.com").await;
    let res = app
        .call(Method::GET, "/api/v1/appearance/sections", Some(&ed), None)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    app.user("au@example.com", Role::Author).await;
    let au = app.login("au@example.com").await;
    let res = app
        .call(Method::GET, "/api/v1/appearance/sections", Some(&au), None)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = app
        .call(Method::GET, "/api/v1/appearance/sections", None, None)
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn cached_pages_follow_section_edits_and_never_share_fragments() {
    let app = app("psec_cache", true).await;
    let s = app.admin().await;
    let a = create(
        &app,
        &s,
        json!({"title": "Page A", "status": "published",
               "sections": [{"id": "top", "type": "hero", "settings": {"heading": "Heading A"}},
                            {"id": "more", "type": "text", "settings": {"body": doc("Text A")}}]}),
    )
    .await;
    // Same section ids, other settings: its own fragments.
    create(
        &app,
        &s,
        json!({"title": "Page B", "status": "published",
               "sections": [{"id": "top", "type": "hero", "settings": {"heading": "Heading B"}},
                            {"id": "more", "type": "text", "settings": {"body": doc("Text B")}}]}),
    )
    .await;
    for _ in 0..2 {
        let a_html = app.get("/page-a").await.text();
        let b_html = app.get("/page-b").await.text();
        assert!(a_html.contains("Heading A") && a_html.contains("<p>Text A</p>"));
        assert!(b_html.contains("Heading B") && b_html.contains("<p>Text B</p>"));
        assert!(!a_html.contains("Heading B") && !b_html.contains("Text A"));
    }
    let hit = app.get("/page-a").await;
    assert_eq!(
        hit.headers.get("x-cache").and_then(|v| v.to_str().ok()),
        Some("HIT")
    );
    // Editing the sections: the next anonymous view is fresh.
    let (status, body) = patch(
        &app,
        &s,
        &a,
        json!({"sections": [{"id": "more", "type": "text", "settings": {"body": doc("Text A, edited")}},
                            {"id": "top", "type": "hero", "settings": {"heading": "Heading A2"}}]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let html = app.get("/page-a").await.text();
    assert!(html.contains("Heading A2"), "stale page");
    assert!(html.contains("<p>Text A, edited</p>"), "stale rich text");
    assert!(
        pos(&html, "Text A, edited") < pos(&html, "Heading A2"),
        "the new order"
    );
}

#[tokio::test]
async fn a_section_the_theme_no_longer_has_is_skipped_not_fatal() {
    let app = app("psec_stale_type", false).await;
    let s = app.admin().await;
    let page = create(
        &app,
        &s,
        json!({"title": "Old", "status": "published",
               "sections": [{"id": "keep", "type": "hero", "settings": {"heading": "Still here"}}]}),
    )
    .await;
    // As if written under another theme (or before a theme switch).
    let id: uuid::Uuid = page["id"].as_str().unwrap().parse().unwrap();
    sqlx::query(
        "UPDATE obj_core_page SET ext = jsonb_set(ext, '{sections}', $2::jsonb), version = version + 1 WHERE id = $1",
    )
    .bind(id)
    .bind(json!([{"id": "gone", "type": "carousel"},
                 {"id": "keep", "type": "hero", "settings": {"heading": "Still here"}}]))
    .execute(&app.state.pool)
    .await
    .unwrap();
    let res = app.get("/old").await;
    assert_eq!(res.status, StatusCode::OK);
    let html = res.text();
    assert!(html.contains("Still here"));
    assert!(!html.contains("page-gone"));
}
