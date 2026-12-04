//! The route table: one canonical path per published-able object, plus redirects.
//!
//! Paths are stored normalised: a leading `/`, no trailing `/` (except `/` itself).

use chrono::{DateTime, Datelike, Utc};
use cms_schema::model::ObjectType;
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};

pub const LOCALE: &str = "en";

#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
pub struct Route {
    pub path: String,
    pub target_type: Option<String>,
    pub target_id: Option<Uuid>,
    pub kind: String,
    pub status_code: i32,
    pub location: Option<String>,
}

/// What a route lookup resolved to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Resolved {
    Object { type_id: String, id: Uuid },
    Redirect { location: String, status: u16 },
}

/// Normalises a request or stored path.
pub fn normalize(path: &str) -> String {
    let path = path.split(['?', '#']).next().unwrap_or("");
    let trimmed = path.trim().trim_matches('/');
    let mut out = String::with_capacity(trimmed.len() + 1);
    out.push('/');
    let mut prev_slash = true;
    for c in trimmed.chars() {
        if c == '/' {
            if !prev_slash {
                out.push('/');
            }
            prev_slash = true;
        } else {
            out.push(c);
            prev_slash = false;
        }
    }
    out
}

/// Values a route pattern can use.
pub struct PathInputs<'a> {
    pub slug: &'a str,
    /// `published_at`, falling back to `created_at` for unpublished items.
    pub date: DateTime<Utc>,
    /// The parent's canonical path (for `{path}`), if the type is hierarchical.
    pub parent_path: Option<&'a str>,
    pub field: &'a dyn Fn(&str) -> Option<String>,
}

/// Expands the type's public route pattern. Types without a public route get
/// `/<type-name>/<slug>` so every object still has a stable preview URL.
pub fn expand(ty: &ObjectType, inputs: &PathInputs<'_>) -> String {
    let fallback = format!("/{}/{{slug}}", ty.name());
    let pattern = ty
        .routes
        .get("public")
        .map(String::as_str)
        .unwrap_or(&fallback);
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(len) = rest[start..].find('}') else {
            break;
        };
        let name = &rest[start + 1..start + len];
        let value = match name {
            "slug" => inputs.slug.to_string(),
            "yyyy" => format!("{:04}", inputs.date.year()),
            "mm" => format!("{:02}", inputs.date.month()),
            "dd" => format!("{:02}", inputs.date.day()),
            "path" => match inputs.parent_path {
                Some(p) if p != "/" => format!("{}/{}", p.trim_matches('/'), inputs.slug),
                _ => inputs.slug.to_string(),
            },
            other => (inputs.field)(other).unwrap_or_default(),
        };
        out.push_str(&value);
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    normalize(&out)
}

/// [`lookup`]'s statement (also EXPLAINed by the query-plan gate).
pub const LOOKUP_SQL: &str = "SELECT path, target_type, target_id, kind, status_code, location
           FROM routes WHERE locale = $1 AND path = $2";

/// [`canonical_path`]'s statement.
pub const CANONICAL_SQL: &str = "SELECT path FROM routes
          WHERE target_type = $1 AND target_id = $2 AND locale = $3 AND kind = 'object'";

pub async fn lookup(pool: &PgPool, path: &str) -> sqlx::Result<Option<Route>> {
    sqlx::query_as(LOOKUP_SQL)
        .bind(LOCALE)
        .bind(normalize(path))
        .fetch_optional(pool)
        .await
}

/// Resolves a request path to an object or a redirect target.
pub async fn resolve(pool: &PgPool, path: &str) -> sqlx::Result<Option<Resolved>> {
    let Some(route) = lookup(pool, path).await? else {
        return Ok(None);
    };
    let status = u16::try_from(route.status_code).unwrap_or(301);
    match (
        route.kind.as_str(),
        route.target_type,
        route.target_id,
        route.location,
    ) {
        ("object", Some(type_id), Some(id), _) => Ok(Some(Resolved::Object { type_id, id })),
        ("redirect", _, _, Some(location)) => Ok(Some(Resolved::Redirect { location, status })),
        ("redirect", Some(type_id), Some(id), None) => {
            // The target's canonical route changing tags it (migration 0014).
            crate::cache::tag(format!("obj:{type_id}:{id}"));
            let mut conn = pool.acquire().await?;
            Ok(canonical_path(&mut conn, &type_id, id)
                .await?
                .filter(|p| *p != normalize(path))
                .map(|location| Resolved::Redirect { location, status }))
        }
        _ => Ok(None),
    }
}

/// [`resolve`] through the query tier (E15-08): a public request's route
/// lookup costs no round trip while the path's routes are unchanged. Writes to
/// `routes` send `path:<path>` (migration 0014); unknown paths aren't kept.
pub async fn resolve_cached(
    state: &crate::state::AppState,
    path: &str,
) -> ApiResult<Option<Resolved>> {
    let path = normalize(path);
    let value = crate::cache::memo(state, &format!("core:route|{path}"), || async {
        crate::cache::tag(format!("path:{path}"));
        let resolved = resolve(&state.pool, &path).await?;
        serde_json::to_value(resolved).map_err(|e| ApiError::internal(e.to_string()))
    })
    .await?;
    serde_json::from_value(value).map_err(|e| ApiError::internal(e.to_string()))
}

