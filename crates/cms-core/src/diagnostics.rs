//! Developer → Health, Logs and Jobs (E07-10).
//!
//! - **Health**: the database (round trip, pool), the job queue (backlog,
//!   oldest ready job, dead letters), the live release and theme, and free
//!   space under the data root.
//! - **Logs**: the most recent events of this process (INFO and up), kept in
//!   memory by [`LogLayer`] with module attribution (the `module` field module
//!   host and job events carry, or the enclosing `cms.invoke` span's `module.id`) and **redacted when captured**, so a secret in
//!   a log line never reaches the buffer. [I] Per process: a `--role jobs`
//!   process keeps its own buffer. Warnings and errors are also written to
//!   `log_events` ([`persist`], E12-13), where they survive restarts and the
//!   builder's diagnose tools read them.
//! - **Jobs**: the queue with filters, and retrying a dead-lettered job.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use chrono::{DateTime, Utc};
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::Context;
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// How many events the log view keeps.
pub const LOG_CAPACITY: usize = 2000;

#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub seq: u64,
    pub at: DateTime<Utc>,
    pub level: String,
    pub target: String,
    /// The module the event is about (`module` field), if any.
    pub module: Option<String>,
    pub message: String,
    /// Other fields, `name=value`, redacted.
    pub fields: String,
}

struct Buffer {
    next: u64,
    entries: VecDeque<LogEntry>,
}

static LOGS: LazyLock<Mutex<Buffer>> = LazyLock::new(|| {
    Mutex::new(Buffer {
        next: 1,
        entries: VecDeque::with_capacity(LOG_CAPACITY),
    })
});

/// Adds an entry (already redacted) to the buffer, and a warning or error to
/// the persisted log.
fn push(level: &Level, target: &str, module: Option<String>, message: String, fields: String) {
    let mut buf = LOGS.lock().unwrap_or_else(|e| e.into_inner());
    let seq = buf.next;
    buf.next += 1;
    if buf.entries.len() == LOG_CAPACITY {
        buf.entries.pop_front();
    }
    let entry = LogEntry {
        seq,
        at: Utc::now(),
        level: level.as_str().to_string(),
        target: target.to_string(),
        module,
        message,
        fields,
    };
    // The database layer's own warnings stay out: writing them would log more.
    if *level <= Level::WARN
        && !target.starts_with("sqlx")
        && let Some(tx) = PERSIST.get()
    {
        // Full means the writer is behind: drop rather than block a request.
        let _ = tx.try_send(entry.clone());
    }
    buf.entries.push_back(entry);
}

/// Where `scripts/perf/run.sh` leaves its report when `PERF_OUT` is the data
/// root's `perf/` (the harness default is `target/perf`), for Developer →
/// Performance (E07-12).
pub fn perf_report_path(state: &AppState) -> std::path::PathBuf {
    state.config.data_root().root().join("perf/report.json")
}

/// Rows `log_events` keeps.
pub const PERSISTED_CAPACITY: i64 = 10_000;

static PERSIST: std::sync::OnceLock<tokio::sync::mpsc::Sender<LogEntry>> =
    std::sync::OnceLock::new();

/// Starts writing warnings and errors to `log_events` (once per process), in
/// batches, trimming the table to [`PERSISTED_CAPACITY`] rows.
pub fn persist(pool: sqlx::PgPool) {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<LogEntry>(1024);
    if PERSIST.set(tx).is_err() {
        return;
    }
    tokio::spawn(async move {
        let mut written = 0usize;
        while let Some(first) = rx.recv().await {
            let mut batch = vec![first];
            while batch.len() < 200
                && let Ok(more) = rx.try_recv()
            {
                batch.push(more);
            }
            let mut q = sqlx::QueryBuilder::<sqlx::Postgres>::new(
                "INSERT INTO log_events (at, level, target, module, message, fields) ",
            );
            q.push_values(&batch, |mut row, e| {
                row.push_bind(e.at)
                    .push_bind(&e.level)
                    .push_bind(&e.target)
                    .push_bind(&e.module)
                    .push_bind(&e.message)
                    .push_bind(&e.fields);
            });
            if q.build().execute(&pool).await.is_err() {
                continue;
            }
            written += batch.len();
            if written >= 500 {
                written = 0;
                let _ = sqlx::query(
                    "DELETE FROM log_events WHERE id <= (SELECT max(id) FROM log_events) - $1",
                )
                .bind(PERSISTED_CAPACITY)
                .execute(&pool)
                .await;
            }
        }
    });
}

