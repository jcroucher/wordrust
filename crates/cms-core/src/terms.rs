//! Taxonomy terms (`terms`) and their assignment to objects (`term_assignments`).

use std::collections::BTreeMap;

use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::error::{ApiError, ApiResult, pg_code};
use crate::routes::{self, LOCALE, RedirectTarget};
use crate::slug;

/// Deepest term tree walked when checking for parent cycles.
const MAX_DEPTH: u32 = 32;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Term {
    pub id: Uuid,
    pub taxonomy: String,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub parent_id: Option<Uuid>,
}

pub async fn list(pool: &PgPool, taxonomy: &str) -> sqlx::Result<Vec<Term>> {
    sqlx::query_as(
        "SELECT id, taxonomy, slug, name, description, parent_id
           FROM terms WHERE taxonomy = $1 AND locale = $2 ORDER BY terms.name, terms.id",
    )
    .bind(taxonomy)
    .bind(LOCALE)
    .fetch_all(pool)
    .await
}

pub async fn find_by_slug(pool: &PgPool, taxonomy: &str, slug: &str) -> sqlx::Result<Option<Term>> {
    let term: Option<Term> = sqlx::query_as(
        "SELECT id, taxonomy, slug, name, description, parent_id
           FROM terms WHERE taxonomy = $1 AND locale = $2 AND slug = $3",
    )
    .bind(taxonomy)
    .bind(LOCALE)
    .bind(slug)
    .fetch_optional(pool)
    .await?;
    if let Some(t) = &term {
        crate::cache::tag(format!("term:{}", t.id));
    }
    Ok(term)
}

/// Returns the term with this slug, creating it if missing. An empty slug is
/// derived from the name.
pub async fn ensure(
    conn: &mut PgConnection,
    taxonomy: &str,
    slug: &str,
    name: &str,
    description: &str,
    parent_id: Option<Uuid>,
) -> ApiResult<Term> {
    let slug = if slug.is_empty() {
        slug::slugify(name).ok_or_else(|| ApiError::field("name", "Enter a name."))?
    } else if slug::is_valid(slug) {
        slug.to_string()
    } else {
        slug::slugify(slug).ok_or_else(|| ApiError::field("slug", "Invalid slug."))?
    };
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(ApiError::field("name", "Use 1–200 characters."));
    }
    if let Some(parent) = parent_id {
        check_parent(conn, taxonomy, None, parent).await?;
    }
    sqlx::query(
        "INSERT INTO terms (id, taxonomy, slug, name, description, parent_id, locale)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (taxonomy, locale, slug) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(taxonomy)
    .bind(&slug)
    .bind(name)
    .bind(description)
    .bind(parent_id)
    .bind(LOCALE)
    .execute(&mut *conn)
    .await?;
    Ok(sqlx::query_as(
        "SELECT id, taxonomy, slug, name, description, parent_id
           FROM terms WHERE taxonomy = $1 AND locale = $2 AND slug = $3",
    )
    .bind(taxonomy)
    .bind(LOCALE)
    .bind(&slug)
    .fetch_one(&mut *conn)
    .await?)
}

