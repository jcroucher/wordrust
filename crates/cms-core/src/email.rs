//! Outgoing email (E09-07, E09b).
//!
//! Sending is transactional: [`enqueue`] writes the email row and its delivery
//! job in the caller's transaction, so a rolled-back command sends nothing.
//! The job worker then calls [`deliver`], which renders the template
//! ([`templates`]) and hands it to the transport [`transport_for`] picks:
//!
//! - **capture** (the default) records the rendered email instead of sending
//!   it: the dev and CI mailbox (`GET /api/v1/dev/emails`, `cms emails`).
//! - **smtp** sends through lettre ([`config::EmailConfig`]).
//!
//! The admin's `email.transport` setting overrides the configured transport.
//! Previews, sandbox runs and `capture_only` hosts always capture (E09b-05):
//! see [`AppState::force_email_capture`].
//!
//! Delivery is at least once from the queue's side, and once per email from
//! the recipient's: a delivered row is never sent again, the job is
//! deduplicated per email, the Message-ID is the email's id, and an optional
//! idempotency key ([`enqueue_with_key`]) suppresses duplicate enqueues.
//! Transient SMTP failures retry with the job's backoff; permanent ones, and
//! the last transient one, dead-letter the email (`status = 'dead'`).
//!
//! Secrets: account emails carry single-use links with live tokens. Those go
//! in [`enqueue_secret`]'s `secret`, not in `data`: they are merged into the
//! template context at delivery, and once the email is delivered or dead each
//! secret value is overwritten with `"[redacted]"`. Sent email keeps no body,
//! so after an SMTP delivery the token exists only in the recipient's inbox.
//! Captured email keeps its body (it *is* the mailbox), so the link stays
//! readable there, but only through the dev mailbox (`GET /api/v1/dev/emails`)
//! and only while capture is the effective transport; the admin log
//! ([`Email::without_secrets`]) never shows a body that carried a secret.

pub mod config;
pub mod smtp;
pub mod templates;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::audit;
use crate::error::{ApiError, ApiResult};
use crate::jobs::{self, NewJob, SEND_EMAIL};
use crate::settings;
use crate::state::AppState;

pub use config::{EmailConfig, Secret};

/// Delivery attempts per email before it is dead-lettered. With the worker's
/// 5 s base backoff that spans about 10 minutes.
pub const MAX_ATTEMPTS: i32 = 8;

/// The setting that overrides the configured transport.
pub const TRANSPORT_SETTING: &str = "email.transport";

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Email {
    pub id: Uuid,
    pub module: Option<String>,
    pub template: String,
    pub to_addr: String,
    pub data: Value,
    pub status: String,
    pub transport: Option<String>,
    pub error: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub sent_at: Option<chrono::DateTime<chrono::Utc>>,
    #[sqlx(default)]
    pub attempts: i32,
    #[sqlx(default)]
    pub idempotency_key: Option<String>,
    #[sqlx(default)]
    pub subject: Option<String>,
    #[sqlx(default)]
    pub body_text: Option<String>,
    #[sqlx(default)]
    pub body_html: Option<String>,
    /// Template-only values (see the module docs). Never serialised.
    #[serde(skip)]
    #[sqlx(default)]
    pub secret: Option<Value>,
}

impl Email {
    /// Whether the email was queued with secret values (a single-use link).
    pub fn carried_secret(&self) -> bool {
        self.secret.is_some()
    }

    /// The email with any body that carried a secret removed: what the admin
    /// log may show.
    pub fn without_secrets(mut self) -> Self {
        if self.carried_secret() {
            self.body_text = None;
            self.body_html = None;
        }
        self
    }
}

/// Overwrites each secret value with `"[redacted]"`, keeping the keys.
const REDACT_SECRET: &str = "secret = CASE WHEN secret IS NULL THEN NULL ELSE
        (SELECT coalesce(jsonb_object_agg(k, to_jsonb('[redacted]'::text)), '{}'::jsonb)
           FROM jsonb_object_keys(secret) AS k) END";

