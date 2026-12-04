//! E03-13: Postgres full-text search over the generated `search` column.
//! Results are ranked (title matches, weight A, above body matches, B), the
//! rank cursor pages without gaps or repeats, the GIN index does the matching,
//! and a search over 10k seeded articles stays inside the §7 budget.

mod common;

use std::time::Instant;

use axum::http::{Method, StatusCode};
use cms_core::objects::rest::{self, RestQuery, Visibility};
use common::{TestApp, setup};
use serde_json::{Value, json};

fn doc(text: &str) -> Value {
    json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": text}]}]})
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

async fn titles(t: &TestApp, path: &str) -> (Vec<String>, Value) {
    let res = t.get(path).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let body = res.json();
    let titles = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap().to_string())
        .collect();
    (titles, body)
}

#[tokio::test]
async fn results_are_ranked_and_the_rank_cursor_pages_cleanly() {
    let t = setup("search_rank").await;
    let admin = t.admin().await;
    for (title, body, status) in [
        (
            "Practice notes",
            "Scales for the saxophone, once.",
            "published",
        ),
        ("Saxophone tips", "Reeds and breathing.", "published"),
        ("Band night", "Saxophone and more saxophone.", "published"),
        ("Draft about saxophone", "Not public yet.", "draft"),
        ("Unrelated", "Gardening in autumn.", "published"),
    ] {
        let res = t
            .call(
                Method::POST,
                "/api/v1/content/core.article",
                Some(&admin),
                Some(json!({ "title": title, "body": doc(body), "status": status })),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    }

    let (found, body) = titles(&t, "/api/v1/content/core.article?search=saxophone").await;
    // Title hit (weight A) first, then two body hits (B), then one.
    assert_eq!(found, ["Saxophone tips", "Band night", "Practice notes"]);
    let ranks: Vec<f64> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["search_rank"].as_f64().unwrap())
        .collect();
    assert!(ranks.windows(2).all(|w| w[0] >= w[1]), "{ranks:?}");

    // websearch syntax: quoted phrases and exclusions.
    let (found, _) = titles(
        &t,
        &format!(
            "/api/v1/content/core.article?search={}",
            urlencode("saxophone -reeds")
        ),
    )
    .await;
    assert_eq!(found, ["Band night", "Practice notes"]);

    // Staff also find the draft.
    let res = t
        .call(
            Method::GET,
            "/api/v1/content/core.article?search=saxophone",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.json()["items"].as_array().unwrap().len(), 4);

    // One per page: the rank cursor walks the same order with no repeats.
    let mut walked = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let path = match &cursor {
            Some(c) => format!(
                "/api/v1/content/core.article?search=saxophone&per_page=1&cursor={}",
                urlencode(c)
            ),
            None => "/api/v1/content/core.article?search=saxophone&per_page=1".into(),
        };
        let (found, body) = titles(&t, &path).await;
        walked.extend(found);
        match body["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_string()),
            None => break,
        }
    }
    assert_eq!(walked, ["Saxophone tips", "Band night", "Practice notes"]);

    let res = t
        .get("/api/v1/content/core.article?search=saxophone&cursor=r1x~nope")
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// The cross-type search behind the public search page: published posts and
/// pages, best first, nothing private.
#[tokio::test]
async fn public_search_spans_types_and_hides_drafts() {
    let t = setup("search_public").await;
    let admin = t.admin().await;
    for (ty, title, status) in [
        ("core.article", "Saxophone tips", "published"),
        ("core.page", "Saxophone lessons", "published"),
        ("core.page", "Saxophone secrets", "draft"),
        ("core.article", "Cooking", "published"),
    ] {
        let res = t
            .call(
                Method::POST,
                &format!("/api/v1/content/{ty}"),
                Some(&admin),
                Some(json!({ "title": title, "status": status })),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    }
    let hits = rest::search_public(&t.state, "saxophone", 10, 0)
        .await
        .unwrap();
    let mut found: Vec<(&str, &str)> = hits
        .iter()
        .map(|h| (h["type"].as_str().unwrap(), h["title"].as_str().unwrap()))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            ("core.article", "Saxophone tips"),
            ("core.page", "Saxophone lessons")
        ]
    );
    assert!(
        hits.iter()
            .all(|h| h["path"].is_string() && h["rank"].is_f64())
    );
    assert!(
        rest::search_public(&t.state, "   ", 10, 0)
            .await
            .unwrap()
            .is_empty()
    );
}

