//! The install wizard (E07-09): Site → Admin → Theme → AI provider
//! (optional) → Key backup → Done.
//!
//! It runs only on an empty install. Anything already there (an account,
//! content, media, or an earlier completed wizard) makes it refuse with an
//! explanation; the install-ID interlock (E09d-03, `install.rs`) has already
//! refused to start on stores that disagree, so the wizard never initialises
//! a new site on top of existing data.
//!
//! When `cms serve` starts on a fresh install it writes a one-time **setup
//! code** to `data/secrets/install.token` (0600, written atomically) and logs
//! it ([`prepare`]); the wizard asks for it, so a stranger who finds a freshly
//! started server can't claim it first. No request creates the code, and the
//! check fails closed: a missing, empty or malformed code never matches.
//!
//! The key-backup step hands over the master key (`data/secrets/master.key`,
//! which seals write-only settings) for safekeeping. The wizard can't finish
//! until the admin confirms they saved it: completion needs the key's
//! fingerprint, which only the key step reveals.

use std::path::Path;

use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::Role;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::{appearance, audit, secrets, settings, site_settings, users};

/// Set when the wizard finished: `{at, by, ai, theme}`.
pub const COMPLETED: &str = "install.wizard";
const TOKEN_FILE: &str = "install.token";
/// Unambiguous characters for the setup code (no 0/O, 1/I/L).
const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";

/// What the wizard sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Fresh,
    Installed,
    /// Data exists that the wizard didn't create.
    Populated {
        users: i64,
        items: i64,
        media: i64,
    },
}

pub async fn status(state: &AppState) -> ApiResult<Status> {
    if settings::get(&state.pool, COMPLETED).await?.is_some() {
        return Ok(Status::Installed);
    }
    let (users, items, media): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM users), (SELECT count(*) FROM routes),
                (SELECT count(*) FROM media)",
    )
    .fetch_one(&state.pool)
    .await?;
    Ok(if users + items + media == 0 {
        Status::Fresh
    } else {
        Status::Populated {
            users,
            items,
            media,
        }
    })
}

fn token_path(state: &AppState) -> std::path::PathBuf {
    state.config.data_root().secrets().join(TOKEN_FILE)
}

/// Length of a setup code: three groups of four, `XXXX-XXXX-XXXX`.
const CODE_LEN: usize = 14;

/// Whether `code` has exactly the generated shape (length, groups, alphabet).
pub fn valid_code_format(code: &str) -> bool {
    code.len() == CODE_LEN
        && code.bytes().enumerate().all(|(i, b)| {
            if i % 5 == 4 {
                b == b'-'
            } else {
                ALPHABET.contains(&b)
            }
        })
}

fn new_code() -> String {
    let mut code = String::with_capacity(CODE_LEN);
    for i in 0..12 {
        if i > 0 && i % 4 == 0 {
            code.push('-');
        }
        code.push(ALPHABET[rand::random_range(0..ALPHABET.len())] as char);
    }
    code
}

/// Creates the setup code at `path` unless one exists, atomically: the code
/// is written to a private temporary file, synced, then hard-linked into
/// place (which fails if the target exists), so a reader never sees a partial
/// file and two racers agree on one code. Returns the code in the file, which
/// may be the other racer's. Fails if the file holds anything but a code.
pub fn ensure_code_file(path: &Path) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind, Write};
    let read = || -> std::io::Result<String> {
        let code = std::fs::read_to_string(path)?.trim().to_string();
        if valid_code_format(&code) {
            Ok(code)
        } else {
            Err(Error::new(
                ErrorKind::InvalidData,
                format!(
                    "{} doesn't hold a valid setup code; delete it and restart cms",
                    path.display()
                ),
            ))
        }
    };
    match std::fs::symlink_metadata(path) {
        Ok(_) => return read(),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{TOKEN_FILE}.{}.{:016x}.tmp",
        std::process::id(),
        rand::random::<u64>()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = (|| {
        let mut f = options.open(&tmp)?;
        f.write_all(new_code().as_bytes())?;
        f.sync_all()
    })();
    let linked = written.and_then(|()| std::fs::hard_link(&tmp, path));
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    read()
}

/// Generates the setup code at startup while the install is still fresh, and
/// logs where to find it (`cms serve` calls this). No request creates it.
pub async fn prepare(state: &AppState) -> anyhow::Result<()> {
    if status(state).await? != Status::Fresh {
        return Ok(());
    }
    let path = token_path(state);
    let code = ensure_code_file(&path)?;
    tracing::warn!(
        file = %path.display(),
        "fresh install: open {}/admin/install and enter the setup code {code} (also in the file)",
        state.config.base()
    );
    Ok(())
}