/// Queues an email inside the caller's transaction.
pub async fn enqueue(
    conn: &mut PgConnection,
    module: Option<&str>,
    template: &str,
    to: &str,
    data: &Value,
) -> Result<Uuid, String> {
    enqueue_with_key(conn, module, template, to, data, None).await
}

/// Like [`enqueue`], with `secret`: values (a JSON object) the template sees
/// but the log never keeps, such as a link carrying a live token.
pub async fn enqueue_secret(
    conn: &mut PgConnection,
    template: &str,
    to: &str,
    data: &Value,
    secret: &Value,
) -> Result<Uuid, String> {
    if !secret.is_object() {
        return Err("secret values must be a JSON object".into());
    }
    queue(conn, None, template, to, data, Some(secret), None).await
}

/// Like [`enqueue`], with a per-message idempotency key: a second enqueue
/// with the same key returns the first email's id and queues nothing.
pub async fn enqueue_with_key(
    conn: &mut PgConnection,
    module: Option<&str>,
    template: &str,
    to: &str,
    data: &Value,
    key: Option<&str>,
) -> Result<Uuid, String> {
    queue(conn, module, template, to, data, None, key).await
}

async fn queue(
    conn: &mut PgConnection,
    module: Option<&str>,
    template: &str,
    to: &str,
    data: &Value,
    secret: Option<&Value>,
    key: Option<&str>,
) -> Result<Uuid, String> {
    let id = insert(conn, module, template, to, data, secret, key).await?;
    if let Inserted::Existing(id) = id {
        return Ok(id);
    }
    let id = id.id();
    let payload = serde_json::to_vec(&json!({ "email_id": id })).unwrap_or_default();
    let mut job = NewJob::new(SEND_EMAIL, payload);
    job.dedupe_key = Some(format!("email:{id}"));
    job.max_attempts = MAX_ATTEMPTS;
    jobs::enqueue(&mut *conn, job)
        .await
        .map_err(|e| e.to_string())?;
    Ok(id)
}

enum Inserted {
    New(Uuid),
    Existing(Uuid),
}

impl Inserted {
    fn id(&self) -> Uuid {
        match self {
            Inserted::New(id) | Inserted::Existing(id) => *id,
        }
    }
}

async fn insert(
    conn: &mut PgConnection,
    module: Option<&str>,
    template: &str,
    to: &str,
    data: &Value,
    secret: Option<&Value>,
    key: Option<&str>,
) -> Result<Inserted, String> {
    let to = to.trim();
    if !valid_address(to) {
        return Err("invalid recipient address".into());
    }
    if !templates::valid_name(template) {
        return Err("invalid template name".into());
    }
    if key.is_some_and(|k| k.is_empty() || k.len() > 200) {
        return Err("invalid idempotency key".into());
    }
    let id = Uuid::now_v7();
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO emails (id, module, template, to_addr, data, idempotency_key, secret)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (idempotency_key) WHERE idempotency_key IS NOT NULL DO NOTHING
         RETURNING id",
    )
    .bind(id)
    .bind(module)
    .bind(template)
    .bind(to)
    .bind(data)
    .bind(key)
    .bind(secret)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| e.to_string())?;
    if let Some(id) = inserted {
        return Ok(Inserted::New(id));
    }
    let existing: Uuid = sqlx::query_scalar("SELECT id FROM emails WHERE idempotency_key = $1")
        .bind(key)
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Inserted::Existing(existing))
}

/// A plausible single address: one `@`, no whitespace or control characters
/// (so no header injection), at most 320 bytes.
pub fn valid_address(to: &str) -> bool {
    let Some((local, domain)) = to.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && to.len() <= 320
        && !to
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, ',' | ';' | '<' | '>'))
}

