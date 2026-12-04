//! Lists for the content REST API (E04-12): full objects, cursor-paginated, in
//! one SQL round trip however long the page is (terms and the canonical path
//! come from a subquery and a join, not a query per row). With `search`, rows
//! are ranked by relevance (E03-13), and [`search_public`] searches every
//! public type at once for the site's search page.

use chrono::{DateTime, Utc};
use cms_schema::model::{ObjectType, Storage, storage};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use super::shape::Shape;
use super::{PUBLIC_PREDICATE, STATUSES, content_type};
use crate::error::{ApiError, ApiResult};
use crate::routes::LOCALE;
use crate::state::AppState;

/// Most items one page returns.
pub const MAX_PER_PAGE: i64 = 100;

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RestQuery {
    /// One status (staff only); absent means everything except trash.
    pub status: Option<String>,
    /// Full-text search (websearch syntax) over the type's searchable fields;
    /// results come best match first.
    pub search: Option<String>,
    pub cursor: Option<String>,
    /// 1–100, default 20.
    pub per_page: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct RestPage {
    pub items: Vec<Value>,
    pub next_cursor: Option<String>,
}

/// Who the list is for: staff see every status, visitors only public items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Staff,
    Public,
}

/// The list SQL for [`list_rest`], prefixed with `prefix` (empty, or `EXPLAIN …`).
fn list_query(
    state: &AppState,
    ty: &ObjectType,
    query: &RestQuery,
    visibility: Visibility,
    prefix: &str,
) -> ApiResult<(QueryBuilder<Postgres>, i64, bool)> {
    let _ = state;
    let shape = Shape::of(ty);
    let limit = query.per_page.unwrap_or(20).clamp(1, MAX_PER_PAGE);
    if visibility == Visibility::Public && query.status.as_deref().is_some_and(|s| !s.is_empty()) {
        return Err(ApiError::field(
            "status",
            "Only signed-in staff can filter by status.",
        ));
    }
    let search = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if search.is_some() && !shape.has_search {
        return Err(ApiError::field(
            "search",
            "This type has no searchable fields.",
        ));
    }
    let mut q = QueryBuilder::<Postgres>::new(prefix);
    q.push("SELECT (to_jsonb(t) - 'search' - 'search_text')");
    q.push(" || jsonb_build_object('_path', r.path, '_terms', coalesce((SELECT jsonb_object_agg(x.field, x.ids) FROM (SELECT a.field, jsonb_agg(a.term_id ORDER BY a.position) AS ids FROM term_assignments a WHERE a.type = ")
        .push_bind(&ty.id)
        .push(" AND a.object_id = t.id GROUP BY a.field) x), '{}'::jsonb)");
    let config = ty.search_config();
    if let Some(text) = search {
        // As text: Rust's float parser round-trips it exactly, so the cursor does too.
        q.push(", '_rank', (");
        push_rank(&mut q, &config, text);
        q.push(")::text");
    }
    q.push(") FROM ").push(&shape.table).push(" t");
    q.push(" LEFT JOIN routes r ON r.target_type = ")
        .push_bind(&ty.id)
        .push(" AND r.target_id = t.id AND r.kind = 'object' AND r.locale = ")
        .push_bind(LOCALE)
        .push(" WHERE ");
    match visibility {
        Visibility::Public => {
            q.push(PUBLIC_PREDICATE);
        }
        Visibility::Staff => match query.status.as_deref().filter(|s| !s.is_empty()) {
            Some(status) if STATUSES.contains(&status) => {
                q.push("t.status = ").push_bind(status.to_string());
            }
            Some(_) => return Err(ApiError::field("status", "Unknown status.")),
            None => {
                q.push("t.status <> 'trash'");
            }
        },
    }
    if let Some(text) = search {
        // An inline, immutable tsquery folds to a constant, so the planner
        // estimates it and the GIN index on `search` does the matching (E03-13).
        q.push(" AND t.search @@ ");
        push_tsquery(&mut q, &config, text);
    }
    match (&query.cursor, search) {
        (Some(cursor), None) => {
            let (at, id) = parse_cursor(cursor)?;
            q.push(" AND (t.updated_at, t.id) < (")
                .push_bind(at)
                .push(", ")
                .push_bind(id)
                .push(")");
        }
        (Some(cursor), Some(text)) => {
            let (rank, id) = parse_rank_cursor(cursor)?;
            q.push(" AND (");
            push_rank(&mut q, &config, text);
            q.push(", t.id) < (")
                .push_bind(rank)
                .push(", ")
                .push_bind(id)
                .push(")");
        }
        (None, _) => {}
    }
    if let Some(text) = search {
        // Best match first: title hits (weight A) outrank body hits (B).
        q.push(" ORDER BY ");
        push_rank(&mut q, &config, text);
        q.push(" DESC, t.id DESC LIMIT ");
    } else {
        q.push(" ORDER BY t.updated_at DESC, t.id DESC LIMIT ");
    }
    q.push_bind(limit + 1);
    Ok((q, limit, search.is_some()))
}

