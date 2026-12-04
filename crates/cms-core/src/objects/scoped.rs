//! Reads on a caller-supplied connection or transaction, for the module host.
//!
//! The module host runs each command in one `SERIALIZABLE` transaction and
//! retries the whole invocation on a serialization failure (S3), so every read
//! and write a module makes goes through that transaction. Writes use
//! [`super::create_in`], [`super::update_in`] and [`super::delete_in`]; this
//! file adds the reads: one object, and filtered finds and counts.
//!
//! Deleted items are invisible here: trashed editorial items and soft-deleted
//! records.

use cms_schema::model::{Class, ObjectType, Storage, storage};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{PgConnection, Postgres, QueryBuilder};
use uuid::Uuid;

use super::read::{load_row, to_api};
use super::shape::Shape;
use super::write::is_deleted;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Most rows a find or bulk delete may touch.
pub const MAX_ROWS: i64 = 1000;

/// A comparison operator in a [`FieldFilter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Lte,
    Gt,
    Gte,
}

impl Op {
    fn sql(self) -> &'static str {
        match self {
            Op::Eq => " = ",
            Op::Ne => " <> ",
            Op::Lt => " < ",
            Op::Lte => " <= ",
            Op::Gt => " > ",
            Op::Gte => " >= ",
        }
    }
}

/// One `field op value` predicate, as `cms-sdk` sends it. `value` is in the API
/// shape (ids as strings, datetimes as RFC 3339).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldFilter {
    pub field: String,
    pub op: Op,
    pub value: Value,
}

/// One live object in the API shape, or `None` if it's missing or deleted.
pub async fn get_in(
    conn: &mut PgConnection,
    state: &AppState,
    type_id: &str,
    id: Uuid,
) -> ApiResult<Option<Value>> {
    let ty = &super::content_type(state, type_id)?;
    let shape = Shape::of(ty);
    let Some(row) = load_row(conn, &shape, id, false).await? else {
        return Ok(None);
    };
    if is_deleted(&row) || row.get("status").and_then(Value::as_str) == Some("trash") {
        return Ok(None);
    }
    Ok(Some(to_api(conn, state, ty, &row).await?))
}

/// Live objects matching `filter` (all live objects without one), oldest first,
/// at most [`MAX_ROWS`].
pub async fn find_in(
    conn: &mut PgConnection,
    state: &AppState,
    type_id: &str,
    filter: Option<&FieldFilter>,
) -> ApiResult<Vec<Value>> {
    let ty = &super::content_type(state, type_id)?;
    let shape = Shape::of(ty);
    let mut q = QueryBuilder::<Postgres>::new("SELECT to_jsonb(t) - 'search' FROM ");
    q.push(&shape.table).push(" t WHERE ");
    push_live(&mut q, ty);
    if let Some(f) = filter {
        q.push(" AND ");
        push_filter(&mut q, ty, f)?;
    }
    q.push(" ORDER BY t.created_at, t.id LIMIT ")
        .push_bind(MAX_ROWS + 1);
    let rows: Vec<Value> = q.build_query_scalar().fetch_all(&mut *conn).await?;
    if rows.len() as i64 > MAX_ROWS {
        return Err(too_many());
    }
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        if let Value::Object(row) = row {
            out.push(to_api(conn, state, ty, &row).await?);
        }
    }
    Ok(out)
}

/// How many live objects match `filter`.
pub async fn count_in(
    conn: &mut PgConnection,
    state: &AppState,
    type_id: &str,
    filter: Option<&FieldFilter>,
) -> ApiResult<i64> {
    let ty = &super::content_type(state, type_id)?;
    let mut q = QueryBuilder::<Postgres>::new("SELECT count(*) FROM ");
    q.push(ty.table()).push(" t WHERE ");
    push_live(&mut q, ty);
    if let Some(f) = filter {
        q.push(" AND ");
        push_filter(&mut q, ty, f)?;
    }
    Ok(q.build_query_scalar().fetch_one(&mut *conn).await?)
}