/// The transport an email goes through.
#[derive(Debug, Clone)]
pub enum Mailer {
    Capture,
    Smtp(smtp::SmtpMailer),
}

impl Mailer {
    pub fn name(&self) -> &'static str {
        match self {
            Mailer::Capture => "capture",
            Mailer::Smtp(_) => "smtp",
        }
    }

    /// The status recorded on success.
    pub fn delivered_status(&self) -> &'static str {
        match self {
            Mailer::Capture => "captured",
            Mailer::Smtp(_) => "sent",
        }
    }
}

/// Why a send failed. `permanent` failures are not retried.
#[derive(Debug, Clone)]
pub struct SendError {
    pub permanent: bool,
    /// Readable, and free of credentials and full recipient addresses.
    pub message: String,
}

/// The transport for `state`: capture when the state is a preview, sandbox
/// or `capture_only` host (E09b-05), else the `email.transport` setting, else
/// the configured transport.
pub async fn transport_for(state: &AppState) -> Result<Mailer, String> {
    let cfg = &state.config.email;
    if state.email_capture_only() || cfg.capture_only {
        return Ok(Mailer::Capture);
    }
    let setting = settings::get(&state.pool, TRANSPORT_SETTING)
        .await
        .map_err(|e| e.to_string())?
        .and_then(|v| v.as_str().map(str::to_string));
    match setting.as_deref().unwrap_or(&cfg.transport) {
        "capture" => Ok(Mailer::Capture),
        "smtp" => smtp::SmtpMailer::from_config(cfg, state.config.base()).map(Mailer::Smtp),
        other => Err(format!("unknown email transport “{other}”")),
    }
}

/// The template context: the email's data and secret values, plus `site`
/// (title and URL).
async fn context(state: &AppState, data: &Value, secret: Option<&Value>) -> Value {
    let mut ctx = match data {
        Value::Object(_) => data.clone(),
        other => json!({ "data": other }),
    };
    if let Some(Value::Object(secret)) = secret {
        for (k, v) in secret {
            ctx[k] = v.clone();
        }
    }
    let title = settings::get_str(&state.pool, "site.title", "wordrust")
        .await
        .unwrap_or_else(|_| "wordrust".into());
    ctx["site"] = json!({ "title": title, "url": state.config.base() });
    ctx
}

/// The directory email template overrides come from: the
/// live release's theme: the one the public renderer serves (it follows a
/// theme switch, E06-10), else the active release's `theme/`, else the
/// configured one. A theme without `email/` falls back to the built-ins.
pub fn theme_dir(state: &AppState) -> std::path::PathBuf {
    state
        .renderer()
        .info()
        .and_then(|i| i.dir)
        .or_else(|| state.active().theme_dir.clone())
        .unwrap_or_else(|| state.config.themes_dir.join(&state.config.theme))
}

