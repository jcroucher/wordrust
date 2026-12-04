//! Forms (E16c-06): a minimal first-party form builder. Contact Form 7 forms
//! import into it (E16c-07).
//!
//! - A form ([`Form`]) is a list of [`Field`]s, the mails a submission sends
//!   ([`Mail`]: minijinja templates over the submitted fields) and the
//!   visitor-facing messages. The theme's `form` section renders it through
//!   the `forms.form@1` query.
//! - `POST /forms/{slug}` ([`http`]) takes a submission. In order: a per-address
//!   rate limit; the spam traps (a honeypot field, and a signed render time
//!   that must be at least [`MIN_SECONDS`] old), which refuse **silently**:
//!   the sender sees the same answer as a success, so a bot learns nothing;
//!   validation against the fields; then the submission and its mails are
//!   written in one transaction. Files go to private media.
//! - Submissions ([`Submission`]) are personal data, append-only, and are
//!   deleted after the form's `retention_days` by [`purge`] ([`PURGE_JOB`]).
//!
//! Mail goes through the `core.form-mail` email template: the form's own
//! subject and body are rendered first (fuel-limited, HTML-escaped for HTML
//! mail) and handed to it. Recipients are rendered too (so a confirmation
//! can go to the sender's address), each must be one valid address, and at
//! most [`MAX_RECIPIENTS`] get each mail.
//!
//! The time trap and page caching [I]: the time is signed when the section
//! renders, so a page served from the cache carries its render time. That
//! only makes the minimum age easier to meet; there's no maximum age, since a
//! long-cached page must still take submissions.

pub mod http;

use std::collections::BTreeMap;
use std::net::IpAddr;

use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::audit;
use crate::email;
use crate::error::{ApiError, ApiResult, pg_code};
use crate::state::AppState;

/// The honeypot field: hidden from people, irresistible to bots. Field names
/// can't start with `_`, so it never collides with one.
pub const HONEYPOT: &str = "_website";
/// The signed render time.
pub const TOKEN: &str = "_t";
/// Where to send a visitor without JavaScript afterwards (a local path).
pub const RETURN: &str = "_return";
/// A submission sooner than this after the form rendered is a bot's.
pub const MIN_SECONDS: i64 = 3;
/// Recipients per mail.
pub const MAX_RECIPIENTS: usize = 5;
/// Fields per form.
pub const MAX_FIELDS: usize = 50;
/// Largest file a field may accept.
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// Submissions per address per minute (`CMS_FORM_RATE`, `0` turns it off).
pub const DEFAULT_RATE: u32 = 10;
/// Stored submissions per form per minute, from everyone
/// (`CMS_FORM_SITE_RATE`).
pub const DEFAULT_SITE_RATE: u32 = 60;
pub const PURGE_JOB: &str = "core.forms.purge";

