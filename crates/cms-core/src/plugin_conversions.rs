//! WordPress plugin conversions (M8): the intake and the licensing gate
//! (E16c-08, `docs/migration/plugins.md` §4).
//!
//! An admin uploads a plugin zip. Its licence, static inventory and proposed
//! tier are worked out without running it ([`cms_plugconv`]) and kept with
//! it. Nothing else happens until the gate decides:
//!
//! - **source-informed**: only for GPL and GPL-compatible plugins with no
//!   conflicting evidence. The converted module is GPL (2.0-or-later, or
//!   3.0-or-later when the plugin's licence needs it) with attribution.
//! - **spec-only**: the clean-room route (§4.1), open to any plugin; the
//!   output takes the licence the admin picks (Apache-2.0 by default).
//! - **declined**.
//!
//! Converting needs the admin's attestation that they obtained this copy
//! legitimately and may modify it for their own site. A proprietary or
//! unknown licence blocks source-informed conversion (DoD 8.4). Each
//! decision goes to the audit log, and to the `origin` the module carries.
//! Licence-key and update-server code is listed for the record: a
//! conversion never reimplements it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::audit;
use crate::error::{ApiError, ApiResult};

/// Largest plugin zip.
pub const MAX_UPLOAD: usize = 20 * 1024 * 1024;

/// Longest a plugin scan may take.
const SCAN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// What the admin attests to, shown beside the checkbox.
pub const ATTESTATION: &str =
    "I obtained this copy of the plugin legitimately, and I may modify it for my own site.";

/// Output licences a spec-only conversion may take.
pub const SPEC_ONLY_LICENCES: &[&str] =
    &["Apache-2.0", "MIT", "GPL-2.0-or-later", "GPL-3.0-or-later"];

/// A conversion's change request in one of these states no longer converts it.
pub const ENDED: &[&str] = &["failed", "discarded", "rolled_back"];

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Conversion {
    pub id: Uuid,
    pub filename: String,
    pub sha256: String,
    pub name: String,
    pub version: Option<String>,
    pub header: Value,
    pub licence: Value,
    pub inventory: Value,
    pub tier: Value,
    pub decision: Option<String>,
    pub attested_by: Option<Uuid>,
    pub attested_at: Option<DateTime<Utc>>,
    pub origin: Option<Value>,
    pub created_at: DateTime<Utc>,
    /// The change request converting it (E16c-12).
    pub change_request: Option<String>,
    /// Goldens recorded with the oracle: file name → JSON.
    pub goldens: Value,
    /// That change request's status: when it's failed, discarded or rolled
    /// back, converting again starts a new one.
    pub change_request_status: Option<String>,
}

macro_rules! columns {
    () => {
        "id, filename, sha256, name, version, header, licence, inventory, tier, decision, attested_by, attested_at, origin, created_at, change_request, goldens,
         (SELECT c.status FROM change_requests c WHERE c.id = plugin_conversions.change_request) AS change_request_status"
    };
}

/// Inspects and stores an uploaded plugin.
pub async fn upload(
    pool: &PgPool,
    actor: Uuid,
    filename: &str,
    bytes: Vec<u8>,
) -> ApiResult<Conversion> {
    if bytes.len() > MAX_UPLOAD {
        return Err(ApiError::field(
            "plugin",
            format!("The file is larger than {} MB.", MAX_UPLOAD / 1024 / 1024),
        ));
    }
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err(ApiError::field(
            "plugin",
            "Upload the plugin as a .zip file.",
        ));
    }
    // The scan reads untrusted PHP: bounded in time, and a scan that fails
    // in any way (even a panic) is the upload's problem, not the server's.
    let owned = bytes.clone();
    let scan = tokio::task::spawn_blocking(move || cms_plugconv::inspect(&owned));
    let intake = match tokio::time::timeout(SCAN_TIMEOUT, scan).await {
        Ok(Ok(Ok(intake))) => intake,
        Ok(Ok(Err(e))) => {
            return Err(ApiError::field(
                "plugin",
                format!("That isn't a plugin we can read: {e:#}."),
            ));
        }
        Ok(Err(_)) | Err(_) => {
            return Err(ApiError::field(
                "plugin",
                "The plugin couldn't be scanned (it's malformed, or too large to scan in time).",
            ));
        }
    };
    let filename: String = filename
        .chars()
        .filter(|c| c.is_alphanumeric() || " .-_()".contains(*c))
        .take(100)
        .collect();
    let id = Uuid::now_v7();
    let mut tx = pool.begin().await?;
    let row: Conversion = sqlx::query_as(concat!(
        "INSERT INTO plugin_conversions (id, filename, sha256, bytes, name, version, header, licence, inventory, tier, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING ",
        columns!()
    ))
    .bind(id)
    .bind(&filename)
    .bind(hex::encode(Sha256::digest(&bytes)))
    .bind(&bytes)
    .bind(&intake.header.name)
    .bind(&intake.header.version)
    .bind(json!(intake.header))
    .bind(json!(intake.licence))
    .bind(json!(intake.inventory))
    .bind(json!(intake.tier))
    .bind(actor)
    .fetch_one(&mut *tx)
    .await?;
    audit::record(
        &mut *tx,
        Some(actor),
        "plugin.uploaded",
        Some(&format!("plugin-conversion/{id}")),
        json!({ "name": intake.header.name, "version": intake.header.version, "licence": intake.licence.class, "spdx": intake.licence.spdx, "tier": intake.tier.tier }),
    )
    .await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn list(pool: &PgPool) -> sqlx::Result<Vec<Conversion>> {
    sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM plugin_conversions ORDER BY created_at DESC, id DESC LIMIT 100"
    ))
    .fetch_all(pool)
    .await
}