/// Delivers one queued email. Idempotent: an email already delivered (or
/// dead) is skipped. `last_attempt` makes a transient failure final.
///
/// Returns `Err` for a transient failure, so the job retries (and on the last
/// attempt dead-letters with the email). A permanent failure dead-letters the
/// email and returns `Ok`: retrying can't help, so the job just completes.
pub async fn deliver(state: &AppState, id: Uuid, last_attempt: bool) -> Result<(), String> {
    let pool = &state.pool;
    let email: Option<Email> = sqlx::query_as("SELECT * FROM emails WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?;
    let Some(email) = email else {
        return Err(format!("email {id} doesn't exist"));
    };
    if email.status != "queued" && email.status != "failed" {
        return Ok(());
    }
    let mailer = match transport_for(state).await {
        Ok(m) => m,
        // Misconfiguration (no SMTP host): retry, an admin may fix it.
        Err(e) => return fail(pool, &email, "smtp", &e, true, last_attempt).await,
    };
    let ctx = context(state, &email.data, email.secret.as_ref()).await;
    let rendered = match templates::render(Some(&theme_dir(state)), &email.template, &ctx) {
        Ok(r) => r,
        // Capture keeps module emails without a template readable in the
        // mailbox; a real transport must not send a blank.
        Err(templates::TemplateError::NotFound(_)) if matches!(mailer, Mailer::Capture) => {
            templates::Rendered {
                subject: email.template.clone(),
                text: serde_json::to_string_pretty(&email.data).unwrap_or_default(),
                html: None,
            }
        }
        Err(e) => return fail(pool, &email, mailer.name(), &e.to_string(), false, true).await,
    };
    let sent = match &mailer {
        Mailer::Capture => {
            // The template and id only: the recipient and data are personal
            // data and stay in the database.
            tracing::info!(email = %email.id, template = %email.template, module = ?email.module, "email captured (not sent)");
            Ok(())
        }
        Mailer::Smtp(m) => m.send(&email, &rendered).await,
    };
    match sent {
        Ok(()) => {
            // Bodies are kept for captured email only (it's the mailbox);
            // sent email may carry single-use links that shouldn't linger.
            // Secret values are redacted either way.
            let keep = matches!(mailer, Mailer::Capture);
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE emails
                    SET status = $2, transport = $3, sent_at = now(), error = NULL,
                        attempts = attempts + 1, subject = $4,
                        body_text = $5, body_html = $6, updated_at = now(), {REDACT_SECRET}
                  WHERE id = $1"
            )))
            .bind(id)
            .bind(mailer.delivered_status())
            .bind(mailer.name())
            .bind(&rendered.subject)
            .bind(keep.then_some(&rendered.text))
            .bind(if keep { rendered.html.as_ref() } else { None })
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
            Ok(())
        }
        Err(e) => {
            fail(
                pool,
                &email,
                mailer.name(),
                &e.message,
                !e.permanent,
                last_attempt,
            )
            .await
        }
    }
}

/// Records a failed attempt: `failed` while a transient failure has attempts
/// left, else `dead`. Transient failures return `Err` (the job retries or
/// dead-letters too); permanent ones return `Ok`.
async fn fail(
    pool: &PgPool,
    email: &Email,
    transport: &str,
    error: &str,
    transient: bool,
    last_attempt: bool,
) -> Result<(), String> {
    let error = redact_addresses(error);
    let retry = transient && !last_attempt;
    let status = if retry { "failed" } else { "dead" };
    // A retry needs the secret values again; a dead email never will.
    let redact = if retry {
        String::new()
    } else {
        format!(", {REDACT_SECRET}")
    };
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE emails SET status = $2, transport = $3, error = $4,
                attempts = attempts + 1, updated_at = now(){redact}
          WHERE id = $1"
    )))
    .bind(email.id)
    .bind(status)
    .bind(transport)
    .bind(&error)
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;
    if !retry {
        tracing::warn!(email = %email.id, template = %email.template, %error, "email dead-lettered");
    }
    if transient { Err(error) } else { Ok(()) }
}

