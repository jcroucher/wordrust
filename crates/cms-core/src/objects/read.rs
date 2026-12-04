//! Reading objects: by id, lists for the admin, and published lists for the theme.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use cms_schema::model::{ObjectType, Storage, storage};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, Postgres, QueryBuilder};
use uuid::Uuid;

use super::shape::Shape;
use super::{PUBLIC_PREDICATE, STATUSES, content_type};
use crate::error::{ApiError, ApiResult};
use crate::routes::{self, LOCALE};
use crate::state::AppState;
use crate::terms;

/// Loads one row as JSON (`to_jsonb`), optionally locking it for update.
pub(super) async fn load_row(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    id: Uuid,
    for_update: bool,
) -> sqlx::Result<Option<Map<String, Value>>> {
    let mut q = QueryBuilder::<Postgres>::new("SELECT to_jsonb(t) - 'search' FROM ");
    q.push(&shape.table).push(" t WHERE t.id = ").push_bind(id);
    if for_update {
        q.push(" FOR UPDATE");
    }
    let row: Option<Value> = q.build_query_scalar().fetch_optional(conn).await?;
    Ok(row.and_then(|v| match v {
        Value::Object(m) => Some(m),
        _ => None,
    }))
}

/// Converts a table row into the API shape.
pub(super) async fn to_api(
    conn: &mut PgConnection,
    state: &AppState,
    ty: &ObjectType,
    row: &Map<String, Value>,
) -> ApiResult<Value> {
    let id: Uuid = row
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ApiError::internal("row without id"))?;
    let term_ids = terms::for_object(conn, &ty.id, id).await?;
    let path = routes::canonical_path(conn, &ty.id, id).await?;
    Ok(assemble(state, ty, id, row, &term_ids, path))
}

/// The API shape of a row whose term ids and canonical path are already read.
fn assemble(
    state: &AppState,
    ty: &ObjectType,
    id: Uuid,
    row: &Map<String, Value>,
    term_ids: &std::collections::BTreeMap<String, Vec<Uuid>>,
    path: Option<String>,
) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), json!(id));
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
    // Pages show these terms' names (E15-04 cache tags).
    crate::cache::tags(term_ids.values().flatten().map(|t| format!("term:{t}")));
    let ext = row.get("ext").and_then(Value::as_object);
    for (name, f) in &ty.fields {
        let value = match storage(ty, name, f) {
            Storage::Column { column, .. } | Storage::Fk { column, .. } => {
                row.get(&column).cloned().unwrap_or(Value::Null)
            }
            Storage::Terms => json!(term_ids.get(name).cloned().unwrap_or_default()),
            Storage::Ext => ext
                .and_then(|e| e.get(name))
                .cloned()
                .unwrap_or(Value::Null),
            Storage::Join { .. } => Value::Null,
        };
        out.insert(name.clone(), value);
    }
    out.insert(
        "url".into(),
        json!(path.as_ref().map(|p| format!("{}{p}", state.config.base()))),
    );
    out.insert("path".into(), json!(path));
    Value::Object(out)
}

/// One object in any status (for the admin). 404 if missing.
pub async fn get(state: &AppState, type_id: &str, id: Uuid) -> ApiResult<Value> {
    let ty = &content_type(state, type_id)?;
    let shape = Shape::of(ty);
    let mut conn = state.pool.acquire().await?;
    let row = load_row(&mut conn, &shape, id, false)
        .await?
        .ok_or_else(ApiError::not_found)?;
    to_api(&mut conn, state, ty, &row).await
}

/// One object if anonymous visitors may see it.
pub async fn get_public(state: &AppState, type_id: &str, id: Uuid) -> ApiResult<Option<Value>> {
    let ty = &content_type(state, type_id)?;
    crate::cache::tag(format!("obj:{}:{id}", ty.id));
    let mut q = QueryBuilder::<Postgres>::new("");
    push_get_public(&mut q, ty, id);
    let row: Option<(Value, Option<String>, Value)> =
        q.build_query_as().fetch_optional(&state.pool).await?;
    let Some((Value::Object(row), path, assigned)) = row else {
        return Ok(None);
    };
    // `[[field, term_id]]` in field and position order, as `terms::for_object`.
    let assigned: Vec<(String, Uuid)> =
        serde_json::from_value(assigned).map_err(ApiError::internal)?;
    let mut term_ids: std::collections::BTreeMap<String, Vec<Uuid>> = Default::default();
    for (field, term) in assigned {
        term_ids.entry(field).or_default().push(term);
    }
    Ok(Some(assemble(state, ty, id, &row, &term_ids, path)))
}