/// A page of full objects: newest change first, keyset-paginated on
/// `(updated_at, id)`; with `search`, best match first, keyset-paginated on
/// `(rank, id)`.
pub async fn list_rest(
    state: &AppState,
    type_id: &str,
    query: &RestQuery,
    visibility: Visibility,
) -> ApiResult<RestPage> {
    let ty = &content_type(state, type_id)?;
    let (mut q, limit, searching) = list_query(state, ty, query, visibility, "")?;
    let rows: Vec<Value> = q.build_query_scalar().fetch_all(&state.pool).await?;
    let mut items: Vec<Value> = rows
        .into_iter()
        .filter_map(|row| match row {
            Value::Object(row) => Some(shape_row(state, ty, &row)),
            _ => None,
        })
        .collect();
    let next_cursor = if items.len() > usize::try_from(limit).unwrap_or(20) {
        items.pop();
        let last = items.last();
        if searching {
            last.and_then(rank_cursor_of)
        } else {
            last.and_then(cursor_of)
        }
    } else {
        None
    };
    Ok(RestPage { items, next_cursor })
}

/// `EXPLAIN (FORMAT JSON)` of the exact SQL [`list_rest`] runs (with
/// `ANALYZE` when `analyze`, which executes it), for the query-plan gate
/// (data-model.md §10.4) and the FTS index test.
pub async fn explain_list(
    state: &AppState,
    type_id: &str,
    query: &RestQuery,
    visibility: Visibility,
    analyze: bool,
) -> ApiResult<Value> {
    let ty = &content_type(state, type_id)?;
    let prefix = if analyze {
        "EXPLAIN (ANALYZE, FORMAT JSON) "
    } else {
        "EXPLAIN (FORMAT JSON) "
    };
    let (mut q, _, _) = list_query(state, ty, query, visibility, prefix)?;
    Ok(q.build_query_scalar().fetch_one(&state.pool).await?)
}

/// A row in the API shape (the same keys as [`super::get`]).
fn shape_row(state: &AppState, ty: &ObjectType, row: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), row.get("id").cloned().unwrap_or(Value::Null));
    out.insert("type".into(), json!(ty.id));
    for key in [
        "status",
        "locale",
        "version",
        "author_id",
        "created_at",
        "updated_at",
        "published_at",
    ] {
        out.insert(key.into(), row.get(key).cloned().unwrap_or(Value::Null));
    }
    let ext = row.get("ext").and_then(Value::as_object);
    let terms = row.get("_terms").and_then(Value::as_object);
    for (name, f) in &ty.fields {
        let value = match storage(ty, name, f) {
            Storage::Column { column, .. } | Storage::Fk { column, .. } => {
                row.get(&column).cloned().unwrap_or(Value::Null)
            }
            Storage::Terms => terms
                .and_then(|t| t.get(name))
                .cloned()
                .unwrap_or_else(|| json!([])),
            Storage::Ext => ext
                .and_then(|e| e.get(name))
                .cloned()
                .unwrap_or(Value::Null),
            Storage::Join { .. } => Value::Null,
        };
        out.insert(name.clone(), value);
    }
    if let Some(rank) = row
        .get("_rank")
        .and_then(Value::as_str)
        .and_then(|r| r.parse::<f64>().ok())
    {
        out.insert("search_rank".into(), json!(rank));
    }
    let path = row.get("_path").cloned().unwrap_or(Value::Null);
    out.insert(
        "url".into(),
        json!(path.as_str().map(|p| format!("{}{p}", state.config.base()))),
    );
    out.insert("path".into(), path);
    Value::Object(out)
}

/// `websearch_to_tsquery(<config>, <text>)` with both as binds.
fn push_tsquery(q: &mut QueryBuilder<Postgres>, config: &str, text: &str) {
    q.push("websearch_to_tsquery(")
        .push_bind(config.to_string())
        .push("::regconfig, ")
        .push_bind(text.to_string())
        .push(")");
}

/// The relevance of row `t` to `text` (E03-13): cover density over the
/// weighted `search` vector, as float8 so the cursor round-trips exactly.
fn push_rank(q: &mut QueryBuilder<Postgres>, config: &str, text: &str) {
    q.push("ts_rank_cd(t.search, ");
    push_tsquery(q, config, text);
    q.push(")::float8");
}

/// Search cursor: `r<rank>~<id>`.
fn rank_cursor_of(item: &Value) -> Option<String> {
    let rank = item.get("search_rank")?.as_f64()?;
    let id = item.get("id")?.as_str()?;
    Some(format!("r{rank:?}~{id}"))
}

fn parse_rank_cursor(cursor: &str) -> ApiResult<(f64, Uuid)> {
    let bad = || ApiError::field("cursor", "Invalid cursor.");
    let (rank, id) = cursor
        .strip_prefix('r')
        .and_then(|c| c.split_once('~'))
        .ok_or_else(bad)?;
    let rank: f64 = rank.parse().map_err(|_| bad())?;
    if !rank.is_finite() {
        return Err(bad());
    }
    Ok((rank, id.parse().map_err(|_| bad())?))
}