/// Sends `template` to `to` now, outside the queue, and returns the delivered
/// row: the admin's test-send. A failure is recorded as `dead` (it isn't
/// retried) and returned as a readable message.
pub async fn send_now(
    state: &AppState,
    template: &str,
    to: &str,
    data: &Value,
) -> Result<Email, String> {
    let mut conn = state.pool.acquire().await.map_err(|e| e.to_string())?;
    let id = insert(&mut conn, None, template, to, data, None, None)
        .await?
        .id();
    drop(conn);
    deliver(state, id, true).await?;
    let email = find(&state.pool, id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("the email vanished")?;
    match email.status.as_str() {
        "sent" | "captured" => Ok(email),
        _ => Err(email
            .error
            .clone()
            .unwrap_or_else(|| "sending failed".into())),
    }
}

pub async fn find(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Email>> {
    sqlx::query_as("SELECT * FROM emails WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Recent emails, newest first.
pub async fn list(pool: &PgPool, limit: i64) -> sqlx::Result<Vec<Email>> {
    sqlx::query_as("SELECT * FROM emails ORDER BY created_at DESC, id DESC LIMIT $1")
        .bind(limit.clamp(1, 500))
        .fetch_all(pool)
        .await
}

/// One row of the delivery log as the admin listing shows it (E09b-04): the
/// recipient masked, no data and no body.
#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub id: Uuid,
    pub module: Option<String>,
    pub template: String,
    pub to: String,
    pub status: String,
    pub transport: Option<String>,
    pub attempts: i32,
    pub error: Option<String>,
    pub subject: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub sent_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl From<Email> for LogEntry {
    fn from(e: Email) -> Self {
        Self {
            id: e.id,
            module: e.module,
            template: e.template,
            to: mask_address(&e.to_addr),
            status: e.status,
            transport: e.transport,
            attempts: e.attempts,
            error: e.error,
            subject: e.subject,
            created_at: e.created_at,
            sent_at: e.sent_at,
        }
    }
}

/// The delivery log, newest first, optionally one status.
pub async fn log(pool: &PgPool, status: Option<&str>, limit: i64) -> sqlx::Result<Vec<LogEntry>> {
    let rows: Vec<Email> = sqlx::query_as(
        "SELECT * FROM emails WHERE ($1::text IS NULL OR status = $1)
          ORDER BY created_at DESC, id DESC LIMIT $2",
    )
    .bind(status)
    .bind(limit.clamp(1, 500))
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(LogEntry::from).collect())
}

/// A delivery as the agent's `email.deliveries` tool sees it (E09b-04,
/// `docs/ai-agent.md` §5.4): status only. No address, subject, data or body;
/// the recipient is an HMAC (`data/secrets/recipients.key`), so repeated
/// sends to one address can be told apart without revealing it, and the
/// error has every address masked.
#[derive(Debug, Clone, Serialize)]
pub struct DeliveryStatus {
    pub id: Uuid,
    pub at: chrono::DateTime<chrono::Utc>,
    pub module: Option<String>,
    pub template: String,
    pub status: String,
    pub attempts: i32,
    pub sent_at: Option<chrono::DateTime<chrono::Utc>>,
    pub error: Option<String>,
    pub recipient_hash: String,
}

/// Filters for [`deliveries`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryFilter {
    /// Only deliveries created at or after this time.
    pub since: Option<chrono::DateTime<chrono::Utc>>,
    pub template: Option<String>,
    /// `queued`, `sent`, `captured`, `failed` or `dead`.
    pub status: Option<String>,
    /// 1–200, default 50.
    pub limit: Option<i64>,
}

/// The delivery log for the agent and MCP, newest first.
pub async fn deliveries(state: &AppState, f: &DeliveryFilter) -> ApiResult<Vec<DeliveryStatus>> {
    if let Some(s) = &f.status
        && !["queued", "sent", "captured", "failed", "dead"].contains(&s.as_str())
    {
        return Err(ApiError::field(
            "status",
            "Use queued, sent, captured, failed or dead.",
        ));
    }
    let key = crate::secrets::key(&state.config.data_root().secrets().join("recipients.key"))
        .map_err(ApiError::internal)?;
    #[allow(clippy::type_complexity)]
    let rows: Vec<(
        Uuid,
        chrono::DateTime<chrono::Utc>,
        Option<String>,
        String,
        String,
        i32,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<String>,
        String,
    )> = sqlx::query_as(
        "SELECT id, created_at, module, template, status, attempts, sent_at, error, to_addr
           FROM emails
          WHERE ($1::timestamptz IS NULL OR created_at >= $1)
            AND ($2::text IS NULL OR template = $2)
            AND ($3::text IS NULL OR status = $3)
          ORDER BY created_at DESC, id DESC LIMIT $4",
    )
    .bind(f.since)
    .bind(&f.template)
    .bind(&f.status)
    .bind(f.limit.unwrap_or(50).clamp(1, 200))
    .fetch_all(&state.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, at, module, template, status, attempts, sent_at, error, to)| DeliveryStatus {
                id,
                at,
                module,
                template,
                status,
                attempts,
                sent_at,
                error: error.map(|e| redact_addresses(&e).chars().take(300).collect()),
                recipient_hash: recipient_hash(&key, &to),
            },
        )
        .collect())
}

