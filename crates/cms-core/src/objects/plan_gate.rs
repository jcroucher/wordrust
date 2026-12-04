//! The query-plan gate (E15-07, docs/performance.md §5): `EXPLAIN` every
//! generated query shape against the data in the database (run it on seed
//! data after `ANALYZE`) and fail on
//!
//! - a `Seq Scan` over a table with more than `seq_scan_rows` rows, and
//! - a `Sort` over more than `sort_rows` rows: a list that sorts instead of
//!   walking an index (S6's `ORDER BY published_at` bound to a `to_char(…)`
//!   output alias sorted 10k rows of text per request; a seq-scan rule alone
//!   misses it).
//!
//! A sort by search rank is exempt: relevance can't come from an index, so a
//! ranked search sorts its matches however it is written.
//!
//! The shapes are built by the same functions the requests use (the SQL is
//! not copied), with sample values taken from the data. The plans are custom
//! plans for those values.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use super::batch::{self, Load};
use super::read::{
    ListQuery, PublicListQuery, PublicOrder, push_admin_list, push_brief_select, push_get_public,
};
use super::rest::{self, RestQuery, Visibility};
use super::shape::Shape;
use crate::error::ApiResult;
use crate::routes::{self, LOCALE};
use crate::state::AppState;
use crate::terms;

/// Thresholds (docs/performance.md §5: start at 1,000 rows).
#[derive(Debug, Clone)]
pub struct GateConfig {
    pub seq_scan_rows: f64,
    pub sort_rows: f64,
    /// `(shape, relation)` pairs allowed to seq scan, with the reason.
    pub allow_seq_scan: Vec<(String, String, String)>,
}

impl Default for GateConfig {
    fn default() -> Self {
        Self {
            seq_scan_rows: 1000.0,
            sort_rows: 1000.0,
            allow_seq_scan: Vec::new(),
        }
    }
}

/// One explained query.
#[derive(Debug, Clone, Serialize)]
pub struct Explained {
    pub shape: String,
    pub sql: String,
    pub plan: Value,
}

/// A rule the plan broke.
#[derive(Debug, Clone, Serialize)]
pub struct Violation {
    pub shape: String,
    pub rule: String,
    pub sql: String,
    pub plan: Value,
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: {}\n  SQL: {}\n  plan: {}",
            self.shape,
            self.rule,
            self.sql,
            serde_json::to_string_pretty(&self.plan).unwrap_or_default()
        )
    }
}

/// The gate's result.
#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub checked: Vec<String>,
    pub violations: Vec<Violation>,
}

/// Explains every shape and checks the plans.
pub async fn run(state: &AppState, config: &GateConfig) -> ApiResult<Report> {
    let explained = explain_all(state).await?;
    let rows = table_rows(state).await?;
    let mut report = Report::default();
    for e in &explained {
        report.checked.push(e.shape.clone());
        report.violations.extend(check(e, &rows, config));
    }
    Ok(report)
}

/// Estimated rows per table in the current schema (`ANALYZE` first).
pub async fn table_rows(state: &AppState) -> ApiResult<HashMap<String, f64>> {
    let rows: Vec<(String, f32)> = sqlx::query_as(
        "SELECT c.relname::text, c.reltuples FROM pg_class c
          WHERE c.relnamespace = current_schema()::regnamespace AND c.relkind IN ('r', 'p')",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(name, n)| (name, f64::from(n)))
        .collect())
}

