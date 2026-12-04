//! The query-plan gate (E15-07) on the perf seed: every generated query shape
//! passes, and the two regressions it exists for fail it with the query and
//! plan printed.
mod common;

use cms_core::objects::plan_gate::{self, GateConfig};
use cms_core::perf::{self, SeedConfig};

async fn seeded(name: &str) -> common::TestApp {
    let app = common::setup(name).await;
    let report = perf::seed(
        &app.state,
        &SeedConfig {
            articles: 6_000,
            pages: 300,
            users: 50,
            categories: 30,
            tags: 60,
        },
    )
    .await
    .unwrap();
    eprintln!(
        "[V] seeded {} articles in {:.1} s",
        report.article_paths.len(),
        report.seconds
    );
    app
}

#[tokio::test]
async fn every_generated_query_shape_passes_the_gate() {
    let app = seeded("plan_gate_ok").await;
    let report = plan_gate::run(&app.state, &GateConfig::default())
        .await
        .unwrap();
    assert!(report.checked.len() >= 20, "{:?}", report.checked);
    let failures: Vec<String> = report.violations.iter().map(|v| v.to_string()).collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[tokio::test]
async fn a_dropped_index_and_an_order_by_on_a_text_alias_fail_the_gate() {
    let app = seeded("plan_gate_bad").await;
    // Fixture regressions: the route table loses its primary key, and the
    // article table its public listing index.
    sqlx::raw_sql(
        "ALTER TABLE routes DROP CONSTRAINT routes_pkey;
         DROP INDEX obj_core_article_public_listing_idx;
         ANALYZE routes; ANALYZE obj_core_article",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    let report = plan_gate::run(&app.state, &GateConfig::default())
        .await
        .unwrap();
    let lookup: Vec<_> = report
        .violations
        .iter()
        .filter(|v| v.shape.ends_with("routes.lookup"))
        .collect();
    assert!(!lookup.is_empty(), "{:#?}", report.checked);
    let printed = lookup[0].to_string();
    assert!(printed.contains("Seq Scan on routes"), "{printed}");
    assert!(
        printed.contains("FROM routes WHERE locale = $1 AND path = $2"),
        "{printed}"
    );
    assert!(
        printed.contains("\"Node Type\""),
        "the plan is printed: {printed}"
    );
    let newest: Vec<String> = report
        .violations
        .iter()
        .filter(|v| v.shape == "core.article public.list.newest")
        .map(|v| v.rule.clone())
        .collect();
    assert!(
        newest.iter().any(|r| r.starts_with("Sort over")),
        "{newest:?}"
    );

    // S6's bug: an unqualified ORDER BY that binds to a text output alias.
    let bad = plan_gate::explain_sql(
        &app.state,
        "s6.order_by_alias",
        "SELECT t.id, to_char(t.published_at, 'YYYY-MM-DD') AS published_at
           FROM obj_core_article t WHERE t.status = $1
          ORDER BY published_at DESC LIMIT 20",
        &["published"],
    )
    .await
    .unwrap();
    let rows = plan_gate::table_rows(&app.state).await.unwrap();
    let violations = plan_gate::check(&bad, &rows, &GateConfig::default());
    assert!(
        violations.iter().any(|v| v.rule.starts_with("Sort over")),
        "{violations:#?}"
    );
    // The same query ordered by the column walks the index.
    let good = plan_gate::explain_sql(
        &app.state,
        "s6.order_by_column",
        "SELECT t.id, to_char(t.published_at, 'YYYY-MM-DD') AS published_at
           FROM obj_core_article t WHERE t.status = $1
          ORDER BY t.published_at DESC LIMIT 20",
        &["published"],
    )
    .await
    .unwrap();
    let violations = plan_gate::check(&good, &rows, &GateConfig::default());
    assert!(violations.is_empty(), "{violations:#?}");
}