/// Ids of live objects matching `filter`, at most [`MAX_ROWS`] (else `too_many`).
pub async fn ids_in(
    conn: &mut PgConnection,
    state: &AppState,
    type_id: &str,
    filter: &FieldFilter,
) -> ApiResult<Vec<Uuid>> {
    let ty = &super::content_type(state, type_id)?;
    let mut q = QueryBuilder::<Postgres>::new("SELECT t.id FROM ");
    q.push(ty.table()).push(" t WHERE ");
    push_live(&mut q, ty);
    q.push(" AND ");
    push_filter(&mut q, ty, filter)?;
    q.push(" ORDER BY t.id LIMIT ").push_bind(MAX_ROWS + 1);
    let ids: Vec<Uuid> = q.build_query_scalar().fetch_all(&mut *conn).await?;
    if ids.len() as i64 > MAX_ROWS {
        return Err(too_many());
    }
    Ok(ids)
}

fn too_many() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::UNPROCESSABLE_ENTITY,
        "too_many",
        format!("More than {MAX_ROWS} items match; narrow the filter."),
    )
}

/// Excludes trashed editorial items and soft-deleted records.
fn push_live(q: &mut QueryBuilder<Postgres>, ty: &ObjectType) {
    match ty.class {
        Class::Editorial => q.push("t.status <> 'trash'"),
        Class::Record if ty.soft_delete() => q.push("t.deleted_at IS NULL"),
        Class::Record => q.push("true"),
    };
}

/// The column a filter field maps to, and the SQL type its value is cast to.
fn filter_column(ty: &ObjectType, field: &str) -> Option<(String, &'static str)> {
    match field {
        "id" | "author_id" => return Some((field.to_string(), "uuid")),
        "version" => return Some(("version".into(), "integer")),
        "created_at" | "updated_at" => return Some((field.to_string(), "timestamptz")),
        "status" | "locale" if ty.class == Class::Editorial => {
            return Some((field.to_string(), "text"));
        }
        "published_at" if ty.class == Class::Editorial => {
            return Some(("published_at".into(), "timestamptz"));
        }
        _ => {}
    }
    match storage(ty, field, ty.fields.get(field)?) {
        Storage::Column { column, sql_type } if sql_type != "jsonb" => Some((column, sql_type)),
        Storage::Fk { column, .. } => Some((column, "uuid")),
        _ => None,
    }
}

fn push_filter(q: &mut QueryBuilder<Postgres>, ty: &ObjectType, f: &FieldFilter) -> ApiResult<()> {
    let (column, cast) = filter_column(ty, &f.field).ok_or_else(|| {
        ApiError::new(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_filter",
            format!("“{}” can't be filtered on.", f.field),
        )
    })?;
    let text = match &f.value {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => {
            return Err(ApiError::new(
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_filter",
                "Filter values are single values.",
            ));
        }
    };
    q.push("t.").push(&column);
    match (text, f.op) {
        (None, Op::Eq) => {
            q.push(" IS NULL");
        }
        (None, Op::Ne) => {
            q.push(" IS NOT NULL");
        }
        (None, _) => {
            return Err(ApiError::new(
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_filter",
                "Only eq and ne compare with null.",
            ));
        }
        (Some(v), op) => {
            // The cast is from a fixed list; the value is a bind parameter.
            q.push(op.sql()).push_bind(v).push("::").push(cast);
        }
    }
    Ok(())
}

/// The API-shape map for a module write: drops keys the module can't set.
pub fn writable(mut input: Map<String, Value>) -> Map<String, Value> {
    for key in [
        "id",
        "type",
        "created_at",
        "updated_at",
        "path",
        "url",
        "deleted_at",
    ] {
        input.remove(key);
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_parse_from_sdk_names() {
        let f: FieldFilter = serde_json::from_value(
            serde_json::json!({ "field": "event", "op": "gte", "value": 1 }),
        )
        .expect("parses");
        assert_eq!(f.op, Op::Gte);
    }
}
