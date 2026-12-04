//! The `term-list` section's load (E14-06): terms with the number of items
//! anonymous visitors may see. Drafts never count, and a term only drafts use
//! isn't listed, so a public page reveals nothing unpublished.
mod common;

use axum::http::{Method, StatusCode};
use cms_core::objects::batch::{self, Load, Payload};
use common::setup;
use serde_json::json;

#[tokio::test]
async fn counts_only_public_items() {
    let app = setup("term_list_public").await;
    let s = app.admin().await;
    let mut conn = app.state.pool.acquire().await.unwrap();
    let open = cms_core::terms::ensure(&mut conn, "core.category", "", "Open", "", None)
        .await
        .unwrap();
    let secret = cms_core::terms::ensure(&mut conn, "core.category", "", "Secret", "", None)
        .await
        .unwrap();
    drop(conn);
    for (title, status, cats) in [
        ("Live one", "published", vec![open.id]),
        ("Live two", "published", vec![open.id]),
        ("A draft", "draft", vec![open.id, secret.id]),
    ] {
        let res = app
            .call(
                Method::POST,
                "/api/v1/objects/core.article",
                Some(&s),
                Some(json!({"title": title, "status": status, "categories": cats})),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    }
    let loaded = batch::load(
        &app.state,
        &[Load::TaxonomyTerms {
            taxonomy: "core.category".into(),
            limit: 50,
        }],
    )
    .await
    .unwrap();
    let Payload::Items(items) = &loaded[0].payload else {
        panic!("items")
    };
    assert_eq!(
        items,
        &vec![json!({"name": "Open", "path": "/category/open", "count": 2})]
    );
    assert!(loaded[0].tags.contains(&"terms".to_string()));
}
