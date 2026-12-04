//! E14-08: after importing the M5 fixture site, no imported content links to
//! the old host in any form (https, http, www, protocol-relative, uploads),
//! except what stays external on purpose.
mod common;

use std::path::Path;

use cms_core::auth::Role;
use cms_core::import::{self, Options};
use common::setup;
use regex::Regex;

#[tokio::test]
async fn no_link_to_the_old_host_remains() {
    let app = setup("url_rewrite_site").await;
    app.user("admin@example.com", Role::Admin).await;
    let site = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/wp-site");
    let (_, report) = import::run_local(
        &app.state,
        None,
        &site.join("site.xml"),
        Some(&site.join("uploads")),
        Options::default(),
    )
    .await
    .expect("import");
    assert!(report.counts["posts"] >= 200);

    // Every stored content row, as JSON text: bodies, sections, ext, SEO, terms.
    let mut rows: Vec<(String, String)> = Vec::new();
    for table in [
        "obj_core_article",
        "obj_core_page",
        "terms",
        "media",
        "redirects",
    ] {
        let q = format!("SELECT coalesce(t.slug, '') || '', to_jsonb(t)::text FROM {table} t");
        let q = if table == "media" || table == "redirects" {
            format!("SELECT '', to_jsonb(t)::text FROM {table} t")
        } else {
            q
        };
        let found: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(q))
            .fetch_all(&app.state.pool)
            .await
            .unwrap_or_default();
        rows.extend(
            found
                .into_iter()
                .map(|(slug, j)| (format!("{table}:{slug}"), j)),
        );
    }
    assert!(rows.len() > 250, "{} rows", rows.len());
    let old = Regex::new(r"(?i)(https?:)?//(www\.)?fixture\.example\.test").unwrap();
    let left: Vec<String> = rows
        .iter()
        .filter_map(|(name, json)| {
            old.find(json).map(|m| {
                let start = m.start().saturating_sub(60);
                format!("{name}: …{}…", &json[start..(m.end() + 40).min(json.len())])
            })
        })
        .collect();
    assert!(
        left.is_empty(),
        "{} rows still link to the old host:\n{}",
        left.len(),
        left.join("\n")
    );
}