const KINDS: &[&str] = &[
    "text", "email", "url", "tel", "number", "range", "date", "textarea", "select", "checkbox",
    "radio", "consent", "file",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub required: bool,
    /// Choices of `select`, `checkbox` and `radio`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// Several choices (`checkbox` always; `select` when set).
    #[serde(default)]
    pub multiple: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minlength: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maxlength: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// `file`: the largest upload, in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// `file`: allowed extensions (`pdf`, `jpg`); empty allows what media
    /// accepts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_types: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mail {
    /// Addresses, comma-separated; a template (`{{ fields.email }}`).
    pub to: String,
    pub subject: String,
    pub body: String,
    /// The body is HTML (values are escaped into it).
    #[serde(default)]
    pub html: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Messages {
    #[serde(default = "sent_message")]
    pub sent: String,
    #[serde(default = "invalid_message")]
    pub invalid: String,
}

fn sent_message() -> String {
    "Thank you. Your message was sent.".into()
}

fn invalid_message() -> String {
    "Please check the fields marked below.".into()
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Form {
    pub id: Uuid,
    pub slug: String,
    pub title: String,
    #[sqlx(json)]
    pub fields: Vec<Field>,
    pub submit_label: String,
    #[sqlx(json)]
    pub mail: Vec<Mail>,
    #[sqlx(json)]
    pub messages: Messages,
    pub retention_days: i32,
    pub origin: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A form as submitted to the API (create or replace).
#[derive(Debug, Clone, Deserialize)]
pub struct FormInput {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub fields: Vec<Field>,
    #[serde(default = "send")]
    pub submit_label: String,
    #[serde(default)]
    pub mail: Vec<Mail>,
    #[serde(default)]
    pub messages: Option<Messages>,
    #[serde(default = "a_year")]
    pub retention_days: i32,
    #[serde(default)]
    pub origin: Option<String>,
}

fn send() -> String {
    "Send".into()
}

fn a_year() -> i32 {
    365
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Submission {
    pub id: Uuid,
    pub form_id: Option<Uuid>,
    pub form_title: String,
    pub data: Value,
    pub files: Value,
    pub remote_ip: Option<String>,
    pub origin: Option<String>,
    pub created_at: DateTime<Utc>,
}

fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Fuel per rendered part of a mail.
const FUEL: u64 = 20_000;

fn mail_env() -> minijinja::Environment<'static> {
    let mut env = minijinja::Environment::new();
    env.set_fuel(Some(FUEL));
    env
}

/// Checks a form definition; the message says what's wrong.
pub fn validate(f: &FormInput) -> Result<(), String> {
    if !valid_slug(&f.slug) {
        return Err("The slug must be lowercase letters, digits and dashes.".into());
    }
    if f.title.trim().is_empty() || f.title.chars().count() > 200 {
        return Err("The title must be 1–200 characters.".into());
    }
    if f.fields.len() > MAX_FIELDS {
        return Err(format!("A form has at most {MAX_FIELDS} fields."));
    }
    if !(0..=36_500).contains(&f.retention_days) {
        return Err("Retention must be 0–36500 days.".into());
    }
    let mut seen = std::collections::HashSet::new();
    for field in &f.fields {
        if !valid_name(&field.name) {
            return Err(format!(
                "“{}” isn't a field name (lowercase letters, digits and _, starting with a letter).",
                field.name
            ));
        }
        if !seen.insert(field.name.as_str()) {
            return Err(format!("Two fields are named “{}”.", field.name));
        }
        if !KINDS.contains(&field.kind.as_str()) {
            return Err(format!("“{}” isn't a field type.", field.kind));
        }
        if matches!(field.kind.as_str(), "select" | "checkbox" | "radio")
            && field.options.is_empty()
        {
            return Err(format!("The field “{}” needs options.", field.name));
        }
        if field
            .file_types
            .iter()
            .any(|t| t.is_empty() || t.len() > 10 || !t.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            return Err(format!(
                "The field “{}” has a file type that isn't an extension.",
                field.name
            ));
        }
        if field.max_bytes.is_some_and(|b| b > MAX_FILE_BYTES) {
            return Err(format!(
                "Files can be at most {} MB.",
                MAX_FILE_BYTES / 1024 / 1024
            ));
        }
    }
    let env = mail_env();
    for (i, m) in f.mail.iter().enumerate() {
        for (part, src) in [("to", &m.to), ("subject", &m.subject), ("body", &m.body)] {
            if part != "body" && src.trim().is_empty() {
                return Err(format!("Mail {} needs a “{part}”.", i + 1));
            }
            if let Err(e) = env.template_from_str(src) {
                return Err(format!("Mail {} {part}: {e}", i + 1));
            }
        }
    }
    Ok(())
}

macro_rules! columns {
    () => {
        "id, slug, title, fields, submit_label, mail, messages, retention_days, origin, created_at, updated_at"
    };
}

pub async fn list(pool: &PgPool) -> sqlx::Result<Vec<(Form, i64)>> {
    let forms: Vec<Form> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM forms ORDER BY title, slug"
    ))
    .fetch_all(pool)
    .await?;
    let counts: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT form_id, count(*) FROM form_submissions WHERE form_id IS NOT NULL GROUP BY form_id",
    )
    .fetch_all(pool)
    .await?;
    let counts: BTreeMap<Uuid, i64> = counts.into_iter().collect();
    Ok(forms
        .into_iter()
        .map(|f| {
            let n = counts.get(&f.id).copied().unwrap_or(0);
            (f, n)
        })
        .collect())
}