/// The `SELECT` of [`get_public`] (also EXPLAINed by the query-plan gate): the
/// row, its canonical path and its term assignments in one round trip (E15-08).
pub(super) fn push_get_public(q: &mut QueryBuilder<Postgres>, ty: &ObjectType, id: Uuid) {
    let shape = Shape::of(ty);
    q.push("SELECT to_jsonb(t) - 'search', (SELECT r.path FROM routes r WHERE r.target_type = ")
        .push_bind(ty.id.clone())
        .push(" AND r.target_id = t.id AND r.locale = ")
        .push_bind(LOCALE)
        .push(
            " AND r.kind = 'object'), coalesce((SELECT jsonb_agg(jsonb_build_array(a.field, a.term_id) \
             ORDER BY a.field, a.position) FROM term_assignments a WHERE a.type = ",
        )
        .push_bind(ty.id.clone())
        .push(" AND a.object_id = t.id), '[]'::jsonb) FROM ")
        .push(&shape.table)
        .push(" t WHERE t.id = ")
        .push_bind(id)
        .push(" AND ")
        .push(PUBLIC_PREDICATE);
}

#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    /// One status; absent means everything except trash.
    pub status: Option<String>,
    /// Full-text search (falls back to a title match).
    pub q: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct ListPage {
    pub items: Vec<Value>,
    pub next_cursor: Option<String>,
    /// All items matching the filters, across pages.
    pub total: i64,
}

/// Admin list, newest change first, with keyset pagination on (updated_at, id).
pub async fn list(state: &AppState, type_id: &str, query: &ListQuery) -> ApiResult<ListPage> {
    let ty = &content_type(state, type_id)?;
    let shape = Shape::of(ty);
    let limit = query.limit.unwrap_or(20).clamp(1, 100);
    let mut q = QueryBuilder::<Postgres>::new("");
    push_admin_list(&mut q, ty, query, limit)?;
    let mut items: Vec<Value> = q.build_query_scalar().fetch_all(&state.pool).await?;
    let next_cursor = if items.len() > usize::try_from(limit).unwrap_or(20) {
        items.pop();
        items.last().and_then(cursor_of)
    } else {
        None
    };
    for item in &mut items {
        if let Some(path) = item.get("path").and_then(Value::as_str) {
            let url = format!("{}{path}", state.config.base());
            item["url"] = json!(url);
        }
    }
    let total = count(state, &shape, query).await?;
    Ok(ListPage {
        items,
        next_cursor,
        total,
    })
}

/// The `SELECT` of the admin [`list`] page (also EXPLAINed by the query-plan gate).
pub(super) fn push_admin_list(
    q: &mut QueryBuilder<Postgres>,
    ty: &ObjectType,
    query: &ListQuery,
    limit: i64,
) -> ApiResult<()> {
    let shape = Shape::of(ty);
    q.push("SELECT jsonb_build_object(");
    q.push("'id', t.id, 'type', ")
        .push_bind(ty.id.clone())
        .push(", 'status', t.status, 'version', t.version, 'author_id', t.author_id")
        .push(", 'created_at', t.created_at, 'updated_at', t.updated_at, 'published_at', t.published_at");
    if let Some(title) = shape.title {
        q.push(", 'title', t.").push(title);
    }
    if let Some((slug, _)) = shape.slug {
        q.push(", 'slug', t.").push(slug);
    }
    if let Some((name, column)) = &shape.parent {
        q.push(", '").push(name).push("', t.").push(column);
    }
    q.push(", 'path', r.path) FROM ")
        .push(&shape.table)
        .push(" t LEFT JOIN routes r ON r.target_type = ")
        .push_bind(ty.id.clone())
        .push(" AND r.target_id = t.id AND r.kind = 'object' AND r.locale = ")
        .push_bind(LOCALE)
        .push(" WHERE true");
    push_filters(q, &shape, query)?;
    if let Some(cursor) = &query.cursor {
        let (at, id) = parse_cursor(cursor)?;
        q.push(" AND (t.updated_at, t.id) < (")
            .push_bind(at)
            .push(", ")
            .push_bind(id)
            .push(")");
    }
    q.push(" ORDER BY t.updated_at DESC, t.id DESC LIMIT ")
        .push_bind(limit + 1);
    Ok(())
}

