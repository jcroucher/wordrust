//! Manual redirect rules (E04-10): exact paths and path prefixes, managed by
//! editors in the admin.
//!
//! Automatic redirects (slug changes, renamed terms, imported WordPress URLs)
//! live in the route table ([`crate::routes`]); rules are consulted only when the
//! route table has nothing for a path, so a real page always wins. An exact rule
//! beats a prefix rule, and the longest prefix wins. A prefix rule keeps the rest
//! of the path: `/old` → `/new` sends `/old/a/b` to `/new/a/b`.
//!
//! Loops are rejected when a rule is saved: the chain from the rule's source is
//! followed through the route table and every rule (including the new one), and
//! the save fails if it comes back to a path it has seen or runs too long.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::error::{ApiError, ApiResult, pg_code};
use crate::routes::{self, LOCALE};

/// Longest source or target accepted.
const MAX_LEN: usize = 2000;
/// Most hops followed when checking a new rule for loops.
const MAX_HOPS: usize = 20;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Rule {
    pub id: Uuid,
    pub source: String,
    /// `exact` or `prefix`.
    #[serde(rename = "match")]
    #[sqlx(rename = "match")]
    pub match_kind: String,
    pub target: String,
    pub status_code: i32,
    pub note: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A rule as submitted (create or replace).
#[derive(Debug, Clone, Deserialize)]
pub struct RuleInput {
    pub source: String,
    #[serde(rename = "match", default = "exact")]
    pub match_kind: String,
    pub target: String,
    #[serde(default = "moved_permanently")]
    pub status_code: i32,
    #[serde(default)]
    pub note: String,
}

fn exact() -> String {
    "exact".into()
}

fn moved_permanently() -> i32 {
    301
}

macro_rules! columns {
    () => {
        "id, source, match, target, status_code, note, created_at, updated_at"
    };
}

pub async fn list(pool: &PgPool) -> sqlx::Result<Vec<Rule>> {
    sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM redirect_rules WHERE locale = $1 ORDER BY source, match"
    ))
    .bind(LOCALE)
    .fetch_all(pool)
    .await
}

/// Where a rule sends `path`: exact first, then the longest matching prefix.
pub async fn find_match(pool: &PgPool, path: &str) -> sqlx::Result<Option<(String, u16)>> {
    let mut conn = pool.acquire().await?;
    matching(&mut conn, &routes::normalize(path)).await
}

async fn matching(conn: &mut PgConnection, path: &str) -> sqlx::Result<Option<(String, u16)>> {
    let rule: Option<(String, String, String, i32)> = sqlx::query_as(
        "SELECT source, match, target, status_code FROM redirect_rules
          WHERE locale = $1
            AND ((match = 'exact' AND source = $2)
              OR (match = 'prefix' AND ($2 = source OR starts_with($2, source || '/'))))
          ORDER BY (match = 'exact') DESC, length(source) DESC
          LIMIT 1",
    )
    .bind(LOCALE)
    .bind(path)
    .fetch_optional(conn)
    .await?;
    Ok(rule.map(|(source, kind, target, status)| {
        let location = if kind == "prefix" {
            join(&target, &path[source.len()..])
        } else {
            target
        };
        (location, u16::try_from(status).unwrap_or(301))
    }))
}

/// `target` plus the rest of a prefix-matched path (`""` or `/…`).
fn join(target: &str, rest: &str) -> String {
    if rest.is_empty() {
        return target.to_string();
    }
    let (base, query) = match target.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (target, None),
    };
    let mut out = format!("{}{rest}", base.trim_end_matches('/'));
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    out
}

/// Validates and normalises a rule.
fn validate(input: &RuleInput) -> ApiResult<RuleInput> {
    let raw = input.source.trim();
    if !raw.starts_with('/') || raw.starts_with("//") || raw.len() > MAX_LEN {
        return Err(ApiError::field(
            "source",
            "Enter a path on this site, starting with /.",
        ));
    }
    let source = routes::normalize(raw);
    if source == "/" {
        return Err(ApiError::field(
            "source",
            "The home page can't be redirected.",
        ));
    }
    if !matches!(input.match_kind.as_str(), "exact" | "prefix") {
        return Err(ApiError::field("match", "Choose exact or prefix."));
    }
    let target = input.target.trim().to_string();
    let site_path = target.starts_with('/') && !target.starts_with("//");
    let absolute = url::Url::parse(&target)
        .ok()
        .is_some_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some());
    if target.is_empty()
        || target.len() > MAX_LEN
        || !(site_path || absolute)
        || target.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ApiError::field(
            "target",
            "Enter a path on this site (starting with /) or a full http(s) URL.",
        ));
    }
    if !matches!(input.status_code, 301 | 302) {
        return Err(ApiError::field("status_code", "Use 301 or 302."));
    }
    if input.note.chars().count() > 500 {
        return Err(ApiError::field("note", "Use at most 500 characters."));
    }
    Ok(RuleInput {
        source,
        match_kind: input.match_kind.clone(),
        target,
        status_code: input.status_code,
        note: input.note.trim().to_string(),
    })
}