pub async fn find(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Form>> {
    sqlx::query_as(concat!("SELECT ", columns!(), " FROM forms WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_by_slug(pool: &PgPool, slug: &str) -> sqlx::Result<Option<Form>> {
    sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM forms WHERE slug = $1"
    ))
    .bind(slug)
    .fetch_optional(pool)
    .await
}

/// Creates (`id` none) or replaces a form.
pub async fn save(conn: &mut PgConnection, id: Option<Uuid>, f: &FormInput) -> ApiResult<Form> {
    validate(f).map_err(ApiError::bad_request)?;
    let messages = f.messages.clone().unwrap_or_else(|| Messages {
        sent: sent_message(),
        invalid: invalid_message(),
    });
    let res = match id {
        None => sqlx::query_as(concat!(
            "INSERT INTO forms (id, slug, title, fields, submit_label, mail, messages, retention_days, origin)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING ",
            columns!()
        ))
        .bind(Uuid::now_v7()),
        Some(id) => sqlx::query_as(concat!(
            "UPDATE forms SET slug = $2, title = $3, fields = $4, submit_label = $5, mail = $6,
                    messages = $7, retention_days = $8, origin = coalesce($9, origin), updated_at = now()
              WHERE id = $1 RETURNING ",
            columns!()
        ))
        .bind(id),
    }
    .bind(&f.slug)
    .bind(f.title.trim())
    .bind(json!(f.fields))
    .bind(&f.submit_label)
    .bind(json!(f.mail))
    .bind(json!(messages))
    .bind(f.retention_days)
    .bind(&f.origin)
    .fetch_optional(&mut *conn)
    .await;
    match res {
        Ok(Some(form)) => Ok(form),
        Ok(None) => Err(ApiError::not_found()),
        Err(e) if pg_code(&e).as_deref() == Some("23505") => Err(ApiError::conflict(
            "slug_taken",
            format!("Another form has the slug “{}”.", f.slug),
        )),
        Err(e) => Err(e.into()),
    }
}

/// Deletes a form; its submissions stay, without it.
pub async fn delete(conn: &mut PgConnection, id: Uuid) -> ApiResult<Form> {
    sqlx::query_as(concat!(
        "DELETE FROM forms WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or_else(ApiError::not_found)
}

/// Which submissions to list.
#[derive(Debug, Clone, Copy)]
pub enum Of {
    Form(Uuid),
    /// Imported messages whose form didn't come over.
    NoForm,
}

pub async fn submissions(
    pool: &PgPool,
    of: Of,
    limit: i64,
    offset: i64,
) -> sqlx::Result<(Vec<Submission>, i64)> {
    // `$1` null lists the submissions without a form.
    let id = match of {
        Of::Form(id) => Some(id),
        Of::NoForm => None,
    };
    let rows = sqlx::query_as(
        "SELECT id, form_id, form_title, data, files, remote_ip, origin, created_at
           FROM form_submissions
          WHERE (form_id = $1 OR ($1::uuid IS NULL AND form_id IS NULL))
          ORDER BY created_at DESC, id DESC LIMIT $2 OFFSET $3",
    )
    .bind(id)
    .bind(limit.clamp(1, 200))
    .bind(offset.max(0))
    .fetch_all(pool)
    .await?;
    let total = sqlx::query_scalar(
        "SELECT count(*) FROM form_submissions
          WHERE (form_id = $1 OR ($1::uuid IS NULL AND form_id IS NULL))",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    Ok((rows, total))
}

pub async fn find_submission(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Submission>> {
    sqlx::query_as(
        "SELECT id, form_id, form_title, data, files, remote_ip, origin, created_at
           FROM form_submissions WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Deletes a submission's row; the caller deletes its files
/// ([`remove_files`]) once that's committed.
pub async fn delete_submission(conn: &mut PgConnection, id: Uuid) -> ApiResult<Submission> {
    sqlx::query_as(
        "DELETE FROM form_submissions WHERE id = $1
         RETURNING id, form_id, form_title, data, files, remote_ip, origin, created_at",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or_else(ApiError::not_found)
}

// ---- The time trap ----------------------------------------------------------

fn signing_key(state: &AppState) -> std::io::Result<[u8; 32]> {
    crate::secrets::key(&state.config.data_root().secrets().join("forms.key"))
}

fn mac(key: &[u8; 32], slug: &str, at: i64) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("any key length works");
    mac.update(format!("form:{slug}:{at}").as_bytes());
    mac
}

/// The signed render time a form carries in [`TOKEN`].
pub fn token(state: &AppState, slug: &str, now: DateTime<Utc>) -> std::io::Result<String> {
    let at = now.timestamp();
    let key = signing_key(state)?;
    Ok(format!(
        "{at}.{}",
        hex::encode(mac(&key, slug, at).finalize().into_bytes())
    ))
}

/// Whether `token` is a valid render time for `slug` at least [`MIN_SECONDS`]
/// before `now` (constant-time).
pub fn token_ok(state: &AppState, slug: &str, token: &str, now: DateTime<Utc>) -> bool {
    let Some((at, sig)) = token.split_once('.') else {
        return false;
    };
    let (Ok(at), Ok(sig), Ok(key)) = (at.parse::<i64>(), hex::decode(sig), signing_key(state))
    else {
        return false;
    };
    now.timestamp() - at >= MIN_SECONDS && mac(&key, slug, at).verify_slice(&sig).is_ok()
}

// ---- Submitting ---------------------------------------------------------------

/// A submission as received.
#[derive(Debug, Clone, Default)]
pub struct Incoming {
    /// Every value per name (checkboxes repeat).
    pub values: BTreeMap<String, Vec<String>>,
    /// `(field, file name, bytes)`.
    pub files: Vec<(String, String, Vec<u8>)>,
    pub ip: Option<IpAddr>,
    /// The page the form was on (the `Referer`), for mail templates.
    pub page_url: Option<String>,
}

impl Incoming {
    fn first(&self, name: &str) -> Option<&str> {
        self.values
            .get(name)
            .and_then(|v| v.first())
            .map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Stored(Uuid),
    /// A spam trap fired. Answered like a success.
    Trapped(&'static str),
    /// Per-field messages.
    Invalid(BTreeMap<String, String>),
    /// The form took its share for this minute: retry after these seconds.
    Limited(u64),
}

fn label(f: &Field) -> &str {
    if f.label.trim().is_empty() {
        &f.name
    } else {
        &f.label
    }
}

/// Checks the values against the fields: the stored data, or the errors.
pub fn check(
    form: &Form,
    inc: &Incoming,
) -> Result<BTreeMap<String, Value>, BTreeMap<String, String>> {
    let mut data = BTreeMap::new();
    let mut errors = BTreeMap::new();
    for f in &form.fields {
        let values: Vec<&str> = inc
            .values
            .get(&f.name)
            .map(|v| {
                v.iter()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let name = label(f);
        if f.kind == "file" {
            let allowed: Vec<&str> = if f.file_types.is_empty() {
                DEFAULT_FILE_TYPES.to_vec()
            } else {
                f.file_types.iter().map(String::as_str).collect()
            };
            let has = inc
                .files
                .iter()
                .any(|(n, _, b)| n == &f.name && !b.is_empty());
            if f.required && !has {
                errors.insert(f.name.clone(), format!("Please attach {name}."));
            }
            for (_, fname, bytes) in inc
                .files
                .iter()
                .filter(|(n, _, b)| n == &f.name && !b.is_empty())
            {
                let max = f.max_bytes.unwrap_or(MAX_FILE_BYTES).min(MAX_FILE_BYTES);
                let ext = fname
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_ascii_lowercase())
                    .unwrap_or_default();
                if bytes.len() as u64 > max {
                    errors.insert(
                        f.name.clone(),
                        format!("The file is larger than {} KB.", max / 1024),
                    );
                } else if !allowed.iter().any(|t| t.eq_ignore_ascii_case(&ext)) {
                    errors.insert(
                        f.name.clone(),
                        format!("The file must be one of: {}.", allowed.join(", ")),
                    );
                }
            }
            continue;
        }
        if values.is_empty() {
            if f.required {
                let msg = if f.kind == "consent" {
                    format!("Please accept: {name}")
                } else {
                    format!("Please fill in {name}.")
                };
                errors.insert(f.name.clone(), msg);
            }
            continue;
        }
        let multi = f.kind == "checkbox" || (f.kind == "select" && f.multiple);
        if !multi && values.len() > 1 {
            errors.insert(f.name.clone(), format!("Please give one value for {name}."));
            continue;
        }
        let v = values[0];
        let chars = v.chars().count();
        let limit = f
            .maxlength
            .map_or(if f.kind == "textarea" { 10_000 } else { 1_000 }, |m| {
                m as usize
            });
        let err = match f.kind.as_str() {
            _ if !multi && chars > limit => {
                Some(format!("{name} can be at most {limit} characters."))
            }
            _ if f.minlength.is_some_and(|m| chars < m as usize) => Some(format!(
                "{name} must be at least {} characters.",
                f.minlength.unwrap_or(0)
            )),
            "email" if !email::valid_address(v) => Some("Please enter an email address.".into()),
            "url" if !url::Url::parse(v).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) => {
                Some("Please enter a web address (https://…).".into())
            }
            "number" | "range" => match v.parse::<f64>() {
                Ok(n) if n.is_finite() => {
                    if f.min.is_some_and(|m| n < m) || f.max.is_some_and(|m| n > m) {
                        Some(format!(
                            "{name} must be between {} and {}.",
                            f.min.map_or("…".into(), |m| m.to_string()),
                            f.max.map_or("…".into(), |m| m.to_string())
                        ))
                    } else {
                        None
                    }
                }
                _ => Some(format!("{name} must be a number.")),
            },
            "date" if chrono::NaiveDate::parse_from_str(v, "%Y-%m-%d").is_err() => {
                Some("Please enter a date.".into())
            }
            "select" | "checkbox" | "radio"
                if values.iter().any(|v| !f.options.iter().any(|o| o == v)) =>
            {
                Some(format!("Please choose from the options for {name}."))
            }
            _ => None,
        };
        if let Some(e) = err {
            errors.insert(f.name.clone(), e);
            continue;
        }
        let value = match f.kind.as_str() {
            "consent" => json!("yes"),
            _ if multi => json!(values),
            _ => json!(v),
        };
        data.insert(f.name.clone(), value);
    }
    if errors.is_empty() {
        Ok(data)
    } else {
        Err(errors)
    }
}

/// The context mail templates see.
fn mail_context(
    site: &Value,
    form: &Form,
    data: &BTreeMap<String, Value>,
    inc: &Incoming,
    now: DateTime<Utc>,
) -> Value {
    let fields: serde_json::Map<String, Value> = form
        .fields
        .iter()
        .map(|f| {
            let v = match data.get(&f.name) {
                Some(Value::Array(a)) => a
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
                Some(Value::String(s)) => s.clone(),
                _ if f.kind == "file" => {
                    if inc.files.iter().any(|(n, ..)| n == &f.name) {
                        "(attached; see the submission)".into()
                    } else {
                        String::new()
                    }
                }
                _ => String::new(),
            };
            (f.name.clone(), json!(v))
        })
        .collect();
    json!({
        "fields": fields,
        "form": { "title": form.title, "slug": form.slug },
        "site": site,
        "submitted_at": now.format("%Y-%m-%d %H:%M UTC").to_string(),
        "meta": {
            "remote_ip": inc.ip.map(|i| i.to_string()).unwrap_or_default(),
            "url": inc.page_url.clone().unwrap_or_default(),
            "page_title": "",
        },
    })
}

/// One mail, rendered: `(recipients, subject, text, html)`.
pub fn render_mail(
    m: &Mail,
    ctx: &Value,
) -> Result<(Vec<String>, String, String, Option<String>), String> {
    let env = mail_env();
    let ctx = minijinja::Value::from(minijinja::value::Serde(ctx));
    let render = |name: &str, src: &str| {
        env.render_named_str(name, src, ctx.clone())
            .map_err(|e| e.to_string())
    };
    // Each comma-separated part renders to at most one address: a visitor's
    // value can't turn into a list of recipients.
    let mut to = Vec::new();
    for part in m.to.split(',').take(MAX_RECIPIENTS) {
        let addr = render("to.txt", part)?;
        let addr = addr.trim();
        if email::valid_address(addr) {
            to.push(addr.to_string());
        }
    }
    let subject = render("subject.txt", &m.subject)?;
    let (text, html) = if m.html {
        let html = render("body.html", &m.body)?;
        (html_text(&html), Some(html))
    } else {
        (render("body.txt", &m.body)?, None)
    };
    Ok((to, subject, text, html))
}

/// The plain-text part of an HTML mail: line breaks kept, tags dropped.
fn html_text(html: &str) -> String {
    static BREAK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)<br\s*/?>|</p>|</div>|</li>|</h[1-6]>").expect("static regex")
    });
    static TAG: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"<[^>]*>").expect("static regex"));
    let text = BREAK.replace_all(html, "\n");
    let text = TAG.replace_all(&text, "");
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&#x2f;", "/")
        .replace("&amp;", "&")
        .trim()
        .to_string()
}

/// The site values mail templates see: title, URL and the first admin's
/// address.
async fn site_values(state: &AppState) -> ApiResult<Value> {
    let identity = crate::site_settings::identity(state).await?;
    let admin: Option<String> = sqlx::query_scalar(
        "SELECT email FROM users WHERE role = 'admin' ORDER BY created_at LIMIT 1",
    )
    .fetch_optional(&state.pool)
    .await?;
    Ok(json!({
        "title": identity.title,
        "url": state.config.base(),
        "admin_email": admin.unwrap_or_default(),
    }))
}

// ---- Files -------------------------------------------------------------------
//
// A submission's files live in `uploads/forms/<submission id>/<field>`: not in
// the media library (which deduplicates against public files), so deleting
// the submission deletes them. Backups carry them with the other uploads.

/// File types a file field accepts when it names none.
pub const DEFAULT_FILE_TYPES: &[&str] = &["pdf", "jpg", "jpeg", "png", "gif", "webp", "txt"];

pub fn files_dir(state: &AppState, submission: Uuid) -> std::path::PathBuf {
    state
        .config
        .data_root()
        .form_uploads()
        .join(submission.to_string())
}

fn write_files(dir: &std::path::Path, files: &[(String, Vec<u8>)]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::create_dir(dir)?;
    for (field, bytes) in files {
        // Field names are `[a-z][a-z0-9_]*`: safe as file names.
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(field))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    Ok(())
}

/// Deletes a submission's files (having none is fine).
pub fn remove_files(state: &AppState, submission: Uuid) {
    let dir = files_dir(state, submission);
    if let Err(e) = std::fs::remove_dir_all(&dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(dir = %dir.display(), error = %e, "couldn't delete a form submission's files");
    }
}

/// A visitor's file name, for display and downloads only: printable, no
/// path, at most 100 characters.
fn file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '"' | ';'))
        .take(100)
        .collect();
    if clean.trim().is_empty() {
        "file".into()
    } else {
        clean
    }
}

/// A submission's stored file: `(download name, bytes)`.
pub async fn read_file(
    state: &AppState,
    submission: &Submission,
    field: &str,
) -> ApiResult<(String, Vec<u8>)> {
    if !valid_name(field) {
        return Err(ApiError::not_found());
    }
    let Some(meta) = submission.files.get(field) else {
        return Err(ApiError::not_found());
    };
    let bytes = tokio::fs::read(files_dir(state, submission.id).join(field))
        .await
        .map_err(|_| ApiError::not_found())?;
    let name = meta["name"]
        .as_str()
        .map_or_else(|| "file".into(), file_name);
    Ok((name, bytes))
}

/// The limiter key of a form's stored-submission cap.
pub fn cap_key(form: &Form) -> String {
    format!("form:{}", form.id)
}

/// Stored submissions per form per minute (`CMS_FORM_SITE_RATE`).
pub fn site_rate() -> Option<u32> {
    let n = std::env::var("CMS_FORM_SITE_RATE")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_SITE_RATE);
    (n > 0).then_some(n)
}