/// Newest first, filtered by module (`core` = no module), minimum level and text.
pub fn recent(
    module: Option<&str>,
    min_level: Option<&str>,
    query: Option<&str>,
    limit: usize,
) -> Vec<LogEntry> {
    let min = min_level.and_then(|l| l.parse::<Level>().ok());
    let q = query.map(str::to_lowercase).filter(|q| !q.is_empty());
    let buf = LOGS.lock().unwrap_or_else(|e| e.into_inner());
    buf.entries
        .iter()
        .rev()
        .filter(|e| match module {
            None | Some("") => true,
            Some("core") => e.module.is_none(),
            Some(m) => e.module.as_deref() == Some(m),
        })
        // `Level` orders by verbosity: ERROR < WARN < INFO.
        .filter(|e| min.is_none_or(|m| e.level.parse::<Level>().is_ok_and(|l| l <= m)))
        .filter(|e| {
            q.as_ref().is_none_or(|q| {
                e.message.to_lowercase().contains(q) || e.fields.to_lowercase().contains(q)
            })
        })
        .take(limit)
        .cloned()
        .collect()
}

/// Modules that appear in the buffer, for the filter.
pub fn modules_seen() -> Vec<String> {
    let buf = LOGS.lock().unwrap_or_else(|e| e.into_inner());
    let mut v: Vec<String> = buf
        .entries
        .iter()
        .filter_map(|e| e.module.clone())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// The `tracing` layer that feeds the log view. Install it next to the
/// console output; give it its own filter (e.g. INFO, quieter for sqlx).
#[derive(Debug, Default, Clone, Copy)]
pub struct LogLayer;

#[derive(Default)]
struct Collect {
    message: String,
    module: Option<String>,
    fields: String,
}

impl Visit for Collect {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let text = format!("{value:?}");
        self.record(field, text);
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.record(field, value.to_string());
    }
}

impl Collect {
    fn record(&mut self, field: &Field, text: String) {
        match field.name() {
            "message" => self.message = text,
            "module" => {
                // `module = ?Some("x")` and `module = %x` both arrive here.
                let t = text
                    .trim_start_matches("Some(")
                    .trim_end_matches(')')
                    .trim_matches('"')
                    .to_string();
                if t != "None" && !t.is_empty() {
                    self.module = Some(t);
                }
            }
            name => {
                if !self.fields.is_empty() {
                    self.fields.push(' ');
                }
                if secret_name(name) {
                    let _ = write!(self.fields, "{name}=[redacted]");
                } else {
                    let _ = write!(self.fields, "{name}={text}");
                }
            }
        }
    }
}

/// The module a span is about: `module.id` on a module invocation's
/// `cms.invoke` span (E08-11), kept in the span's extensions.
struct SpanModule(String);

#[derive(Default)]
struct ModuleField(Option<String>);

impl Visit for ModuleField {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "module.id" {
            self.0 = Some(format!("{value:?}").trim_matches('"').to_string());
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "module.id" {
            self.0 = Some(value.to_string());
        }
    }
}

impl<S> tracing_subscriber::Layer<S> for LogLayer
where
    S: Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    fn on_new_span(
        &self,
        attrs: &tracing::span::Attributes<'_>,
        id: &tracing::span::Id,
        ctx: Context<'_, S>,
    ) {
        let mut m = ModuleField::default();
        attrs.record(&mut m);
        if let (Some(module), Some(span)) = (m.0, ctx.span(id)) {
            span.extensions_mut().insert(SpanModule(module));
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let meta = event.metadata();
        let mut c = Collect::default();
        event.record(&mut c);
        // An event inside a module invocation is about that module, whatever
        // logged it (the host, the database layer, the guest).
        let module = c.module.or_else(|| {
            ctx.event_scope(event)?
                .find_map(|span| span.extensions().get::<SpanModule>().map(|m| m.0.clone()))
        });
        push(
            meta.level(),
            meta.target(),
            module,
            redact(&c.message),
            redact(&c.fields),
        );
    }
}

