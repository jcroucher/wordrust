//! The domain change flow (E04-13). After the site moves to a new URL
//! (`CMS_BASE_URL`), `cms domain change --from <old url>` (or the admin API):
//!
//! 1. records the change (`domain_changes`) and the old host in the
//!    `site.previous_hosts` setting, and `site.base_url`;
//! 2. queues the core job [`JOB`], which rewrites absolute links to the old
//!    host in every rich-text field: Tiptap `href`/`src`/`url` attributes by an
//!    AST walk, and `legacyHtml` blocks with lol_html. It works in batches and
//!    stores its cursor after each one, so a killed job resumes where it
//!    stopped (the job queue retries it);
//! 3. answers requests for an old host with a 301 to the same path on the
//!    new base ([`redirect_old_host`]).
//!
//! Rewritten items get a new `version` (which also invalidates their cached
//! HTML); one audit row records the whole change rather than a revision per
//! item [I].

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use cms_schema::model::{FieldType, Storage, storage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::audit;
use crate::error::{ApiError, ApiResult};
use crate::jobs::{self, NewJob};
use crate::settings;
use crate::state::AppState;

/// The core job that rewrites rich text after a domain change.
pub const JOB: &str = "core.domain-change";
/// Rows rewritten per transaction.
pub const BATCH: i64 = 50;
pub const PREVIOUS_HOSTS: &str = "site.previous_hosts";
pub const BASE_URL: &str = "site.base_url";

/// A site origin: scheme, host and optional port, without a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub scheme: String,
    /// Lowercase host, with `:port` when not the default.
    pub host: String,
}

impl Origin {
    pub fn parse(raw: &str) -> ApiResult<Self> {
        let url = url::Url::parse(raw.trim())
            .map_err(|_| ApiError::field("from", "Give a full URL, like https://old.example."))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(ApiError::field("from", "Use an http or https URL."));
        }
        let host = url
            .host_str()
            .ok_or_else(|| ApiError::field("from", "The URL has no host."))?
            .to_ascii_lowercase();
        let host = match url.port() {
            Some(p) => format!("{host}:{p}"),
            None => host,
        };
        Ok(Self {
            scheme: url.scheme().to_string(),
            host,
        })
    }
}

/// Rewrites one URL: an absolute (or scheme-relative) URL on `old_host`
/// becomes the same path on `new_base`. Anything else is returned unchanged.
pub fn rewrite_url(url: &str, old_host: &str, new_base: &str) -> Option<String> {
    let lower = url.to_ascii_lowercase();
    let rest_at = ["https://", "http://", "//"].iter().find_map(|p| {
        let after = lower.strip_prefix(p)?;
        let after = after.strip_prefix(old_host)?;
        let boundary = after.is_empty() || after.starts_with(['/', '?', '#']);
        boundary.then_some(url.len() - after.len())
    })?;
    let rest = &url[rest_at..];
    let rest = if rest.is_empty() { "/" } else { rest };
    Some(format!("{}{rest}", new_base.trim_end_matches('/')))
}