/// Seeds `n` published articles straight into the table (the write path would
/// take minutes for 10k): every 5th mentions "jazz", every 500th "saxophone".
async fn seed(t: &TestApp, n: i64) {
    sqlx::query(
        "INSERT INTO obj_core_article
                (id, status, translation_group, title, slug, published_at, search_text)
         SELECT gen_random_uuid(), 'published', gen_random_uuid(),
                'Post ' || i, 'post-' || i, now() - (i || ' minutes')::interval,
                'Notes on music and the city, part ' || i || '.'
                || CASE WHEN i % 5 = 0 THEN ' An evening of jazz.' ELSE '' END
                || CASE WHEN i % 500 = 0 THEN ' A saxophone solo.' ELSE '' END
           FROM generate_series(1, $1) AS i",
    )
    .bind(n)
    .execute(&t.state.pool)
    .await
    .unwrap();
    sqlx::query("ANALYZE obj_core_article")
        .execute(&t.state.pool)
        .await
        .unwrap();
}

fn plan_nodes(plan: &Value, out: &mut Vec<(String, String)>) {
    if let Some(node) = plan.get("Node Type").and_then(Value::as_str) {
        let index = plan
            .get("Index Name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        out.push((node.to_string(), index.to_string()));
    }
    for child in plan
        .get("Plans")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        plan_nodes(child, out);
    }
}

#[tokio::test]
async fn ten_thousand_articles_use_the_gin_index_within_budget() {
    let t = setup("search_10k").await;
    seed(&t, 10_000).await;

    let query = RestQuery {
        search: Some("saxophone".into()),
        per_page: Some(20),
        ..RestQuery::default()
    };
    let explain = rest::explain_list(&t.state, "core.article", &query, Visibility::Public, false)
        .await
        .unwrap();
    let mut nodes = Vec::new();
    plan_nodes(&explain[0]["Plan"], &mut nodes);
    assert!(
        nodes
            .iter()
            .any(|(n, i)| n == "Bitmap Index Scan" && i == "obj_core_article_search_idx"),
        "expected a GIN index scan: {nodes:?}"
    );
    assert!(!nodes.iter().any(|(n, _)| n == "Seq Scan"), "{nodes:?}");

    // Ranked results for a term in 2,000 of the 10,000 rows.
    let jazz = RestQuery {
        search: Some("jazz".into()),
        per_page: Some(20),
        ..RestQuery::default()
    };
    let page = rest::list_rest(&t.state, "core.article", &jazz, Visibility::Public)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 20);
    assert!(page.next_cursor.is_some());

    // Database time of the generated SQL (what the reference box budget is about),
    // and the whole in-process request for information.
    let mut db_ms = Vec::new();
    for _ in 0..30 {
        let e = rest::explain_list(&t.state, "core.article", &jazz, Visibility::Public, true)
            .await
            .unwrap();
        db_ms.push(e[0]["Execution Time"].as_f64().unwrap());
    }
    db_ms.sort_by(f64::total_cmp);
    let db_p95 = db_ms[db_ms.len() * 95 / 100 - 1];
    let mut req = Vec::new();
    for _ in 0..30 {
        let start = Instant::now();
        let res = t
            .get("/api/v1/content/core.article?search=jazz&per_page=20")
            .await;
        assert_eq!(res.status, StatusCode::OK);
        req.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    req.sort_by(f64::total_cmp);
    let req_p95 = req[req.len() * 95 / 100 - 1];
    println!("10k search p95: database {db_p95:.2} ms, request {req_p95:.2} ms (debug build)");
    assert!(db_p95 <= 20.0, "database p95 {db_p95:.2} ms");
}