/// Replaces the object's terms for one field, keeping the given order.
pub async fn assign(
    conn: &mut PgConnection,
    type_id: &str,
    object_id: Uuid,
    field: &str,
    taxonomy: &str,
    ids: &[Uuid],
) -> ApiResult<()> {
    let found: i64 =
        sqlx::query_scalar("SELECT count(*) FROM terms WHERE taxonomy = $1 AND id = ANY($2)")
            .bind(taxonomy)
            .bind(ids)
            .fetch_one(&mut *conn)
            .await?;
    let mut unique = ids.to_vec();
    unique.sort();
    unique.dedup();
    if usize::try_from(found).unwrap_or(0) != unique.len() {
        return Err(ApiError::field(field, "Contains an unknown term."));
    }
    sqlx::query("DELETE FROM term_assignments WHERE type = $1 AND object_id = $2 AND field = $3")
        .bind(type_id)
        .bind(object_id)
        .bind(field)
        .execute(&mut *conn)
        .await?;
    for (position, id) in ids.iter().enumerate() {
        sqlx::query(
            "INSERT INTO term_assignments (term_id, type, object_id, field, position)
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(type_id)
        .bind(object_id)
        .bind(field)
        .bind(i32::try_from(position).unwrap_or(i32::MAX))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// [`for_object`]'s statement (also EXPLAINed by the query-plan gate).
pub const FOR_OBJECT_SQL: &str = "SELECT field, term_id FROM term_assignments
          WHERE type = $1 AND object_id = $2
          ORDER BY term_assignments.field, term_assignments.position";

/// The object's term ids per field, in order.
pub async fn for_object(
    conn: &mut PgConnection,
    type_id: &str,
    object_id: Uuid,
) -> sqlx::Result<BTreeMap<String, Vec<Uuid>>> {
    let rows: Vec<(String, Uuid)> = sqlx::query_as(FOR_OBJECT_SQL)
        .bind(type_id)
        .bind(object_id)
        .fetch_all(conn)
        .await?;
    let mut out: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
    for (field, id) in rows {
        out.entry(field).or_default().push(id);
    }
    Ok(out)
}

/// The public archive path of a term, for taxonomies that have archives
/// (`core.category` → `/category/<slug>`, `core.tag` → `/tag/<slug>`).
pub fn archive_path(taxonomy: &str, slug: &str) -> Option<String> {
    match taxonomy {
        "core.category" => Some(format!("/category/{slug}")),
        "core.tag" => Some(format!("/tag/{slug}")),
        _ => None,
    }
}

pub async fn find(conn: &mut PgConnection, taxonomy: &str, id: Uuid) -> sqlx::Result<Option<Term>> {
    sqlx::query_as(
        "SELECT id, taxonomy, slug, name, description, parent_id
           FROM terms WHERE taxonomy = $1 AND id = $2",
    )
    .bind(taxonomy)
    .bind(id)
    .fetch_optional(conn)
    .await
}

/// Rejects a parent that is in another taxonomy, missing, the term itself or
/// one of its descendants (E03-12).
pub async fn check_parent(
    conn: &mut PgConnection,
    taxonomy: &str,
    id: Option<Uuid>,
    parent: Uuid,
) -> ApiResult<()> {
    let mut cursor = parent;
    for _ in 0..MAX_DEPTH {
        if Some(cursor) == id {
            return Err(ApiError::field(
                "parent_id",
                "A term can't be its own parent or ancestor.",
            ));
        }
        let next: Option<Option<Uuid>> =
            sqlx::query_scalar("SELECT parent_id FROM terms WHERE taxonomy = $1 AND id = $2")
                .bind(taxonomy)
                .bind(cursor)
                .fetch_optional(&mut *conn)
                .await?;
        match next {
            None => return Err(ApiError::field("parent_id", "The parent doesn't exist.")),
            Some(None) => return Ok(()),
            Some(Some(p)) => cursor = p,
        }
    }
    Err(ApiError::field("parent_id", "The term tree is too deep."))
}

/// Changes to a term. `None` leaves a value alone; `parent_id: Some(None)` moves
/// the term to the top level.
#[derive(Debug, Default)]
pub struct TermUpdate {
    pub name: Option<String>,
    pub slug: Option<String>,
    pub description: Option<String>,
    pub parent_id: Option<Option<Uuid>>,
}

/// Updates a term. A new parent is checked for cycles; a new slug must be free,
/// and the old archive URL becomes a 301 to the new one.
pub async fn update(
    conn: &mut PgConnection,
    taxonomy: &str,
    id: Uuid,
    changes: &TermUpdate,
) -> ApiResult<Term> {
    let current = find(conn, taxonomy, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let name = match &changes.name {
        Some(n) => {
            let n = n.trim();
            if n.is_empty() || n.chars().count() > 200 {
                return Err(ApiError::field("name", "Use 1–200 characters."));
            }
            n.to_string()
        }
        None => current.name.clone(),
    };
    let slug = match changes.slug.as_deref().map(str::trim) {
        None => current.slug.clone(),
        Some("") => slug::slugify(&name).ok_or_else(|| ApiError::field("slug", "Invalid slug."))?,
        Some(s) if slug::is_valid(s) => s.to_string(),
        Some(s) => slug::slugify(s).ok_or_else(|| ApiError::field("slug", "Invalid slug."))?,
    };
    let description = changes
        .description
        .clone()
        .unwrap_or_else(|| current.description.clone());
    if description.chars().count() > 2000 {
        return Err(ApiError::field(
            "description",
            "Use at most 2000 characters.",
        ));
    }
    let parent_id = changes.parent_id.unwrap_or(current.parent_id);
    if let Some(parent) = parent_id
        && parent_id != current.parent_id
    {
        check_parent(conn, taxonomy, Some(id), parent).await?;
    }
    let result = sqlx::query(
        "UPDATE terms SET name = $3, slug = $4, description = $5, parent_id = $6
          WHERE taxonomy = $1 AND id = $2",
    )
    .bind(taxonomy)
    .bind(id)
    .bind(&name)
    .bind(&slug)
    .bind(&description)
    .bind(parent_id)
    .execute(&mut *conn)
    .await;
    if let Err(e) = result {
        return Err(if pg_code(&e).as_deref() == Some("23505") {
            ApiError::conflict("slug_taken", format!("The slug “{slug}” is already used."))
        } else {
            e.into()
        });
    }
    if slug != current.slug
        && let (Some(old), Some(new)) = (
            archive_path(taxonomy, &current.slug),
            archive_path(taxonomy, &slug),
        )
    {
        // Earlier redirects to the old archive follow it to the new one.
        sqlx::query(
            "UPDATE routes SET location = $3
              WHERE locale = $1 AND kind = 'redirect' AND location = $2",
        )
        .bind(LOCALE)
        .bind(&old)
        .bind(&new)
        .execute(&mut *conn)
        .await?;
        sqlx::query("DELETE FROM routes WHERE locale = $1 AND path = $2 AND kind = 'redirect'")
            .bind(LOCALE)
            .bind(&new)
            .execute(&mut *conn)
            .await?;
        routes::add_redirect(conn, &old, RedirectTarget::Location(&new)).await?;
    }
    find(conn, taxonomy, id)
        .await?
        .ok_or_else(ApiError::not_found)
}

/// Deletes a term. Its children move up to its parent, and its assignments go
/// (the items themselves stay).
pub async fn delete(conn: &mut PgConnection, taxonomy: &str, id: Uuid) -> ApiResult<Term> {
    let term = find(conn, taxonomy, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    sqlx::query("UPDATE terms SET parent_id = $3 WHERE taxonomy = $1 AND parent_id = $2")
        .bind(taxonomy)
        .bind(id)
        .bind(term.parent_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM terms WHERE taxonomy = $1 AND id = $2")
        .bind(taxonomy)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(term)
}

/// The term and all its descendants (E03-12 "including children").
pub async fn with_descendants(conn: &mut PgConnection, id: Uuid) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "WITH RECURSIVE sub(id, depth) AS (
           SELECT $1::uuid, 0
           UNION
           SELECT c.id, sub.depth + 1 FROM terms c JOIN sub ON c.parent_id = sub.id
            WHERE sub.depth < $2
         )
         SELECT DISTINCT id FROM sub",
    )
    .bind(id)
    .bind(i32::try_from(MAX_DEPTH).unwrap_or(32))
    .fetch_all(conn)
    .await
}

/// How many items of any type use each term of `taxonomy`.
pub async fn usage_counts(pool: &PgPool, taxonomy: &str) -> sqlx::Result<BTreeMap<Uuid, i64>> {
    let rows: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT a.term_id, count(DISTINCT (a.type, a.object_id))
           FROM term_assignments a JOIN terms t ON t.id = a.term_id
          WHERE t.taxonomy = $1 GROUP BY a.term_id",
    )
    .bind(taxonomy)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}