/// Rewrites one `srcset` value (`url descriptor, url descriptor, …`).
fn rewrite_srcset(v: &str, old_host: &str, new_base: &str) -> String {
    v.split(',')
        .map(|part| {
            let part = part.trim();
            let (u, d) = part.split_once(' ').unwrap_or((part, ""));
            let u = rewrite_url(u, old_host, new_base).unwrap_or_else(|| u.to_string());
            if d.is_empty() { u } else { format!("{u} {d}") }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Rewrites URLs in legacy HTML (`href`, `src`, `srcset`, `poster`).
fn rewrite_html(html: &str, old_host: &str, new_base: &str) -> Option<String> {
    use lol_html::{RewriteStrSettings, element, rewrite_str};
    if !html.to_ascii_lowercase().contains(old_host) {
        return None;
    }
    let out = rewrite_str(
        html,
        RewriteStrSettings::new().append_element_content_handler(element!(
            "[href], [src], [srcset], [poster]",
            |el| {
                for name in ["href", "src", "srcset", "poster"] {
                    if let Some(v) = el.get_attribute(name) {
                        let new = if name == "srcset" {
                            rewrite_srcset(&v, old_host, new_base)
                        } else {
                            rewrite_url(&v, old_host, new_base).unwrap_or_else(|| v.clone())
                        };
                        if new != v {
                            el.set_attribute(name, &new)?;
                        }
                    }
                }
                Ok(())
            }
        )),
    )
    .ok()?;
    (out != html).then_some(out)
}

/// Rewrites a Tiptap document in place; returns how many URLs changed.
pub fn rewrite_doc(doc: &mut Value, old_host: &str, new_base: &str) -> usize {
    let mut n = 0;
    match doc {
        Value::Object(map) => {
            let is_legacy = map.get("type").and_then(Value::as_str) == Some("legacyHtml");
            for (key, v) in map.iter_mut() {
                match v {
                    Value::String(s) if matches!(key.as_str(), "href" | "src" | "url") => {
                        if let Some(new) = rewrite_url(s, old_host, new_base) {
                            *s = new;
                            n += 1;
                        }
                    }
                    Value::Object(attrs) if is_legacy && key == "attrs" => {
                        if let Some(Value::String(html)) = attrs.get_mut("html")
                            && let Some(new) = rewrite_html(html, old_host, new_base)
                        {
                            *html = new;
                            n += 1;
                        }
                        n += rewrite_doc(v, old_host, new_base);
                    }
                    _ => n += rewrite_doc(v, old_host, new_base),
                }
            }
        }
        Value::Array(items) => {
            for v in items {
                n += rewrite_doc(v, old_host, new_base);
            }
        }
        _ => {}
    }
    n
}

/// One recorded change.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct DomainChange {
    pub id: Uuid,
    pub old_host: String,
    pub new_base: String,
    pub status: String,
    pub items_scanned: i64,
    pub items_rewritten: i64,
    pub links_rewritten: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub finished_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct JobPayload {
    change_id: Uuid,
}

/// Starts a change from `old` to the configured base URL: records it, adds
/// the old host to the redirect list and queues the rewrite job.
pub async fn start(state: &AppState, old: &str, user: Option<Uuid>) -> ApiResult<DomainChange> {
    let old = Origin::parse(old)?;
    let new_base = state.config.base().to_string();
    let new = Origin::parse(&new_base)?;
    if new.host == old.host {
        return Err(ApiError::field(
            "from",
            "That's the current site address. Set CMS_BASE_URL to the new address first.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let change: DomainChange = sqlx::query_as(
        "INSERT INTO domain_changes (id, old_host, new_base, created_by)
         VALUES ($1, $2, $3, $4)
         RETURNING id, old_host, new_base, status, items_scanned, items_rewritten,
                   links_rewritten, created_at, finished_at",
    )
    .bind(Uuid::now_v7())
    .bind(&old.host)
    .bind(&new_base)
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    jobs::enqueue(
        &mut *tx,
        NewJob {
            max_attempts: 25,
            ..NewJob::new(
                JOB,
                serde_json::to_vec(&JobPayload {
                    change_id: change.id,
                })
                .expect("payload serialises"),
            )
        },
    )
    .await?;
    audit::record(
        &mut *tx,
        user,
        "site.domain_change",
        Some(&format!("domain_change:{}", change.id)),
        json!({ "old_host": old.host, "new_base": new_base }),
    )
    .await?;
    tx.commit().await?;
    let mut hosts = previous_hosts(&state.pool).await?;
    if !hosts.contains(&old.host) {
        hosts.push(old.host.clone());
    }
    // The new host must never redirect to itself (a change back).
    hosts.retain(|h| *h != new.host);
    settings::set(&state.pool, PREVIOUS_HOSTS, &json!(hosts)).await?;
    settings::set(&state.pool, BASE_URL, &json!(new_base)).await?;
    Ok(change)
}

pub async fn get(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<DomainChange>> {
    sqlx::query_as(
        "SELECT id, old_host, new_base, status, items_scanned, items_rewritten,
                links_rewritten, created_at, finished_at
           FROM domain_changes WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn list(pool: &PgPool) -> sqlx::Result<Vec<DomainChange>> {
    sqlx::query_as(
        "SELECT id, old_host, new_base, status, items_scanned, items_rewritten,
                links_rewritten, created_at, finished_at
           FROM domain_changes ORDER BY created_at DESC LIMIT 50",
    )
    .fetch_all(pool)
    .await
}

/// Hosts that answer with a redirect to the current base.
pub async fn previous_hosts(pool: &PgPool) -> sqlx::Result<Vec<String>> {
    Ok(settings::get(pool, PREVIOUS_HOSTS)
        .await?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Runs the rewrite job for one change until it finishes. Each batch commits
/// its rows and the new cursor together, so a crash loses no work and repeats
/// none.
pub async fn run_job(state: &AppState, payload: &[u8]) -> Result<(), String> {
    let p: JobPayload =
        serde_json::from_slice(payload).map_err(|e| format!("bad domain-change payload: {e}"))?;
    loop {
        match run_batch(state, p.change_id).await {
            Ok(true) => return Ok(()),
            Ok(false) => continue,
            Err(e) => return Err(e.message),
        }
    }
}

/// Rich-text columns per content type of the active release, in a stable order.
fn targets(state: &AppState) -> Vec<(String, String, Vec<String>)> {
    let types = state.types();
    let mut out = Vec::new();
    for ty in types.content_types() {
        let columns: Vec<String> = ty
            .fields
            .iter()
            .filter(|(_, f)| f.ty == FieldType::Richtext)
            .filter_map(|(n, f)| match storage(ty, n, f) {
                Storage::Column { column, .. } => Some(column),
                _ => None,
            })
            .collect();
        if !columns.is_empty() {
            out.push((ty.id.clone(), ty.table(), columns));
        }
    }
    out.sort();
    out
}

/// One batch of [`BATCH`] items, committed with the new cursor. Returns `true`
/// when the change is complete.
pub async fn run_batch(state: &AppState, change_id: Uuid) -> ApiResult<bool> {
    let mut tx = state.pool.begin().await?;
    /// old_host, new_base, status, cursor_type, cursor_id
    type Progress = (String, String, String, Option<String>, Option<Uuid>);
    let row: Option<Progress> = sqlx::query_as(
        "SELECT old_host, new_base, status, cursor_type, cursor_id
           FROM domain_changes WHERE id = $1 FOR UPDATE",
    )
    .bind(change_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((old_host, new_base, status, cursor_type, cursor_id)) = row else {
        return Ok(true);
    };
    if status == "done" {
        return Ok(true);
    }
    let targets = targets(state);
    // Resume at the cursor's type (types before it are finished).
    let start = match &cursor_type {
        Some(t) => targets
            .iter()
            .position(|(id, ..)| id == t)
            .unwrap_or(targets.len()),
        None => 0,
    };
    // An empty type doesn't take a batch of its own: go on to the next.
    let mut start = start;
    let (type_id, columns, table, rows) = loop {
        let Some((type_id, table, columns)) = targets.get(start).cloned() else {
            sqlx::query(
                "UPDATE domain_changes SET status = 'done', finished_at = now() WHERE id = $1",
            )
            .bind(change_id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(true);
        };
        let after = if cursor_type.as_deref() == Some(type_id.as_str()) {
            cursor_id
        } else {
            None
        };
        let mut q = QueryBuilder::<Postgres>::new("SELECT id");
        for c in &columns {
            q.push(", ").push(c);
        }
        q.push(" FROM ").push(&table).push(" WHERE true");
        if let Some(after) = after {
            q.push(" AND id > ").push_bind(after);
        }
        q.push(" ORDER BY id LIMIT ")
            .push_bind(BATCH)
            .push(" FOR UPDATE");
        let rows = q.build().fetch_all(&mut *tx).await?;
        if rows.is_empty() && start + 1 < targets.len() {
            start += 1;
            continue;
        }
        break (type_id, columns, table, rows);
    };
    let mut rewritten_items = 0i64;
    let mut links = 0i64;
    let mut last = None;
    for row in &rows {
        use sqlx::Row;
        let id: Uuid = row.try_get("id")?;
        last = Some(id);
        let mut changed: Vec<(&String, Value)> = Vec::new();
        for c in &columns {
            let mut doc: Option<Value> = row.try_get(c.as_str())?;
            if let Some(d) = doc.as_mut() {
                let n = rewrite_doc(d, &old_host, &new_base);
                if n > 0 {
                    links += n as i64;
                    changed.push((c, d.clone()));
                }
            }
        }
        if changed.is_empty() {
            continue;
        }
        rewritten_items += 1;
        let mut u = QueryBuilder::<Postgres>::new("UPDATE ");
        u.push(&table)
            .push(" SET version = version + 1, updated_at = now()");
        for (c, v) in &changed {
            u.push(", ").push(*c).push(" = ").push_bind(v.clone());
        }
        u.push(" WHERE id = ").push_bind(id);
        u.build().execute(&mut *tx).await?;
    }
    let scanned = rows.len() as i64;
    let (next_type, next_id) = if scanned < BATCH {
        // This type is done: move to the next one (or past the end).
        (
            targets
                .get(start + 1)
                .map(|(id, ..)| id.clone())
                .unwrap_or_else(|| "~".into()),
            None,
        )
    } else {
        (type_id.clone(), last)
    };
    sqlx::query(
        "UPDATE domain_changes
            SET status = 'running', cursor_type = $2, cursor_id = $3,
                items_scanned = items_scanned + $4,
                items_rewritten = items_rewritten + $5,
                links_rewritten = links_rewritten + $6
          WHERE id = $1",
    )
    .bind(change_id)
    .bind(&next_type)
    .bind(next_id)
    .bind(scanned)
    .bind(rewritten_items)
    .bind(links)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(false)
}

/// Middleware: a request for an old host gets a 301 to the same path and
/// query on the current base. Requests for the configured host skip the
/// lookup entirely.
pub async fn redirect_old_host(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::to_ascii_lowercase);
    let current = Origin::parse(state.config.base()).ok().map(|o| o.host);
    if let (Some(host), Some(current)) = (host, current)
        && host != current
        && let Ok(hosts) = previous_hosts(&state.pool).await
        && hosts.contains(&host)
    {
        let path = req
            .uri()
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/");
        let location = format!("{}{path}", state.config.base());
        let mut res = StatusCode::MOVED_PERMANENTLY.into_response();
        if let Ok(v) = HeaderValue::from_str(&location) {
            res.headers_mut().insert(header::LOCATION, v);
        }
        return res;
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEW: &str = "https://new.example";

    #[test]
    fn rewrites_only_the_old_host() {
        let host = "old.example";
        assert_eq!(
            rewrite_url("https://old.example/a?b#c", host, NEW).as_deref(),
            Some("https://new.example/a?b#c")
        );
        assert_eq!(
            rewrite_url("http://OLD.example", host, NEW).as_deref(),
            Some("https://new.example/")
        );
        assert_eq!(
            rewrite_url("//old.example/x", host, NEW).as_deref(),
            Some("https://new.example/x")
        );
        assert_eq!(rewrite_url("https://old.example.evil/x", host, NEW), None);
        assert_eq!(rewrite_url("https://sub.old.example/x", host, NEW), None);
        assert_eq!(rewrite_url("/relative", host, NEW), None);
        assert_eq!(rewrite_url("mailto:a@old.example", host, NEW), None);
        assert_eq!(
            rewrite_url("https://old.example:8080/x", "old.example:8080", NEW).as_deref(),
            Some("https://new.example/x")
        );
    }

    #[test]
    fn walks_tiptap_and_legacy_html() {
        let mut doc = json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "see https://old.example/x", "marks": [{"type": "link", "attrs": {"href": "https://old.example/about"}}]}]},
            {"type": "image", "attrs": {"src": "https://old.example/media/a.png", "alt": "A"}},
            {"type": "legacyHtml", "attrs": {"html": "<p><a href=\"http://old.example/p\">p</a><img srcset=\"https://old.example/a.png 1x, https://cdn.example/b.png 2x\"></p>"}},
            {"type": "paragraph", "content": [{"type": "text", "text": "x", "marks": [{"type": "link", "attrs": {"href": "https://other.example/"}}]}]}
        ]});
        assert_eq!(rewrite_doc(&mut doc, "old.example", NEW), 3);
        let s = doc.to_string();
        assert!(s.contains("https://new.example/about"));
        assert!(s.contains("https://new.example/media/a.png"));
        assert!(s.contains("https://new.example/p"));
        assert!(s.contains("https://new.example/a.png 1x, https://cdn.example/b.png 2x"));
        assert!(s.contains("https://other.example/"));
        // Plain text isn't a link; it stays as written.
        assert!(s.contains("see https://old.example/x"));
    }
}