pub async fn canonical_path(
    conn: &mut PgConnection,
    type_id: &str,
    id: Uuid,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(CANONICAL_SQL)
        .bind(type_id)
        .bind(id)
        .bind(LOCALE)
        .fetch_optional(conn)
        .await
}

/// Whether `path` is free for `(type_id, id)`: unused, a redirect, or already its own.
pub async fn is_available(
    conn: &mut PgConnection,
    path: &str,
    type_id: &str,
    id: Uuid,
) -> sqlx::Result<bool> {
    let row: Option<(String, Option<String>, Option<Uuid>)> = sqlx::query_as(
        "SELECT kind, target_type, target_id FROM routes WHERE locale = $1 AND path = $2",
    )
    .bind(LOCALE)
    .bind(path)
    .fetch_optional(conn)
    .await?;
    Ok(match row {
        None => true,
        Some((kind, t, i)) => {
            kind == "redirect" || (t.as_deref() == Some(type_id) && i == Some(id))
        }
    })
}

/// Points the object's canonical route at `path`. When the path changes and
/// `redirect_old` is set (the object was public), the old path becomes a 301.
pub async fn set_canonical(
    conn: &mut PgConnection,
    type_id: &str,
    id: Uuid,
    path: &str,
    redirect_old: bool,
) -> ApiResult<()> {
    let path = normalize(path);
    if path == "/" {
        return Err(ApiError::field("slug", "This would replace the home page."));
    }
    let current = canonical_path(conn, type_id, id).await?;
    if current.as_deref() == Some(path.as_str()) {
        return Ok(());
    }
    if !is_available(conn, &path, type_id, id).await? {
        return Err(ApiError::conflict(
            "path_taken",
            format!("Another item already uses {path}."),
        ));
    }
    // A redirect sitting on the new path gives way to the real page.
    sqlx::query("DELETE FROM routes WHERE locale = $1 AND path = $2 AND kind = 'redirect'")
        .bind(LOCALE)
        .bind(&path)
        .execute(&mut *conn)
        .await?;
    if let Some(old) = current {
        let sql = if redirect_old {
            "UPDATE routes SET kind = 'redirect', status_code = 301 WHERE locale = $1 AND path = $2"
        } else {
            "DELETE FROM routes WHERE locale = $1 AND path = $2"
        };
        sqlx::query(sql)
            .bind(LOCALE)
            .bind(&old)
            .execute(&mut *conn)
            .await?;
    }
    sqlx::query(
        "INSERT INTO routes (path, locale, target_type, target_id, kind, status_code)
         VALUES ($1, $2, $3, $4, 'object', 200)",
    )
    .bind(&path)
    .bind(LOCALE)
    .bind(type_id)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Where a redirect points.
pub enum RedirectTarget<'a> {
    /// The object's current canonical path (follows later slug changes).
    Object { type_id: &'a str, id: Uuid },
    /// A fixed path or absolute URL.
    Location(&'a str),
}

/// Adds a 301 from `from` unless the path is already in use. Returns whether it
/// was added. Used by the importer for old WordPress permalinks.
pub async fn add_redirect(
    conn: &mut PgConnection,
    from: &str,
    target: RedirectTarget<'_>,
) -> sqlx::Result<bool> {
    let from = normalize(from);
    let (t, i, loc) = match target {
        RedirectTarget::Object { type_id, id } => (Some(type_id), Some(id), None),
        RedirectTarget::Location(l) => (None, None, Some(l)),
    };
    let added = sqlx::query(
        "INSERT INTO routes (path, locale, target_type, target_id, kind, status_code, location)
         VALUES ($1, $2, $3, $4, 'redirect', 301, $5)
         ON CONFLICT (locale, path) DO NOTHING",
    )
    .bind(&from)
    .bind(LOCALE)
    .bind(t)
    .bind(i)
    .bind(loc)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(added == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn normalize_paths() {
        assert_eq!(normalize(""), "/");
        assert_eq!(normalize("/"), "/");
        assert_eq!(normalize("about/"), "/about");
        assert_eq!(normalize("//a//b/?x=1"), "/a/b");
    }

    fn ty(route: &str) -> ObjectType {
        let src = format!(
            r#"id = "core.x"
version = 1
class = "editorial"
label = {{ one = "X", many = "Xs" }}
permissions = {{ read = "public", write = "w" }}
routes = {{ public = "{route}" }}
[fields]
title = {{ type = "text" }}
slug = {{ type = "slug" }}
"#
        );
        cms_schema::load::parse("x.toml", &src).unwrap()
    }

    #[test]
    fn expand_patterns() {
        let date = Utc.with_ymd_and_hms(2026, 3, 7, 0, 0, 0).unwrap();
        let none = |_: &str| None;
        let inputs = |parent| PathInputs {
            slug: "hello",
            date,
            parent_path: parent,
            field: &none,
        };
        assert_eq!(
            expand(&ty("/{yyyy}/{mm}/{slug}"), &inputs(None)),
            "/2026/03/hello"
        );
        assert_eq!(expand(&ty("/{path}"), &inputs(None)), "/hello");
        assert_eq!(
            expand(&ty("/{path}"), &inputs(Some("/about/team"))),
            "/about/team/hello"
        );
    }
}