/// Takes a submission: the traps, validation, then the row, its files and
/// its mails. The caller has rate-limited it.
pub async fn submit(
    state: &AppState,
    form: &Form,
    inc: &Incoming,
    now: DateTime<Utc>,
) -> ApiResult<Outcome> {
    if inc.first(HONEYPOT).is_some_and(|v| !v.is_empty()) {
        return Ok(Outcome::Trapped("honeypot"));
    }
    if !inc
        .first(TOKEN)
        .is_some_and(|t| token_ok(state, &form.slug, t, now))
    {
        return Ok(Outcome::Trapped("time"));
    }
    let data = match check(form, inc) {
        Ok(d) => d,
        Err(errors) => return Ok(Outcome::Invalid(errors)),
    };
    // Per form, whatever the address: a cap on the mail one form can send,
    // which holds behind a proxy too. Only what would be stored and mailed
    // counts, so junk requests can't use up real visitors' share.
    if let Err(retry) = state.form_rate_limiter.check(&cap_key(form), site_rate()) {
        return Ok(Outcome::Limited(retry));
    }
    let id = Uuid::now_v7();
    // Files: the submission's own directory, after everything else passed.
    let mut files = serde_json::Map::new();
    let mut kept: Vec<(String, Vec<u8>)> = Vec::new();
    for (field, name, bytes) in inc.files.iter().filter(|(_, _, b)| !b.is_empty()) {
        if !form
            .fields
            .iter()
            .any(|f| &f.name == field && f.kind == "file")
            || files.contains_key(field)
        {
            continue;
        }
        kept.push((field.clone(), bytes.clone()));
        files.insert(
            field.clone(),
            json!({ "name": file_name(name), "bytes": bytes.len() }),
        );
    }
    if !kept.is_empty() {
        let dir = files_dir(state, id);
        let written = tokio::task::spawn_blocking({
            let dir = dir.clone();
            move || write_files(&dir, &kept)
        })
        .await
        .map_err(ApiError::internal)?;
        if let Err(e) = written {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(ApiError::internal(e));
        }
    }
    // From here a failure deletes the files again.
    match store(state, form, inc, now, id, data, files).await {
        Ok(()) => Ok(Outcome::Stored(id)),
        Err(e) => {
            remove_files(state, id);
            Err(e)
        }
    }
}