/// Creates a rule (`id: None`) or replaces rule `id`, inside the caller's
/// transaction. An exact rule may not sit on a page's path; it replaces an
/// automatic redirect there. Rejects loops.
pub async fn save(
    conn: &mut PgConnection,
    id: Option<Uuid>,
    input: &RuleInput,
    actor: Option<Uuid>,
    base_url: &str,
) -> ApiResult<Rule> {
    let rule = validate(input)?;
    let existing: Option<String> =
        sqlx::query_scalar("SELECT kind FROM routes WHERE locale = $1 AND path = $2")
            .bind(LOCALE)
            .bind(&rule.source)
            .fetch_optional(&mut *conn)
            .await?;
    match existing.as_deref() {
        Some("object") => {
            return Err(ApiError::conflict(
                "path_taken",
                format!(
                    "{} is the address of an item; change that item instead.",
                    rule.source
                ),
            ));
        }
        Some(_) if rule.match_kind == "exact" => {
            sqlx::query("DELETE FROM routes WHERE locale = $1 AND path = $2 AND kind = 'redirect'")
                .bind(LOCALE)
                .bind(&rule.source)
                .execute(&mut *conn)
                .await?;
        }
        _ => {}
    }
    let result = match id {
        None => {
            sqlx::query_as(concat!("INSERT INTO redirect_rules (id, locale, source, match, target, status_code, note, created_by)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING ", columns!(), ""))
            .bind(Uuid::now_v7())
            .bind(LOCALE)
            .bind(&rule.source)
            .bind(&rule.match_kind)
            .bind(&rule.target)
            .bind(rule.status_code)
            .bind(&rule.note)
            .bind(actor)
            .fetch_one(&mut *conn)
            .await
        }
        Some(id) => sqlx::query_as(concat!("UPDATE redirect_rules
                SET source = $3, match = $4, target = $5, status_code = $6, note = $7, updated_at = now()
              WHERE locale = $1 AND id = $2 RETURNING ", columns!(), ""))
        .bind(LOCALE)
        .bind(id)
        .bind(&rule.source)
        .bind(&rule.match_kind)
        .bind(&rule.target)
        .bind(rule.status_code)
        .bind(&rule.note)
        .fetch_optional(&mut *conn)
        .await
        .and_then(|r| r.ok_or(sqlx::Error::RowNotFound)),
    };
    let saved: Rule = match result {
        Ok(r) => r,
        Err(sqlx::Error::RowNotFound) => return Err(ApiError::not_found()),
        Err(e) if pg_code(&e).as_deref() == Some("23505") => {
            return Err(ApiError::conflict(
                "redirect_exists",
                format!(
                    "There is already a {} rule for {}.",
                    rule.match_kind, rule.source
                ),
            ));
        }
        Err(e) => return Err(e.into()),
    };
    check_loops(conn, &saved, base_url).await?;
    Ok(saved)
}

pub async fn delete(conn: &mut PgConnection, id: Uuid) -> ApiResult<Rule> {
    sqlx::query_as(concat!(
        "DELETE FROM redirect_rules WHERE locale = $1 AND id = $2 RETURNING ",
        columns!(),
        ""
    ))
    .bind(LOCALE)
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or_else(ApiError::not_found)
}

/// Follows the redirect chain from the rule's source (and, for a prefix rule,
/// from a path below it) and fails if it loops. Runs after the rule is written,
/// inside the same transaction, so the rule itself takes part.
async fn check_loops(conn: &mut PgConnection, rule: &Rule, base_url: &str) -> ApiResult<()> {
    let mut starts = vec![rule.source.clone()];
    if rule.match_kind == "prefix" {
        starts.push(format!("{}/loop-check", rule.source));
    }
    for start in starts {
        let mut seen = HashSet::new();
        let mut path = start;
        for _ in 0..=MAX_HOPS {
            if !seen.insert(path.clone()) {
                return Err(loop_error(rule));
            }
            match next_hop(conn, &path, base_url).await? {
                Some(next) => path = next,
                None => break,
            }
        }
        if seen.len() > MAX_HOPS {
            return Err(loop_error(rule));
        }
    }
    Ok(())
}

fn loop_error(rule: &Rule) -> ApiError {
    ApiError::new(
        axum::http::StatusCode::UNPROCESSABLE_ENTITY,
        "redirect_loop",
        format!(
            "This rule would make a redirect loop: {} leads back to itself.",
            rule.source
        ),
    )
}

/// A route table row: kind, target type, target id, location.
type RouteRow = (String, Option<String>, Option<Uuid>, Option<String>);

/// Where a request for `path` is redirected on this site, if anywhere.
/// Off-site targets end the chain.
async fn next_hop(
    conn: &mut PgConnection,
    path: &str,
    base_url: &str,
) -> ApiResult<Option<String>> {
    let route: Option<RouteRow> = sqlx::query_as(
        "SELECT kind, target_type, target_id, location FROM routes WHERE locale = $1 AND path = $2",
    )
    .bind(LOCALE)
    .bind(path)
    .fetch_optional(&mut *conn)
    .await?;
    let location = match route {
        Some((kind, _, _, _)) if kind == "object" => return Ok(None),
        Some((_, _, _, Some(location))) => location,
        Some((_, Some(type_id), Some(id), None)) => {
            match routes::canonical_path(conn, &type_id, id).await? {
                Some(p) => p,
                None => return Ok(None),
            }
        }
        Some(_) => return Ok(None),
        None => match matching(conn, path).await? {
            Some((location, _)) => location,
            None => return Ok(None),
        },
    };
    Ok(local_path(&location, base_url))
}

/// The site path of a redirect location, or `None` for another site.
fn local_path(location: &str, base_url: &str) -> Option<String> {
    if location.starts_with('/') && !location.starts_with("//") {
        return Some(routes::normalize(location));
    }
    let target = url::Url::parse(location).ok()?;
    let base = url::Url::parse(base_url).ok()?;
    (target.host() == base.host() && target.port_or_known_default() == base.port_or_known_default())
        .then(|| routes::normalize(target.path()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(source: &str, kind: &str, target: &str) -> RuleInput {
        RuleInput {
            source: source.into(),
            match_kind: kind.into(),
            target: target.into(),
            status_code: 301,
            note: String::new(),
        }
    }

    #[test]
    fn prefix_targets_keep_the_rest_of_the_path() {
        assert_eq!(join("/new", "/a/b"), "/new/a/b");
        assert_eq!(join("/new/", "/a"), "/new/a");
        assert_eq!(join("https://x.org/n?k=1", "/a"), "https://x.org/n/a?k=1");
        assert_eq!(join("/new", ""), "/new");
    }

    #[test]
    fn rules_are_validated_and_normalised() {
        let ok = validate(&input("/Old/Path/", "exact", "/new")).unwrap();
        assert_eq!(ok.source, "/Old/Path");
        assert!(validate(&input("/", "prefix", "/x")).is_err(), "home page");
        assert!(
            validate(&input("old", "exact", "/x")).is_err(),
            "relative source"
        );
        assert!(validate(&input("//evil", "exact", "/x")).is_err());
        assert!(validate(&input("/a", "regex", "/x")).is_err());
        assert!(validate(&input("/a", "exact", "javascript:alert(1)")).is_err());
        assert!(validate(&input("/a", "exact", "//evil.example")).is_err());
        assert!(validate(&input("/a", "exact", "/b c")).is_err());
        assert!(validate(&input("/a", "exact", "https://example.org/x")).is_ok());
        let mut bad = input("/a", "exact", "/b");
        bad.status_code = 307;
        assert!(validate(&bad).is_err());
    }

    #[test]
    fn local_paths() {
        let base = "http://test.local";
        assert_eq!(local_path("/a/", base).as_deref(), Some("/a"));
        assert_eq!(
            local_path("http://test.local/b", base).as_deref(),
            Some("/b")
        );
        assert_eq!(local_path("https://elsewhere.org/b", base), None);
    }
}