/// HMAC-SHA256 of the lower-cased address, first 16 hex characters.
fn recipient_hash(key: &[u8; 32], addr: &str) -> String {
    use hmac::{Hmac, KeyInit, Mac};
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(addr.trim().to_lowercase().as_bytes());
    hex::encode(&mac.finalize().into_bytes()[..8])
}

/// Default delivery-log retention, in days (E09b-04).
pub const DEFAULT_RETENTION_DAYS: i64 = 30;

/// The core cron job that deletes old delivery-log rows.
pub const PURGE_JOB: &str = "core.email.purge";

/// Deletes finished emails (`sent`, `captured`, `failed`, `dead`) older than
/// the `email.retention_days` setting (default 30; `0` keeps them forever),
/// in batches. Queued emails are never deleted. Returns how many went.
pub async fn purge(state: &AppState, now: chrono::DateTime<chrono::Utc>) -> ApiResult<u64> {
    let days = settings::get(&state.pool, "email.retention_days")
        .await?
        .and_then(|v| v.as_i64())
        .unwrap_or(DEFAULT_RETENTION_DAYS);
    if days <= 0 {
        return Ok(0);
    }
    let cutoff = now - chrono::Duration::days(days);
    let mut total = 0;
    loop {
        let n = sqlx::query(
            "DELETE FROM emails WHERE id IN (
               SELECT id FROM emails
                WHERE status IN ('sent', 'captured', 'failed', 'dead') AND created_at < $1
                LIMIT 1000)",
        )
        .bind(cutoff)
        .execute(&state.pool)
        .await?
        .rows_affected();
        total += n;
        if n < 1000 {
            break;
        }
    }
    if total > 0 {
        audit::record(
            &state.pool,
            None,
            "email.purge",
            None,
            json!({ "deleted": total, "older_than_days": days }),
        )
        .await?;
    }
    Ok(total)
}

/// `john.doe@example.com` → `j***@e***.com`. Keeps enough to tell rows apart.
pub fn mask_address(addr: &str) -> String {
    let Some((local, domain)) = addr.rsplit_once('@') else {
        return "***".into();
    };
    let first = |s: &str| s.chars().next().map(String::from).unwrap_or_default();
    let (host, tld) = match domain.rsplit_once('.') {
        Some((h, t)) => (h, format!(".{t}")),
        None => (domain, String::new()),
    };
    format!("{}***@{}***{tld}", first(local), first(host))
}

/// Masks every email address in `text` (SMTP errors often echo the recipient).
pub fn redact_addresses(text: &str) -> String {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+").expect("valid address pattern")
    });
    re.replace_all(text, |c: &regex::Captures<'_>| mask_address(&c[0]))
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_addresses() {
        assert_eq!(mask_address("john.doe@example.com"), "j***@e***.com");
        assert_eq!(mask_address("a@localhost"), "a***@l***");
        assert_eq!(mask_address("nonsense"), "***");
        assert_eq!(
            redact_addresses("550 5.1.1 <bob@example.org>: user unknown"),
            "550 5.1.1 <b***@e***.org>: user unknown"
        );
    }

    #[test]
    fn address_validation_refuses_injection() {
        assert!(valid_address("a@example.com"));
        for bad in [
            "",
            "no-at",
            "a@b@c",
            "a@example.com\r\nBcc: x@y",
            "a b@example.com",
            "a@example.com, b@example.com",
            "@example.com",
            "a@",
        ] {
            assert!(!valid_address(bad), "{bad:?}");
        }
    }
}