/// Checks one plan.
pub fn check(e: &Explained, rows: &HashMap<String, f64>, config: &GateConfig) -> Vec<Violation> {
    let mut out = Vec::new();
    let root = e.plan.get(0).and_then(|p| p.get("Plan")).unwrap_or(&e.plan);
    walk(root, &mut |node| {
        let kind = node.get("Node Type").and_then(Value::as_str).unwrap_or("");
        let estimated = node.get("Plan Rows").and_then(Value::as_f64).unwrap_or(0.0);
        if kind == "Seq Scan" {
            let rel = node
                .get("Relation Name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let size = rows.get(rel).copied().unwrap_or(0.0);
            let allowed = config
                .allow_seq_scan
                .iter()
                .any(|(s, r, _)| s == &e.shape && r == rel);
            if size > config.seq_scan_rows && !allowed {
                out.push(Violation {
                    shape: e.shape.clone(),
                    rule: format!(
                        "Seq Scan on {rel} ({size:.0} rows > {:.0})",
                        config.seq_scan_rows
                    ),
                    sql: e.sql.clone(),
                    plan: e.plan.clone(),
                });
            }
        }
        let key = node.get("Sort Key").cloned().unwrap_or(Value::Null);
        // Relevance can't come from an index: ranking sorts every match
        // (bounded by how selective the search is, E03-13).
        let by_rank = key.to_string().contains("ts_rank");
        if kind == "Sort" && estimated > config.sort_rows && !by_rank {
            out.push(Violation {
                shape: e.shape.clone(),
                rule: format!(
                    "Sort over {estimated:.0} rows > {:.0} (key {key})",
                    config.sort_rows
                ),
                sql: e.sql.clone(),
                plan: e.plan.clone(),
            });
        }
    });
    out
}

fn walk(node: &Value, f: &mut impl FnMut(&Value)) {
    f(node);
    for child in node
        .get("Plans")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        walk(child, f);
    }
}

/// `EXPLAIN (FORMAT JSON)` of a builder whose SQL starts with the prefix.
async fn explain(
    state: &AppState,
    shape: impl Into<String>,
    mut q: QueryBuilder<Postgres>,
) -> ApiResult<Explained> {
    let sql = q.sql().as_str().trim_start_matches(PREFIX).to_string();
    let plan: Value = q.build_query_scalar().fetch_one(&state.pool).await?;
    Ok(Explained {
        shape: shape.into(),
        sql,
        plan,
    })
}

const PREFIX: &str = "EXPLAIN (FORMAT JSON) ";

/// Explains a raw statement with text binds.
pub async fn explain_sql(
    state: &AppState,
    shape: &str,
    sql: &str,
    binds: &[&str],
) -> ApiResult<Explained> {
    let full = format!("{PREFIX}{sql}");
    let mut q = sqlx::query_scalar::<_, Value>(sqlx::AssertSqlSafe(full));
    for b in binds {
        q = q.bind(b.to_string());
    }
    let plan = q.fetch_one(&state.pool).await?;
    Ok(Explained {
        shape: shape.into(),
        sql: sql.to_string(),
        plan,
    })
}