/// Cursor format: `<updated_at RFC 3339>~<id>`, as the admin list's.
fn cursor_of(item: &Value) -> Option<String> {
    let at = item.get("updated_at")?.as_str()?;
    let id = item.get("id")?.as_str()?;
    Some(format!("{at}~{id}"))
}

fn parse_cursor(cursor: &str) -> ApiResult<(DateTime<Utc>, Uuid)> {
    let bad = || ApiError::field("cursor", "Invalid cursor.");
    let (at, id) = cursor.split_once('~').ok_or_else(bad)?;
    let at = DateTime::parse_from_rfc3339(at)
        .map_err(|_| bad())?
        .to_utc();
    Ok((at, id.parse().map_err(|_| bad())?))
}

/// One page of public search results across every publicly readable content
/// type with searchable fields, best match first (E03-13). Each item has
/// `type`, `type_label`, `id`, `title`, `path`, `published_at`, `excerpt` and
/// `rank`. Items without a public URL are left out. One SQL round trip.
pub async fn search_public(
    state: &AppState,
    text: &str,
    limit: i64,
    offset: i64,
) -> ApiResult<Vec<Value>> {
    let text = text.trim();
    let types = state.types();
    let searchable = searchable_types(&types);
    crate::cache::tags(searchable.iter().map(|t| format!("type:{}", t.id)));
    if text.is_empty() || searchable.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::<Postgres>::new("");
    push_search_select(&mut q, &searchable, text, limit, offset);
    let rows: Vec<Value> = q.build_query_scalar().fetch_all(&state.pool).await?;
    Ok(finish_search(rows))
}

/// Publicly readable content types with searchable fields.
pub(super) fn searchable_types(types: &crate::types::TypeRegistry) -> Vec<&ObjectType> {
    types
        .content_types()
        .map(|t| t.as_ref())
        .filter(|t| {
            t.fields.values().any(|f| f.searchable)
                && t.permissions
                    .get("read")
                    .is_some_and(|r| r.split(':').next() == Some("public"))
        })
        .collect()
}

/// Turns the text `rank` of [`push_search_select`] rows into a number.
pub(super) fn finish_search(rows: Vec<Value>) -> Vec<Value> {
    rows.into_iter()
        .map(|mut item| {
            let rank = item["rank"]
                .as_str()
                .and_then(|r| r.parse::<f64>().ok())
                .unwrap_or(0.0);
            item["rank"] = json!(rank);
            item
        })
        .collect()
}

/// The `SELECT` of [`search_public`] (one jsonb row per hit, best first), also
/// used inside batched queries. `searchable` must not be empty.
pub(super) fn push_search_select(
    q: &mut QueryBuilder<Postgres>,
    searchable: &[&ObjectType],
    text: &str,
    limit: i64,
    offset: i64,
) {
    q.push("SELECT item FROM (");
    for (i, ty) in searchable.iter().enumerate() {
        let shape = Shape::of(ty);
        let config = ty.search_config();
        if i > 0 {
            q.push(" UNION ALL ");
        }
        q.push("SELECT jsonb_build_object('type', ")
            .push_bind(ty.id.clone())
            .push("::text, 'type_label', ")
            .push_bind(ty.label.one.clone())
            .push("::text, 'id', t.id, 'path', r.path, 'published_at', t.published_at, 'title', ");
        match shape.title {
            Some(title) => q.push("t.").push(title),
            None => q.push("''"),
        };
        q.push(", 'excerpt', ");
        let has_excerpt = ty.fields.get("excerpt").is_some_and(|f| {
            matches!(
                storage(ty, "excerpt", f),
                Storage::Column {
                    sql_type: "text",
                    ..
                }
            )
        });
        if has_excerpt {
            q.push("coalesce(nullif(t.excerpt, ''), left(t.search_text, 300))");
        } else {
            q.push("left(t.search_text, 300)");
        }
        q.push(", 'rank', (");
        push_rank(q, &config, text);
        q.push(")::text) AS item, ");
        push_rank(q, &config, text);
        q.push(" AS rank, t.id AS id FROM ")
            .push(&shape.table)
            .push(" t JOIN routes r ON r.target_type = ")
            .push_bind(ty.id.clone())
            .push(" AND r.target_id = t.id AND r.kind = 'object' AND r.locale = ")
            .push_bind(LOCALE)
            .push(" WHERE ")
            .push(PUBLIC_PREDICATE)
            .push(" AND t.search @@ ");
        push_tsquery(q, &config, text);
    }
    q.push(") hits ORDER BY rank DESC, id DESC LIMIT ")
        .push_bind(limit.clamp(1, MAX_PER_PAGE + 1))
        .push(" OFFSET ")
        .push_bind(offset.max(0));
}