/// The status and search filters shared by the list and its count.
fn push_filters(
    q: &mut QueryBuilder<Postgres>,
    shape: &Shape<'_>,
    query: &ListQuery,
) -> ApiResult<()> {
    match query.status.as_deref().filter(|s| !s.is_empty()) {
        Some(status) if STATUSES.contains(&status) => {
            q.push(" AND t.status = ").push_bind(status.to_string());
        }
        Some(_) => return Err(ApiError::field("status", "Unknown status.")),
        None => {
            q.push(" AND t.status <> 'trash'");
        }
    }
    if let Some(text) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        q.push(" AND (");
        if shape.has_search {
            q.push("t.search @@ websearch_to_tsquery('simple', ")
                .push_bind(text.to_string())
                .push(") OR ");
        }
        match shape.title {
            Some(title) => {
                q.push("t.")
                    .push(title)
                    .push(" ILIKE ")
                    .push_bind(format!("%{}%", escape_like(text)));
            }
            None => {
                q.push("false");
            }
        }
        q.push(")");
    }
    Ok(())
}

/// How many items match the list filters (ignoring the cursor).
async fn count(state: &AppState, shape: &Shape<'_>, query: &ListQuery) -> ApiResult<i64> {
    let mut q = QueryBuilder::<Postgres>::new("SELECT count(*) FROM ");
    q.push(&shape.table).push(" t WHERE true");
    push_filters(&mut q, shape, query)?;
    Ok(q.build_query_scalar().fetch_one(&state.pool).await?)
}

/// Query for published items (home page, archives).
#[derive(Debug, Default)]
pub struct PublicQuery {
    /// Only items with this term (in any terms field).
    pub term: Option<Uuid>,
    /// With `term`: also items with any descendant of the term (E03-12).
    pub term_children: bool,
    pub limit: i64,
    pub offset: i64,
}

/// Deepest term tree followed when including child terms.
const MAX_TERM_DEPTH: i32 = 32;

/// `AND` items assigned `term` (or, with `children`, the term or any of its
/// descendants) in any terms field.
fn push_term_filter(q: &mut QueryBuilder<Postgres>, type_id: &str, term: Uuid, children: bool) {
    q.push(" AND EXISTS (SELECT 1 FROM term_assignments a WHERE a.object_id = t.id AND a.type = ")
        .push_bind(type_id.to_string())
        .push(" AND a.term_id");
    if children {
        q.push(" IN (WITH RECURSIVE sub(id, depth) AS (SELECT ")
            .push_bind(term)
            .push("::uuid, 0 UNION SELECT c.id, sub.depth + 1 FROM terms c JOIN sub ON c.parent_id = sub.id WHERE sub.depth < ")
            .push_bind(MAX_TERM_DEPTH)
            .push(") SELECT id FROM sub))");
    } else {
        q.push(" = ").push_bind(term).push(")");
    }
}

/// Published items, newest first, in the full API shape.
pub async fn list_public(
    state: &AppState,
    type_id: &str,
    query: &PublicQuery,
) -> ApiResult<Vec<Value>> {
    let ty = &content_type(state, type_id)?;
    crate::cache::tag(format!("type:{}", ty.id));
    let shape = Shape::of(ty);
    let mut conn = state.pool.acquire().await?;
    let mut q = QueryBuilder::<Postgres>::new("SELECT to_jsonb(t) - 'search' FROM ");
    q.push(&shape.table)
        .push(" t WHERE ")
        .push(PUBLIC_PREDICATE);
    if let Some(term) = query.term {
        push_term_filter(&mut q, &ty.id, term, query.term_children);
    }
    q.push(" ORDER BY t.published_at DESC NULLS LAST, t.id DESC LIMIT ")
        .push_bind(query.limit.clamp(1, 100))
        .push(" OFFSET ")
        .push_bind(query.offset.max(0));
    let rows: Vec<Value> = q.build_query_scalar().fetch_all(&mut *conn).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        if let Value::Object(row) = row {
            out.push(to_api(&mut conn, state, ty, &row).await?);
        }
    }
    Ok(out)
}

/// Ordering for [`list_public_brief`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PublicOrder {
    /// Newest `published_at` first.
    #[default]
    Newest,
    /// Ascending `menu_order` (when the type has it), then title.
    MenuOrder,
}

/// Query for theme lists: published items without terms, in one round trip.
#[derive(Debug, Default, Clone)]
pub struct PublicListQuery {
    /// Only items with this term (in any terms field).
    pub term: Option<Uuid>,
    /// With `term`: also items with any descendant of the term (E03-12).
    pub term_children: bool,
    /// With [`PublicOrder::Newest`]: items whose `sticky` field is set come first
    /// (types without a `sticky` field ignore it) (E04-07).
    pub sticky_first: bool,
    /// Only items without a parent (hierarchical types).
    pub top_level: bool,
    pub order: PublicOrder,
    pub limit: i64,
    pub offset: i64,
}