/// Refuses unless `given` is exactly the code in the file. Fails closed: a
/// missing, empty or malformed file, or an empty or malformed answer, never
/// matches.
fn check_code(state: &AppState, given: Option<&str>) -> ApiResult<()> {
    let wrong = || {
        ApiError::field(
            "code",
            "That setup code isn't right. It's in the server log and in data/secrets/install.token.",
        )
    };
    let given = given.unwrap_or_default().trim().to_ascii_uppercase();
    if !valid_code_format(&given) {
        return Err(wrong());
    }
    let expected = std::fs::read_to_string(token_path(state))
        .map(|c| c.trim().to_string())
        .unwrap_or_default();
    if !valid_code_format(&expected) {
        tracing::error!(
            "the install setup code file is missing or invalid; delete it and restart cms"
        );
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "setup_code_unavailable",
            "This server has no valid setup code. Delete data/secrets/install.token if it exists, then restart cms.",
        ));
    }
    let diff = given
        .bytes()
        .zip(expected.bytes())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b));
    if diff == 0 { Ok(()) } else { Err(wrong()) }
}

fn refuse(status: &Status) -> ApiError {
    match status {
        Status::Fresh => ApiError::internal("not refused"),
        Status::Installed => ApiError::new(
            StatusCode::CONFLICT,
            "already_installed",
            "This site is already set up. Log in instead.",
        ),
        Status::Populated {
            users,
            items,
            media,
        } => ApiError::new(
            StatusCode::CONFLICT,
            "existing_data",
            format!(
                "This site already has data ({users} account(s), {items} address(es), {media} media file(s)), \
                 so the install wizard won't run: it only sets up an empty site and never writes over existing \
                 data. Log in with an existing admin account (or create one with `cms user create`). If you \
                 expected an empty site, check that the right database and data directory are mounted \
                 (docs/ops/persistence.md)."
            ),
        ),
    }
}

/// `GET /install`: where the wizard stands, and what it needs on a fresh install.
pub async fn describe(state: &AppState) -> ApiResult<Value> {
    let status = status(state).await?;
    let base = json!({
        "status": match status {
            Status::Fresh => "fresh",
            Status::Installed => "installed",
            Status::Populated { .. } => "populated",
        },
    });
    if status != Status::Fresh {
        let mut out = base;
        out["message"] = json!(refuse(&status).message);
        return Ok(out);
    }
    let themes: Vec<Value> = appearance::available(state)
        .into_iter()
        .map(|t| json!({ "id": t.id, "name": t.name, "description": t.description, "active": t.active }))
        .collect();
    let mut out = base;
    out["site"] = json!({
        "url": state.config.base(),
        "title": "My Site",
        "timezone": "UTC",
        "locale": "en",
    });
    out["themes"] = json!(themes);
    out["ai_providers"] = json!(["anthropic", "openai", "openai-compatible"]);
    Ok(out)
}

