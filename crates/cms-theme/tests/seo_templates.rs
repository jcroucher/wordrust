//! SEO title and description templates (E16c-04): a type's template from
//! the WordPress SEO plugin titles items without their own SEO title, as
//! text (escaped by the layout); an item's own SEO title wins.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;

use axum::http::{Method, StatusCode};
use cms_theme::ThemeRenderer;
use common::setup_with_renderer;
use serde_json::json;

#[tokio::test]
async fn a_types_template_titles_its_items() {
    let theme = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default");
    let t = setup_with_renderer(
        "theme_seo_templates",
        Some(Arc::new(ThemeRenderer::load(&theme).unwrap())),
    )
    .await;
    let admin = t.admin().await;
    let res = t
        .call(
            Method::PATCH,
            "/api/v1/settings",
            Some(&admin),
            Some(json!({"site": {"title": "Harbour"}})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    cms_core::settings::set(
        &t.state.pool,
        cms_core::site_settings::SEO_TEMPLATES,
        &json!({
            "separator": "|",
            "types": { "core.article": {
                "title": "{{ object.title }} {{ seo.separator }} {{ site.title }} {{ nope }}",
                "description": "All about {{ object.title }}.",
            }},
        }),
    )
    .await
    .unwrap();
    for (title, seo_title) in [
        ("Opening <night>", None),
        ("Own title", Some("Written by hand")),
    ] {
        let mut body = json!({ "title": title, "status": "published" });
        if let Some(s) = seo_title {
            body["seo_title"] = json!(s);
        }
        let res = t
            .call(
                Method::POST,
                "/api/v1/objects/core.article",
                Some(&admin),
                Some(body),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    }
    let list = t
        .call(
            Method::GET,
            "/api/v1/objects/core.article",
            Some(&admin),
            None,
        )
        .await
        .json();
    let path = |title: &str| {
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["title"] == title)
            .and_then(|i| i["path"].as_str())
            .unwrap()
            .to_string()
    };
    let html = t.get(&path("Opening <night>")).await.text();
    assert!(
        html.contains("<title>Opening &lt;night&gt; | Harbour</title>"),
        "{html}"
    );
    assert!(
        html.contains("content=\"All about Opening &lt;night&gt;.\""),
        "{html}"
    );
    let html = t.get(&path("Own title")).await.text();
    assert!(html.contains("<title>Written by hand</title>"), "{html}");
    // Pages have no template: the usual title.
    let res = t
        .call(
            Method::POST,
            "/api/v1/objects/core.page",
            Some(&admin),
            Some(json!({ "title": "About", "status": "published" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
    assert!(
        t.get("/about")
            .await
            .text()
            .contains("<title>About – Harbour</title>")
    );
}