/// Field names whose values are always hidden.
fn secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "authorization",
        "cookie",
        "csrf",
        "signature",
        "sig",
        "key",
    ]
    .iter()
    .any(|s| n == *s || n.ends_with(&format!("_{s}")))
}

static PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        // First, so `Authorization: Bearer x` keeps saying what it was.
        (r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]+", "Bearer [redacted]"),
        // name=value / name: value for secret-looking names.
        (
            r#"(?i)\b(password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|authorization|cookie|session|csrf[_-]?token|sig|signature)(["']?\s*[=:]\s*["']?)[^\s"'&,;]+"#,
            "$1$2[redacted]",
        ),
        // wordrust's own token formats: approval tokens, sealed values, key exports.
        (r"\bwra1\.[A-Za-z0-9._-]+", "wra1.[redacted]"),
        (r"\bwrs1\.[A-Za-z0-9_-]+", "wrs1.[redacted]"),
        (r"\bwrk1-[A-Za-z0-9_-]+", "wrk1-[redacted]"),
        // The install wizard's setup code.
        (r"(?i)(setup code\s+)[A-Z0-9]{4}-[A-Z0-9]{4}-[A-Z0-9]{4}", "$1[redacted]"),
        // Common provider keys and JWTs.
        (r"\bsk-[A-Za-z0-9_-]{16,}", "sk-[redacted]"),
        (r"\b(ghp|gho|ghs|github_pat)_[A-Za-z0-9_]{16,}", "$1_[redacted]"),
        (r"\bxox[abprs]-[A-Za-z0-9-]{10,}", "xox-[redacted]"),
        (r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}", "[redacted jwt]"),
        // Credentials in URLs: scheme://user:pass@host.
        (r"([a-z][a-z0-9+.-]*://[^/\s:@]+:)[^@\s/]+@", "$1[redacted]@"),
    ]
    .into_iter()
    .map(|(p, r)| (Regex::new(p).expect("valid pattern"), r))
    .collect()
});

/// Hides secrets in a log line.
pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    for (re, with) in PATTERNS.iter() {
        if re.is_match(&out) {
            out = re.replace_all(&out, *with).into_owned();
        }
    }
    out
}

/// `GET /developer/health`.
pub async fn health(state: &AppState) -> ApiResult<Value> {
    let started = Instant::now();
    let db_ok = sqlx::query("SELECT 1").execute(&state.pool).await.is_ok();
    let db_ms = started.elapsed().as_secs_f64() * 1000.0;
    let (ready, scheduled, running, dead, done_day, oldest): (i64, i64, i64, i64, i64, Option<f64>) =
        sqlx::query_as(
            "SELECT count(*) FILTER (WHERE status = 'queued' AND run_at <= now()),
                    count(*) FILTER (WHERE status = 'queued' AND run_at > now()),
                    count(*) FILTER (WHERE status = 'running'),
                    count(*) FILTER (WHERE status = 'dead'),
                    count(*) FILTER (WHERE status = 'done' AND finished_at > now() - interval '1 day'),
                    extract(epoch FROM now() - min(run_at) FILTER (WHERE status = 'queued' AND run_at <= now()))::float8
               FROM jobs",
        )
        .fetch_one(&state.pool)
        .await?;
    let release = crate::releases::active(&state.pool).await?;
    let live = state.release();
    let root = state.config.data_root();
    let disk = disk_space(root.root());
    let mut warnings: Vec<String> = Vec::new();
    if !db_ok {
        warnings.push("The database didn't answer.".into());
    }
    if dead > 0 {
        warnings.push(format!(
            "{dead} job(s) gave up (dead letters). Retry them from Jobs."
        ));
    }
    if oldest.is_some_and(|s| s > 300.0) {
        warnings.push("Jobs have waited more than 5 minutes: is a worker running?".into());
    }
    if let Some((free, total)) = disk
        && (free < 1 << 30 || free * 10 < total)
    {
        warnings.push("Less than 10% (or 1 GiB) free under the data root.".into());
    }
    if release.as_ref().map(|r| r.id) != live.as_ref().map(|r| r.id) {
        warnings.push("This process isn't running the active release yet.".into());
    }
    Ok(json!({
        "ok": warnings.is_empty(),
        "warnings": warnings,
        "version": env!("CARGO_PKG_VERSION"),
        "database": {
            "ok": db_ok,
            "round_trip_ms": (db_ms * 10.0).round() / 10.0,
            "connections": state.pool.size(),
            "idle": state.pool.num_idle(),
        },
        "jobs": {
            "ready": ready,
            "scheduled": scheduled,
            "running": running,
            "dead": dead,
            "done_last_day": done_day,
            "oldest_ready_seconds": oldest.map(|s| s.round()),
        },
        "release": {
            "active": release.as_ref().map(|r| json!({
                "id": r.id, "commit": r.commit_sha, "activated_at": r.activated_at,
            })),
            "live_in_this_process": live,
            "theme": state.renderer().info().map(|t| t.id),
            "modules": state.registry().manifests.len(),
        },
        "disk": {
            "data_root": root.root().display().to_string(),
            "free_bytes": disk.map(|d| d.0),
            "total_bytes": disk.map(|d| d.1),
        },
    }))
}