/// Published items for theme lists (navigation, post lists). Like [`list_public`] but
/// cheaper: the canonical path comes from a join, and terms fields are left out, so
/// a list costs one query however long it is.
pub async fn list_public_brief(
    state: &AppState,
    type_id: &str,
    query: &PublicListQuery,
) -> ApiResult<Vec<Value>> {
    let ty = &content_type(state, type_id)?;
    crate::cache::tag(format!("type:{}", ty.id));
    let mut q = QueryBuilder::<Postgres>::new("");
    push_brief_select(&mut q, ty, query);
    let rows: Vec<Value> = q.build_query_scalar().fetch_all(&state.pool).await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| match row {
            Value::Object(row) => Some(brief(state, ty, &row)),
            _ => None,
        })
        .collect())
}

/// The `SELECT` of [`list_public_brief`]: one jsonb row per item, in order
/// (also used inside batched queries, [`super::batch`]).
pub(super) fn push_brief_select(
    q: &mut QueryBuilder<Postgres>,
    ty: &ObjectType,
    query: &PublicListQuery,
) {
    let shape = Shape::of(ty);
    q.push("SELECT (to_jsonb(t) - 'search') || jsonb_build_object('_path', r.path) FROM ");
    q.push(&shape.table)
        .push(" t LEFT JOIN routes r ON r.target_id = t.id AND r.target_type = ")
        .push_bind(ty.id.clone())
        .push(" AND r.locale = ")
        .push_bind(LOCALE)
        .push(" AND r.kind = 'object' WHERE ")
        .push(PUBLIC_PREDICATE);
    if let Some(term) = query.term {
        push_term_filter(q, &ty.id, term, query.term_children);
    }
    if query.top_level
        && let Some((_, column)) = &shape.parent
    {
        q.push(" AND t.").push(column).push(" IS NULL");
    }
    match query.order {
        PublicOrder::Newest => {
            q.push(" ORDER BY ");
            if query.sticky_first
                && let Some(f) = ty.fields.get("sticky")
                && let Storage::Column { column, .. } = storage(ty, "sticky", f)
            {
                q.push("t.").push(column).push(" IS TRUE DESC, ");
            }
            q.push("t.published_at DESC NULLS LAST, t.id DESC");
        }
        PublicOrder::MenuOrder => {
            q.push(" ORDER BY ");
            if let Some(f) = ty.fields.get("menu_order")
                && let Storage::Column { column, .. } = storage(ty, "menu_order", f)
            {
                q.push("t.").push(column).push(", ");
            }
            if let Some(title) = shape.title {
                q.push("t.").push(title).push(", ");
            }
            q.push("t.id");
        }
    }
    q.push(" LIMIT ")
        .push_bind(query.limit.clamp(1, 100))
        .push(" OFFSET ")
        .push_bind(query.offset.max(0));
}

/// A list row in the API shape, minus terms fields.
pub(super) fn brief(state: &AppState, ty: &ObjectType, row: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    for key in [
        "id",
        "status",
        "version",
        "author_id",
        "published_at",
        "updated_at",
    ] {
        out.insert(key.into(), row.get(key).cloned().unwrap_or(Value::Null));
    }
    out.insert("type".into(), json!(ty.id));
    let ext = row.get("ext").and_then(Value::as_object);
    for (name, f) in &ty.fields {
        let value = match storage(ty, name, f) {
            Storage::Column { column, .. } | Storage::Fk { column, .. } => {
                row.get(&column).cloned().unwrap_or(Value::Null)
            }
            Storage::Ext => ext
                .and_then(|e| e.get(name))
                .cloned()
                .unwrap_or(Value::Null),
            Storage::Terms | Storage::Join { .. } => continue,
        };
        out.insert(name.clone(), value);
    }
    let path = row.get("_path").cloned().unwrap_or(Value::Null);
    out.insert(
        "url".into(),
        json!(path.as_str().map(|p| format!("{}{p}", state.config.base()))),
    );
    out.insert("path".into(), path);
    Value::Object(out)
}