/// Every generated query shape, explained with sample values from the data.
pub async fn explain_all(state: &AppState) -> ApiResult<Vec<Explained>> {
    let types = state.types();
    let mut out = Vec::new();
    let mut batch_search = String::from("lorem");
    for ty in types.content_types() {
        let shape = Shape::of(ty);
        let id = ty.id.as_str();
        let sample: Option<(Uuid, Option<String>, String)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT t.id, r.path, to_jsonb(t) ->> 'title' FROM {} t
               LEFT JOIN routes r ON r.target_id = t.id AND r.kind = 'object'
              ORDER BY t.published_at DESC NULLS LAST LIMIT 1",
                shape.table
            )))
            .fetch_optional(&state.pool)
            .await?;
        let sample_id = sample.as_ref().map_or_else(Uuid::nil, |s| s.0);
        // A selective search: the first two words of a real title.
        let sample_search = sample
            .as_ref()
            .map(|s| s.2.split_whitespace().take(2).collect::<Vec<_>>().join(" "))
            .unwrap_or_else(|| "lorem".into());
        if sample.is_some() && ty.id == "core.article" {
            batch_search = sample_search.clone();
        }

        let mut q = QueryBuilder::new(PREFIX);
        push_get_public(&mut q, ty, sample_id);
        out.push(explain(state, format!("{id} public.get"), q).await?);

        let mut lists: Vec<(&str, PublicListQuery)> = vec![(
            "public.list.newest",
            PublicListQuery {
                limit: 11,
                ..Default::default()
            },
        )];
        lists.push((
            "public.list.page5",
            PublicListQuery {
                limit: 11,
                offset: 40,
                ..Default::default()
            },
        ));
        if ty.fields.contains_key("sticky") {
            lists.push((
                "public.list.sticky",
                PublicListQuery {
                    sticky_first: true,
                    limit: 11,
                    ..Default::default()
                },
            ));
        }
        if shape.parent.is_some() || ty.fields.contains_key("menu_order") {
            lists.push((
                "public.list.top_pages",
                PublicListQuery {
                    top_level: true,
                    order: PublicOrder::MenuOrder,
                    limit: 8,
                    ..Default::default()
                },
            ));
        }
        let term: Option<Uuid> = sqlx::query_scalar(
            "SELECT term_id FROM term_assignments WHERE type = $1
              GROUP BY term_id ORDER BY count(*) DESC LIMIT 1",
        )
        .bind(id)
        .fetch_optional(&state.pool)
        .await?;
        if let Some(term) = term {
            lists.push((
                "public.list.term",
                PublicListQuery {
                    term: Some(term),
                    term_children: true,
                    sticky_first: ty.fields.contains_key("sticky"),
                    limit: 11,
                    ..Default::default()
                },
            ));
        }
        for (name, query) in lists {
            let mut q = QueryBuilder::new(PREFIX);
            push_brief_select(&mut q, ty, &query);
            out.push(explain(state, format!("{id} {name}"), q).await?);
        }

        let mut q = QueryBuilder::new(PREFIX);
        push_admin_list(&mut q, ty, &ListQuery::default(), 20)?;
        out.push(explain(state, format!("{id} admin.list"), q).await?);

        for (name, query, visibility) in [
            ("rest.public", RestQuery::default(), Visibility::Public),
            ("rest.staff", RestQuery::default(), Visibility::Staff),
            (
                "rest.search",
                RestQuery {
                    search: Some(sample_search.clone()),
                    ..Default::default()
                },
                Visibility::Public,
            ),
        ] {
            if query.search.is_some() && !shape.has_search {
                continue;
            }
            let plan = rest::explain_list(state, id, &query, visibility, false).await?;
            out.push(Explained {
                shape: format!("{id} {name}"),
                sql: "(objects::rest::list_rest)".into(),
                plan,
            });
        }

        out.push(
            explain_sql(
                state,
                &format!("{id} terms.for_object"),
                terms::FOR_OBJECT_SQL.replace("$2", "$2::uuid").as_str(),
                &[id, &sample_id.to_string()],
            )
            .await?,
        );
        out.push(
            explain_sql(
                state,
                &format!("{id} routes.canonical"),
                routes::CANONICAL_SQL.replace("$2", "$2::uuid").as_str(),
                &[id, &sample_id.to_string(), LOCALE],
            )
            .await?,
        );
        if let Some((_, Some(path), _)) = &sample {
            out.push(
                explain_sql(
                    state,
                    &format!("{id} routes.lookup"),
                    routes::LOOKUP_SQL,
                    &[LOCALE, path],
                )
                .await?,
            );
        }
    }

    // The batched statements a page sends (E03-14).
    let mut first = vec![
        Load::MenuLocation {
            location: "primary".into(),
        },
        Load::Search {
            text: batch_search,
            limit: 11,
            offset: 0,
        },
    ];
    for ty in types.content_types() {
        first.push(Load::Brief {
            type_id: ty.id.clone(),
            query: PublicListQuery {
                sticky_first: ty.fields.contains_key("sticky"),
                limit: 11,
                ..Default::default()
            },
        });
    }
    out.push(Explained {
        shape: "batch.first".into(),
        sql: "(objects::batch::load)".into(),
        plan: batch::explain(state, &first).await?,
    });
    let ids: Vec<(String, Uuid)> =
        sqlx::query_as("SELECT target_type, target_id FROM routes WHERE kind = 'object' LIMIT 20")
            .fetch_all(&state.pool)
            .await?;
    let mut by_type: HashMap<String, Vec<Uuid>> = HashMap::new();
    for (t, i) in ids {
        by_type.entry(t).or_default().push(i);
    }
    let term_ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM terms LIMIT 10")
        .fetch_all(&state.pool)
        .await?;
    let mut second: Vec<Load> = by_type
        .into_iter()
        .map(|(type_id, ids)| Load::Links { type_id, ids })
        .collect();
    second.push(Load::Terms { ids: term_ids });
    out.push(Explained {
        shape: "batch.links".into(),
        sql: "(objects::batch::load)".into(),
        plan: batch::explain(state, &second).await?,
    });
    Ok(out)
}