/// `POST /install/key {code}`: the master key for the backup step.
pub async fn key(state: &AppState, code: Option<&str>) -> ApiResult<Value> {
    let status = status(state).await?;
    if status != Status::Fresh {
        return Err(refuse(&status));
    }
    check_code(state, code)?;
    let master = secrets::master_key(&state.config.data_root()).map_err(ApiError::internal)?;
    Ok(json!({
        "key": secrets::export_key(&master),
        "fingerprint": secrets::fingerprint(&master),
        "file": "data/secrets/master.key",
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Completion {
    pub code: Option<String>,
    pub site: SiteStep,
    pub admin: AdminStep,
    pub theme: Option<String>,
    #[serde(default)]
    pub ai: Option<AiStep>,
    pub key_backup: Option<KeyBackup>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteStep {
    pub title: String,
    #[serde(default)]
    pub tagline: String,
    pub timezone: String,
    pub locale: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminStep {
    pub email: String,
    #[serde(default)]
    pub name: String,
    pub password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiStep {
    /// `none`, or the provider the builder will be configured with.
    pub provider: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyBackup {
    pub acknowledged: bool,
    pub fingerprint: String,
}

/// What finishing produced.
pub struct Completed {
    pub user: users::User,
    /// Set when the chosen theme was released.
    pub theme_release: Option<Uuid>,
    /// A problem that didn't stop the install (the theme release failed).
    pub warning: Option<String>,
}

/// `POST /install`: checks every step, then creates the admin and applies the
/// settings. Refuses unless the install is fresh, the code is right and the
/// key backup was acknowledged for the current master key.
pub async fn complete(state: &AppState, c: Completion) -> ApiResult<Completed> {
    let status = status(state).await?;
    if status != Status::Fresh {
        return Err(refuse(&status));
    }
    check_code(state, c.code.as_deref())?;

    // Site.
    let title = c.site.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(ApiError::field(
            "title",
            "Give the site a title (up to 200 characters).",
        ));
    }
    if c.site.tagline.chars().count() > 300 {
        return Err(ApiError::field("tagline", "Use up to 300 characters."));
    }
    if !site_settings::valid_timezone(c.site.timezone.trim()) {
        return Err(ApiError::field(
            "timezone",
            "Choose a time zone like Europe/London or UTC.",
        ));
    }
    if !site_settings::valid_locale(c.site.locale.trim()) {
        return Err(ApiError::field(
            "locale",
            "Use a language tag like en or en-AU.",
        ));
    }
    // Admin.
    if !crate::email::valid_address(c.admin.email.trim()) {
        return Err(ApiError::field("email", "Enter a valid email address."));
    }
    users::check_password(&c.admin.password)?;
    // Theme.
    let theme = c.theme.as_deref().filter(|t| !t.is_empty());
    if let Some(t) = theme
        && !appearance::available(state).iter().any(|a| a.id == t)
    {
        return Err(ApiError::field("theme", "Choose one of the listed themes."));
    }
    // AI provider (optional; the key itself goes in the builder's environment).
    let provider = c.ai.as_ref().map(|a| a.provider.as_str()).unwrap_or("none");
    if !["none", "anthropic", "openai", "openai-compatible"].contains(&provider) {
        return Err(ApiError::field(
            "provider",
            "Choose a provider or skip this step.",
        ));
    }
    // Key backup: required, and for the key that exists now.
    let root = state.config.data_root();
    let acknowledged = c.key_backup.as_ref().is_some_and(|k| k.acknowledged);
    if !acknowledged || !secrets::has_master_key(&root) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "key_backup_required",
            "Save the master key and confirm you have it before finishing. It can't be recovered later.",
        ));
    }
    let master = secrets::master_key(&root).map_err(ApiError::internal)?;
    let given = c
        .key_backup
        .as_ref()
        .map(|k| k.fingerprint.trim())
        .unwrap_or_default();
    if given != secrets::fingerprint(&master) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "key_backup_required",
            "The key you confirmed isn't this site's master key. Go back to the key step.",
        ));
    }

    // Claim the install: only one request can finish it.
    let claimed = sqlx::query(
        "INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT (key) DO NOTHING",
    )
    .bind(COMPLETED)
    .bind(json!({ "at": chrono::Utc::now(), "ai": provider, "theme": theme, "state": "running" }))
    .execute(&state.pool)
    .await?
    .rows_affected();
    if claimed == 0 {
        return Err(refuse(&Status::Installed));
    }
    let user = match users::create(
        &state.pool,
        users::NewUser {
            email: c.admin.email.trim(),
            display_name: c.admin.name.trim(),
            role: Role::Admin,
            password: Some(&c.admin.password),
        },
    )
    .await
    {
        Ok(u) => u,
        Err(e) => {
            // Let the wizard try again.
            let _ = settings::delete(&state.pool, COMPLETED).await;
            return Err(e);
        }
    };
    for (key, value) in [
        (site_settings::TITLE, title),
        (site_settings::TAGLINE, c.site.tagline.trim()),
        (site_settings::TIMEZONE, c.site.timezone.trim()),
        (site_settings::LOCALE, c.site.locale.trim()),
    ] {
        settings::set(&state.pool, key, &json!(value)).await?;
    }
    let mut theme_release = None;
    let mut warning = None;
    if let Some(t) = theme
        && appearance::active_id(state).as_deref() != Some(t)
    {
        match appearance::release_theme(state, user.id, t).await {
            Ok(s) => theme_release = Some(s.release_id),
            Err(e) => {
                warning = Some(format!(
                    "The site is set up, but the {t} theme couldn't be switched on: {}. Try again from Appearance.",
                    e.message
                ));
            }
        }
    }
    settings::set(
        &state.pool,
        COMPLETED,
        &json!({ "at": chrono::Utc::now(), "by": user.id, "ai": provider, "theme": theme,
                 "key_fingerprint": secrets::fingerprint(&master), "state": "done" }),
    )
    .await?;
    let _ = std::fs::remove_file(token_path(state));
    audit::record(
        &state.pool,
        Some(user.id),
        "install.completed",
        None,
        json!({ "ai": provider, "theme": theme, "theme_release": theme_release }),
    )
    .await?;
    Ok(Completed {
        user,
        theme_release,
        warning,
    })
}