/// Title and canonical path of each of `ids` that visitors may see, in one
/// query (menus resolve their object items with it). Missing, trashed and
/// unpublished items are left out.
pub async fn public_links(
    state: &AppState,
    type_id: &str,
    ids: &[Uuid],
) -> ApiResult<HashMap<Uuid, (String, String)>> {
    let Some(ty) = state.types().content(type_id).cloned() else {
        return Ok(HashMap::new());
    };
    crate::cache::tags(ids.iter().map(|id| format!("obj:{}:{id}", ty.id)));
    let shape = Shape::of(&ty);
    let mut q = QueryBuilder::<Postgres>::new("SELECT t.id, ");
    match shape.title {
        Some(title) => q.push("coalesce(t.").push(title).push("::text, '')"),
        None => q.push("''"),
    };
    q.push(", r.path FROM ")
        .push(&shape.table)
        .push(" t JOIN routes r ON r.target_id = t.id AND r.target_type = ")
        .push_bind(&ty.id)
        .push(" AND r.locale = ")
        .push_bind(LOCALE)
        .push(" AND r.kind = 'object' WHERE t.id = ANY(")
        .push_bind(ids.to_vec())
        .push(") AND ")
        .push(PUBLIC_PREDICATE);
    let rows: Vec<(Uuid, String, String)> = q.build_query_as().fetch_all(&state.pool).await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, path)| (id, (title, path)))
        .collect())
}

/// One sitemap entry: canonical path and last change.
#[derive(Debug, Clone)]
pub struct SitemapEntry {
    pub path: String,
    pub updated_at: DateTime<Utc>,
}

/// Public items of a type for the sitemap, oldest first (stable paging), minus
/// items with `noindex` set. Returns up to `limit` entries after `offset`.
pub async fn sitemap_entries(
    state: &AppState,
    type_id: &str,
    offset: i64,
    limit: i64,
) -> ApiResult<Vec<SitemapEntry>> {
    let ty = &content_type(state, type_id)?;
    let shape = Shape::of(ty);
    let mut q = QueryBuilder::<Postgres>::new("SELECT r.path, t.updated_at FROM ");
    q.push(&shape.table)
        .push(" t JOIN routes r ON r.target_id = t.id AND r.target_type = ")
        .push_bind(&ty.id)
        .push(" AND r.locale = ")
        .push_bind(LOCALE)
        .push(" AND r.kind = 'object' WHERE ")
        .push(PUBLIC_PREDICATE);
    push_indexable(&mut q, ty);
    q.push(" ORDER BY t.id LIMIT ")
        .push_bind(limit)
        .push(" OFFSET ")
        .push_bind(offset.max(0));
    let rows: Vec<(String, DateTime<Utc>)> = q.build_query_as().fetch_all(&state.pool).await?;
    Ok(rows
        .into_iter()
        .map(|(path, updated_at)| SitemapEntry { path, updated_at })
        .collect())
}

/// How many items [`sitemap_entries`] lists for a type, and the newest change.
pub async fn sitemap_summary(
    state: &AppState,
    type_id: &str,
) -> ApiResult<(i64, Option<DateTime<Utc>>)> {
    let ty = &content_type(state, type_id)?;
    let shape = Shape::of(ty);
    let mut q = QueryBuilder::<Postgres>::new("SELECT count(*), max(t.updated_at) FROM ");
    q.push(&shape.table)
        .push(" t JOIN routes r ON r.target_id = t.id AND r.target_type = ")
        .push_bind(&ty.id)
        .push(" AND r.locale = ")
        .push_bind(LOCALE)
        .push(" AND r.kind = 'object' WHERE ")
        .push(PUBLIC_PREDICATE);
    push_indexable(&mut q, ty);
    Ok(q.build_query_as().fetch_one(&state.pool).await?)
}

/// `AND` the item isn't marked `noindex` (types without the field: no filter).
fn push_indexable(q: &mut QueryBuilder<Postgres>, ty: &ObjectType) {
    if let Some(f) = ty.fields.get("noindex")
        && let Storage::Column { column, .. } = storage(ty, "noindex", f)
    {
        q.push(" AND t.").push(column).push(" IS NOT TRUE");
    }
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Cursor format: `<updated_at RFC 3339>~<id>`.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_round_trip() {
        let item = json!({"updated_at": "2026-10-13T10:00:00.123456+00:00", "id": "0199e0a4-0000-7000-8000-000000000001"});
        let c = cursor_of(&item).unwrap();
        let (at, id) = parse_cursor(&c).unwrap();
        assert_eq!(at.timestamp_subsec_micros(), 123_456);
        assert_eq!(id.to_string(), "0199e0a4-0000-7000-8000-000000000001");
        assert!(parse_cursor("nope").is_err());
    }

    #[test]
    fn like_is_escaped() {
        assert_eq!(escape_like("50%_a\\"), "50\\%\\_a\\\\");
    }
}