/// Writes the submission row and queues its mails, in one transaction.
async fn store(
    state: &AppState,
    form: &Form,
    inc: &Incoming,
    now: DateTime<Utc>,
    id: Uuid,
    data: BTreeMap<String, Value>,
    files: serde_json::Map<String, Value>,
) -> ApiResult<()> {
    let site = site_values(state).await?;
    let ctx = mail_context(&site, form, &data, inc, now);
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO form_submissions (id, form_id, form_title, data, files, remote_ip, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(form.id)
    .bind(&form.title)
    .bind(json!(data))
    .bind(Value::Object(files))
    .bind(inc.ip.map(|i| i.to_string()))
    .bind(now)
    .execute(&mut *tx)
    .await?;
    for m in &form.mail {
        let (to, subject, text, html) = match render_mail(m, &ctx) {
            Ok(r) => r,
            Err(e) => {
                // A broken template mustn't lose the submission.
                tracing::warn!(form = %form.slug, error = %e, "form mail didn't render");
                continue;
            }
        };
        for addr in to {
            let data = json!({
                "form": form.title, "subject": subject, "text": text, "html": html,
                "submission": id,
            });
            email::enqueue(&mut tx, None, "core.form-mail", &addr, &data)
                .await
                .map_err(ApiError::internal)?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Stores an imported submission (Flamingo). `form` is none when its form
/// didn't come over. Idempotent on `origin`.
pub async fn import_submission(
    conn: &mut PgConnection,
    form: Option<&Form>,
    data: &Value,
    remote_ip: Option<&str>,
    created_at: DateTime<Utc>,
    origin: &str,
) -> sqlx::Result<bool> {
    let n = sqlx::query(
        "INSERT INTO form_submissions (id, form_id, form_title, data, remote_ip, origin, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (origin) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(form.map(|f| f.id))
    .bind(form.map_or("Imported messages", |f| f.title.as_str()))
    .bind(data)
    .bind(remote_ip)
    .bind(origin)
    .bind(created_at)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// The `core.forms.purge` job: deletes submissions past their form's
/// retention (imported ones without a form use a year). Returns how many.
pub async fn purge(state: &AppState, now: DateTime<Utc>) -> ApiResult<u64> {
    let gone: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM form_submissions s
          USING (SELECT s2.id FROM form_submissions s2 LEFT JOIN forms f ON f.id = s2.form_id
                  WHERE coalesce(f.retention_days, 365) > 0
                    AND s2.created_at < $1 - make_interval(days => coalesce(f.retention_days, 365))) old
          WHERE s.id = old.id
          RETURNING s.id",
    )
    .bind(now)
    .fetch_all(&state.pool)
    .await?;
    for id in &gone {
        remove_files(state, *id);
    }
    let n = gone.len() as u64;
    if n > 0 {
        audit::record(
            &state.pool,
            None,
            "forms.purge",
            None,
            json!({ "deleted": n }),
        )
        .await?;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(fields: Value) -> Form {
        Form {
            id: Uuid::nil(),
            slug: "contact".into(),
            title: "Contact".into(),
            fields: serde_json::from_value(fields).unwrap(),
            submit_label: "Send".into(),
            mail: vec![],
            messages: Messages::default(),
            retention_days: 365,
            origin: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn incoming(pairs: &[(&str, &str)]) -> Incoming {
        let mut inc = Incoming::default();
        for (k, v) in pairs {
            inc.values
                .entry((*k).to_string())
                .or_default()
                .push((*v).to_string());
        }
        inc
    }

    #[test]
    fn values_are_checked_against_fields() {
        let f = form(json!([
            { "name": "name", "type": "text", "label": "Your name", "required": true },
            { "name": "email", "type": "email", "required": true },
            { "name": "seats", "type": "number", "min": 1.0, "max": 10.0 },
            { "name": "extras", "type": "checkbox", "options": ["Parking", "Dinner"] },
            { "name": "terms", "type": "consent", "label": "the terms", "required": true },
        ]));
        let ok = check(
            &f,
            &incoming(&[
                ("name", "Ann"),
                ("email", "ann@example.org"),
                ("seats", "2"),
                ("extras", "Parking"),
                ("extras", "Dinner"),
                ("terms", "1"),
                ("other", "x"),
            ]),
        )
        .unwrap();
        assert_eq!(
            json!(ok),
            json!({ "name": "Ann", "email": "ann@example.org", "seats": "2", "extras": ["Parking", "Dinner"], "terms": "yes" })
        );
        let errors = check(
            &f,
            &incoming(&[("email", "nope"), ("seats", "11"), ("extras", "Boat")]),
        )
        .unwrap_err();
        assert_eq!(
            errors.keys().collect::<Vec<_>>(),
            ["email", "extras", "name", "seats", "terms"]
        );
        assert_eq!(errors["name"], "Please fill in Your name.");
    }

    #[test]
    fn definitions_are_validated() {
        let mut input: FormInput = serde_json::from_value(json!({
            "slug": "contact", "title": "Contact",
            "fields": [{ "name": "email", "type": "email" }],
            "mail": [{ "to": "{{ fields.email }}", "subject": "Hi", "body": "{{ fields.email }}" }],
        }))
        .unwrap();
        assert_eq!(validate(&input), Ok(()));
        input.mail[0].body = "{% if %}".into();
        assert!(validate(&input).unwrap_err().starts_with("Mail 1 body"));
        input.mail.clear();
        input.fields[0].name = "_website".into();
        assert!(
            validate(&input).is_err(),
            "the honeypot's name is never a field"
        );
        input.fields[0].name = "pick".into();
        input.fields[0].kind = "radio".into();
        assert!(validate(&input).unwrap_err().contains("options"));
    }

    #[test]
    fn mail_renders_values_escaped_in_html_and_caps_recipients() {
        let ctx = json!({ "fields": { "name": "<b>Ann</b>", "email": "ann@example.org" } });
        let m = Mail {
            to: "{{ fields.email }}, not an address, a@b.c".into(),
            subject: "From {{ fields.name }}\nBcc: x@y.z".into(),
            body: "<p>{{ fields.name }}</p>".into(),
            html: true,
        };
        let (to, subject, text, html) = render_mail(&m, &ctx).unwrap();
        assert_eq!(text, "<b>Ann</b>", "the text part is the HTML's text");
        assert_eq!(to, ["ann@example.org", "a@b.c"]);
        assert!(subject.starts_with("From <b>Ann</b>"));
        assert_eq!(html.unwrap(), "<p>&lt;b&gt;Ann&lt;&#x2f;b&gt;</p>");
        let many = Mail {
            to: "a@b.c,".repeat(9),
            subject: "s".into(),
            body: "b".into(),
            html: false,
        };
        assert_eq!(render_mail(&many, &ctx).unwrap().0.len(), MAX_RECIPIENTS);
        // A visitor's value is one recipient at most, never a list.
        let ctx = json!({ "fields": { "email": "a@b.c, d@e.f, g@h.i" } });
        let m = Mail {
            to: "{{ fields.email }}".into(),
            subject: "s".into(),
            body: "b".into(),
            html: false,
        };
        assert!(render_mail(&m, &ctx).unwrap().0.is_empty());
    }

    #[test]
    fn a_runaway_template_runs_out_of_fuel() {
        let m = Mail {
            to: "a@b.c".into(),
            subject: "s".into(),
            body:
                "{% for i in range(100000) %}{% for j in range(100000) %}x{% endfor %}{% endfor %}"
                    .into(),
            html: false,
        };
        assert!(render_mail(&m, &json!({})).is_err());
    }
}