/// Free and total bytes of the filesystem holding `path`.
#[cfg(unix)]
fn disk_space(path: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    // The filesystem the data root is (or will be) on.
    let path = path.ancestors().find(|p| p.exists())?;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `s` a valid out-pointer.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)] // the field widths differ between platforms
    let frag = s.f_frsize as u64;
    #[allow(clippy::unnecessary_cast)]
    Some((s.f_bavail as u64 * frag, s.f_blocks as u64 * frag))
}

#[cfg(not(unix))]
fn disk_space(_path: &std::path::Path) -> Option<(u64, u64)> {
    None
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct JobView {
    pub id: Uuid,
    pub name: String,
    pub module: Option<String>,
    pub status: String,
    pub attempts: i32,
    pub max_attempts: i32,
    pub last_error: Option<String>,
    pub run_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub release_id: Option<String>,
}

/// `GET /developer/jobs`: newest first. Payloads are never shown (they can
/// hold personal data); errors are redacted.
pub async fn jobs(
    state: &AppState,
    status: Option<&str>,
    module: Option<&str>,
    limit: i64,
) -> ApiResult<Value> {
    if let Some(s) = status
        && !["queued", "running", "done", "dead"].contains(&s)
    {
        return Err(ApiError::field(
            "status",
            "Use queued, running, done or dead.",
        ));
    }
    let mut rows: Vec<JobView> = sqlx::query_as(
        "SELECT id, name, module, status, attempts, max_attempts, last_error, run_at,
                created_at, finished_at, release_id
           FROM jobs
          WHERE ($1::text IS NULL OR status = $1)
            AND ($2::text IS NULL OR ($2 = 'core' AND module IS NULL) OR module = $2)
          ORDER BY created_at DESC, id DESC
          LIMIT $3",
    )
    .bind(status)
    .bind(module.filter(|m| !m.is_empty()))
    .bind(limit.clamp(1, 500))
    .fetch_all(&state.pool)
    .await?;
    for r in &mut rows {
        r.last_error = r.last_error.as_deref().map(redact);
    }
    let counts: Vec<(String, i64)> =
        sqlx::query_as("SELECT status, count(*) FROM jobs GROUP BY status")
            .fetch_all(&state.pool)
            .await?;
    let counts: serde_json::Map<String, Value> =
        counts.into_iter().map(|(s, n)| (s, json!(n))).collect();
    Ok(json!({ "items": rows, "counts": counts }))
}

/// `POST /developer/jobs/{id}/retry`: puts a dead-lettered job back in the
/// queue with a fresh set of attempts.
pub async fn retry(state: &AppState, user: Uuid, id: Uuid) -> ApiResult<Value> {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "UPDATE jobs SET status = 'queued', run_at = now(), attempts = 0, finished_at = NULL,
                locked_until = NULL, locked_by = NULL
          WHERE id = $1 AND status = 'dead'
          RETURNING name, module",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((name, module)) = row else {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM jobs WHERE id = $1)")
            .bind(id)
            .fetch_one(&state.pool)
            .await?;
        return Err(if exists {
            ApiError::conflict("not_dead", "Only dead-lettered jobs can be retried.")
        } else {
            ApiError::not_found()
        });
    };
    crate::audit::record(
        &state.pool,
        Some(user),
        "job.retried",
        Some(&id.to_string()),
        json!({ "name": name, "module": module }),
    )
    .await?;
    tracing::info!(job = %id, %name, module = ?module, "dead job queued again by an admin");
    Ok(json!({ "id": id, "status": "queued" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secrets() {
        let cases = [
            ("login failed password=hunter2 for x", "password=[redacted]"),
            ("token: abc.def.ghi", "token: [redacted]"),
            (
                "GET /media/private/1?expires=9&sig=deadbeef",
                "sig=[redacted]",
            ),
            (
                "Authorization: Bearer abcdefghijklmnop",
                "Authorization: [redacted]",
            ),
            ("sent with bearer abcdefghijklmnop", "Bearer [redacted]"),
            ("approved wra1.eyJjbGFpbXMiOjF9.c2ln", "wra1.[redacted]"),
            ("value wrs1.QUJDREVGRw", "wrs1.[redacted]"),
            ("backup wrk1-AAAABBBBCCCC", "wrk1-[redacted]"),
            ("use sk-ant-REALLYSECRETKEY1234567", "sk-[redacted]"),
            (
                "smtp://user:p4ss@mail.example:587",
                "smtp://user:[redacted]@mail.example",
            ),
            (
                "enter the setup code ABCD-EFGH-JKMN",
                "setup code [redacted]",
            ),
            (
                "jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjMifQ.SflKxwRJSMeKKF2QT4",
                "[redacted jwt]",
            ),
            (r#"{"api_key": "k-123456"}"#, r#""api_key": "[redacted]"#),
        ];
        for (input, expect) in cases {
            let out = redact(input);
            assert!(out.contains(expect), "{input} → {out}");
            for secret in [
                "hunter2",
                "deadbeef",
                "p4ss",
                "REALLYSECRET",
                "ABCD-EFGH",
                "k-123456",
                "abcdefghijklmnop",
            ] {
                assert!(!out.contains(secret), "{input} → {out}");
            }
        }
        // Ordinary text is left alone.
        let plain = "release 0192 activated: 3 modules, theme ledger";
        assert_eq!(redact(plain), plain);
    }

    #[test]
    fn the_layer_captures_redacted_events_with_module() {
        use tracing_subscriber::layer::SubscriberExt;
        let subscriber = tracing_subscriber::registry().with(LogLayer);
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(target: "module", module = "events", "send failed: password=abc123 unique-7f3a");
            tracing::info!(job = "j1", module = ?Some("events"), api_key = "zzz", "unique-7f3b");
            tracing::error!("core trouble unique-7f3c");
        });
        let mine: Vec<LogEntry> = recent(None, None, Some("unique-7f3"), 10);
        assert_eq!(mine.len(), 3);
        let warn = mine.iter().find(|e| e.message.contains("7f3a")).unwrap();
        assert_eq!(warn.module.as_deref(), Some("events"));
        assert_eq!(warn.level, "WARN");
        assert!(!warn.message.contains("abc123") && warn.message.contains("[redacted]"));
        let info = mine.iter().find(|e| e.message.contains("7f3b")).unwrap();
        assert_eq!(info.module.as_deref(), Some("events"));
        assert!(info.fields.contains("api_key=[redacted]") && !info.fields.contains("zzz"));
        // Filters: by module, by "core", by level.
        assert_eq!(
            recent(Some("events"), None, Some("unique-7f3"), 10).len(),
            2
        );
        assert_eq!(recent(Some("core"), None, Some("unique-7f3"), 10).len(), 1);
        assert_eq!(recent(None, Some("warn"), Some("unique-7f3"), 10).len(), 2);
        assert!(modules_seen().contains(&"events".to_string()));
    }
}