pub async fn find(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Conversion>> {
    sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM plugin_conversions WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// The gate's decision, as submitted.
#[derive(Debug, Clone, Deserialize)]
pub struct Decision {
    /// `source-informed`, `spec-only` or `declined`.
    pub mode: String,
    #[serde(default)]
    pub attest: bool,
    /// Spec-only only: the output licence (default Apache-2.0).
    #[serde(default)]
    pub licence: Option<String>,
}

/// Records the gate's decision. See the module docs for the rules.
pub async fn decide(pool: &PgPool, actor: Uuid, id: Uuid, d: &Decision) -> ApiResult<Conversion> {
    let c = find(pool, id).await?.ok_or_else(ApiError::not_found)?;
    let licence: cms_plugconv::licence::Licence =
        serde_json::from_value(c.licence.clone()).map_err(ApiError::internal)?;
    let class = c.licence["class"].as_str().unwrap_or("unknown").to_string();
    let slug = c.header["text_domain"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| crate::slug::slugify(&c.name).unwrap_or_else(|| "plugin".into()));
    let source = format!("{slug}@{}", c.version.as_deref().unwrap_or("unknown"));
    let origin = match d.mode.as_str() {
        "declined" => None,
        "source-informed" | "spec-only" if !d.attest => {
            return Err(ApiError::field(
                "attest",
                "Confirm you may modify this plugin before converting it.",
            ));
        }
        "source-informed" if !licence.source_informed_allowed() => {
            let why = if licence.conflict {
                "its licence evidence conflicts (a GPL notice beside proprietary terms)".to_string()
            } else {
                match licence.class {
                    cms_plugconv::licence::Class::Proprietary => {
                        "its licence is proprietary".to_string()
                    }
                    _ => "nothing in it says it's GPL or compatible".to_string(),
                }
            };
            return Err(ApiError::new(
                axum::http::StatusCode::FORBIDDEN,
                "licence_blocks_source",
                format!(
                    "Source-informed conversion is blocked: {why}. Choose spec-only (a clean-room rewrite from its behaviour) or decline."
                ),
            ));
        }
        "source-informed" => {
            let out = licence
                .output
                .clone()
                .unwrap_or_else(|| "GPL-2.0-or-later".into());
            Some(json!({
                "kind": "wp-conversion", "source": source, "mode": "source-informed", "licence": out,
                "attribution": format!("Based on {} by its authors ({})", c.name, licence.spdx.as_deref().unwrap_or("GPL")),
            }))
        }
        "spec-only" => {
            let out = d.licence.clone().unwrap_or_else(|| "Apache-2.0".into());
            if !SPEC_ONLY_LICENCES.contains(&out.as_str()) {
                return Err(ApiError::field(
                    "licence",
                    format!("Choose one of: {}.", SPEC_ONLY_LICENCES.join(", ")),
                ));
            }
            Some(
                json!({ "kind": "wp-conversion", "source": source, "mode": "spec-only", "licence": out }),
            )
        }
        _ => {
            return Err(ApiError::field(
                "mode",
                "Choose source-informed, spec-only or declined.",
            ));
        }
    };
    let mut tx = pool.begin().await?;
    let row: Conversion = sqlx::query_as(concat!(
        "UPDATE plugin_conversions SET decision = $2, attested_by = $3, attested_at = $4, origin = $5, updated_at = now()
          WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(id)
    .bind(&d.mode)
    .bind(d.attest.then_some(actor))
    .bind(d.attest.then(Utc::now))
    .bind(&origin)
    .fetch_one(&mut *tx)
    .await?;
    audit::record(
        &mut *tx,
        Some(actor),
        "plugin.licence_decision",
        Some(&format!("plugin-conversion/{id}")),
        json!({
            "mode": d.mode, "attested": d.attest, "attestation": d.attest.then_some(ATTESTATION),
            "licence": class, "spdx": licence.spdx, "conflict": licence.conflict, "origin": origin,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Most golden files a conversion may carry, and their total size.
pub const MAX_GOLDENS: usize = 100;
pub const MAX_GOLDENS_BYTES: usize = 2 * 1024 * 1024;

/// Attaches the goldens recorded for the plugin with the oracle
/// (`tools/oracle`, normalised): `{"<id>.json": golden, "setup.json": …,
/// "waivers.json": …}`. The builder writes them into the new module's
/// `tests/goldens/`. Replaces any attached before.
pub async fn set_goldens(
    pool: &PgPool,
    actor: Uuid,
    id: Uuid,
    files: &serde_json::Map<String, Value>,
) -> ApiResult<Conversion> {
    if files.len() > MAX_GOLDENS {
        return Err(ApiError::field(
            "goldens",
            format!("At most {MAX_GOLDENS} files."),
        ));
    }
    if Value::Object(files.clone()).to_string().len() > MAX_GOLDENS_BYTES {
        return Err(ApiError::field(
            "goldens",
            "The goldens are larger than 2 MB.",
        ));
    }
    for (name, v) in files {
        let ok = name.len() <= 80
            && name.ends_with(".json")
            && name
                .trim_end_matches(".json")
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !name.starts_with('-');
        if !ok {
            return Err(ApiError::field(
                "goldens",
                format!(
                    "“{name}” isn't a golden's file name (lowercase, digits and dashes, .json)."
                ),
            ));
        }
        if !v.is_object() {
            return Err(ApiError::field(
                "goldens",
                format!("{name} isn't a JSON object."),
            ));
        }
    }
    let mut tx = pool.begin().await?;
    let row: Option<Conversion> = sqlx::query_as(concat!(
        "UPDATE plugin_conversions SET goldens = $2, updated_at = now() WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(id)
    .bind(Value::Object(files.clone()))
    .fetch_optional(&mut *tx)
    .await?;
    let row = row.ok_or_else(ApiError::not_found)?;
    audit::record(
        &mut *tx,
        Some(actor),
        "plugin.goldens",
        Some(&format!("plugin-conversion/{id}")),
        json!({ "files": files.len() }),
    )
    .await?;
    tx.commit().await?;
    Ok(row)
}

fn names(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["name"].as_str())
        .filter(|n| !n.starts_with("(computed)"))
        .map(str::to_string)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The agent's brief for converting `c` (E16c-12, `docs/migration/plugins.md`
/// §1). Source-informed: what the static scan found, and the plugin's code
/// through the `plugin_source` tool. Spec-only (§4.1): only what's public
/// and the names other data and links depend on (interoperability), never
/// anything read from the code beyond them; the code isn't reachable.
pub fn brief(c: &Conversion) -> String {
    let inv = &c.inventory;
    let mode = c.decision.as_deref().unwrap_or("spec-only");
    let licence = c
        .origin
        .as_ref()
        .and_then(|o| o["licence"].as_str())
        .unwrap_or("GPL-2.0-or-later");
    let goldens = c.goldens.as_object().map_or(0, |g| {
        g.keys()
            .filter(|k| !matches!(k.as_str(), "setup.json" | "waivers.json"))
            .count()
    });
    let list = |label: &str, items: Vec<String>| {
        if items.is_empty() {
            String::new()
        } else {
            format!("- {label}: {}\n", items.join(", "))
        }
    };
    let mut out = format!(
        "Convert the WordPress plugin “{}” {} into a module of this site.\n\n",
        c.name,
        c.version.as_deref().unwrap_or("")
    );
    if let Some(d) = c.header["description"].as_str() {
        out.push_str(&format!("What it says it does: {d}\n\n"));
    }
    if mode == "source-informed" {
        out.push_str(&format!(
            "Mode: source-informed. Its licence allows it: the module is {licence}, with attribution to the plugin's authors; the builder writes the module's licence and origin. Read the plugin's files with plugin_source.\n\n"
        ));
        out.push_str(&format!(
            "What a static scan of its code found (tier {}: {}):\n",
            c.tier["tier"].as_str().unwrap_or("?"),
            c.tier["reasons"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("; ")
        ));
        let hooks: Vec<String> = inv["hooks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| match h["class"]["class"].as_str() {
                Some("mapped") => format!(
                    "{} → {}",
                    h["name"].as_str().unwrap_or("?"),
                    h["class"]["native"].as_str().unwrap_or("?")
                ),
                Some("own") => format!("{} (its own)", h["name"].as_str().unwrap_or("?")),
                _ => format!(
                    "{} (no faithful counterpart: report it)",
                    h["name"].as_str().unwrap_or("?")
                ),
            })
            .collect();
        out.push_str(&list("Hooks", hooks));
        for (label, key) in [
            ("Shortcodes", "shortcodes"),
            ("Blocks", "blocks"),
            ("Post types", "post_types"),
            ("Taxonomies", "taxonomies"),
            ("Options", "options"),
            ("Tables", "tables"),
            ("REST routes", "rest_routes"),
            ("Cron", "cron"),
            ("Remote hosts", "remote"),
            ("Admin pages", "admin_pages"),
        ] {
            out.push_str(&list(label, names(&inv[key])));
        }
    } else {
        out.push_str(&format!(
            "Mode: spec-only (clean room). You don't see the plugin's code, and nothing read from it: work from what it says it does and its recorded behaviour (the goldens). The module is {licence}.\n\n"
        ));
        out.push_str("Names other data and links depend on, which the module may match:\n");
        for (label, key) in [
            ("Shortcodes", "shortcodes"),
            ("Post types", "post_types"),
            ("Taxonomies", "taxonomies"),
            ("Options", "options"),
            ("Tables", "tables"),
            ("REST routes", "rest_routes"),
        ] {
            out.push_str(&list(label, names(&inv[key])));
        }
    }
    let never = names(&inv["licence_code"]);
    if !never.is_empty() || c.header["update_uri"].is_string() {
        out.push_str("\nNever reimplement licence checks, update servers or paid-service access (the plugin has licence or update code).\n");
    }
    out.push_str(&format!(
        "\nGoldens: {goldens} recorded from WordPress{}. Plan one new module with only the capabilities its behaviour needs; list what can't be converted.",
        if goldens > 0 { "; the builder adds them to the module's tests/goldens, and the module must pass them (the goldens step)" } else { "" }
    ));
    out
}

/// Opens the change request converting `id` (after a source-informed or
/// spec-only decision), or returns the one already open.
pub async fn convert(
    state: &crate::AppState,
    user: &crate::auth::AuthUser,
    id: Uuid,
) -> ApiResult<String> {
    let c = find(&state.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    match c.decision.as_deref() {
        Some("source-informed" | "spec-only") => {}
        Some(_) => return Err(ApiError::conflict("declined", "This plugin was declined.")),
        None => {
            return Err(ApiError::conflict(
                "undecided",
                "Decide how it may be converted first.",
            ));
        }
    }
    if let Some(cr) = &c.change_request {
        let status: Option<String> =
            sqlx::query_scalar("SELECT status FROM change_requests WHERE id = $1")
                .bind(cr)
                .fetch_optional(&state.pool)
                .await?;
        if status.is_some_and(|s| !ENDED.contains(&s.as_str())) {
            return Ok(cr.clone());
        }
    }
    let title = format!("Convert the WordPress plugin {}", c.name);
    let cr = crate::agent::create_conversion(state, user, &title, &brief(&c)).await?;
    sqlx::query(
        "UPDATE plugin_conversions SET change_request = $2, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&cr.id)
    .execute(&state.pool)
    .await?;
    audit::record(
        &state.pool,
        Some(user.id),
        "plugin.convert",
        Some(&format!("plugin-conversion/{id}")),
        json!({ "change_request": cr.id, "mode": c.decision }),
    )
    .await?;
    Ok(cr.id)
}
