//! Re-routing every item of a type after its permalink pattern changed
//! (E04-10 permalink settings). Public items keep their old path as a 301.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use cms_schema::model::ObjectType;
use serde_json::Value;
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use super::shape::Shape;
use super::write::is_public;
use crate::error::{ApiError, ApiResult};
use crate::routes::{self, PathInputs};
use crate::state::AppState;

/// Recomputes the canonical path of every item of `ty` (already carrying the
/// new pattern) in one transaction. Fails, changing nothing, when two items
/// would share a path or a path belongs to something else. Returns how many
/// paths changed. Hierarchical types (`/{path}`) aren't supported.
pub async fn reroute_all(state: &AppState, ty: &ObjectType) -> ApiResult<u64> {
    let shape = Shape::of(ty);
    if shape.parent.is_some() {
        return Err(ApiError::field(
            "permalinks",
            "Hierarchical types keep their parent-based paths.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let mut q = QueryBuilder::<Postgres>::new("SELECT to_jsonb(t) - 'search' FROM ");
    q.push(&shape.table).push(" t ORDER BY t.id");
    let rows: Vec<Value> = q.build_query_scalar().fetch_all(&mut *tx).await?;
    let mut seen = HashSet::new();
    let mut changed = 0u64;
    for row in rows {
        let Some(row) = row.as_object() else { continue };
        let Some(id) = row
            .get("id")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Uuid>().ok())
        else {
            continue;
        };
        let date_of = |k: &str| {
            row.get(k)
                .and_then(Value::as_str)
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.to_utc())
        };
        let published_at = date_of("published_at");
        let id_text = id.to_string();
        let slug = shape
            .slug
            .and_then(|(f, _)| row.get(f))
            .and_then(Value::as_str)
            .unwrap_or(&id_text);
        let field = |name: &str| row.get(name).and_then(Value::as_str).map(str::to_string);
        let path = routes::expand(
            ty,
            &PathInputs {
                slug,
                date: published_at
                    .or_else(|| date_of("created_at"))
                    .unwrap_or_else(Utc::now),
                parent_path: None,
                field: &field,
            },
        );
        if !seen.insert(path.clone()) {
            return Err(ApiError::conflict(
                "path_taken",
                format!(
                    "Two items would share {path}. Choose a pattern with more of the date in it."
                ),
            ));
        }
        let before = routes::canonical_path(&mut tx, &ty.id, id).await?;
        if before.as_deref() == Some(path.as_str()) {
            continue;
        }
        let status = row
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        routes::set_canonical(&mut tx, &ty.id, id, &path, is_public(status, published_at)).await?;
        changed += 1;
    }
    tx.commit().await?;
    Ok(changed)
}
