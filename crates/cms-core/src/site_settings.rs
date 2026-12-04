//! Site settings and module settings (E07-08), plus permalink settings
//! (the part of E04-10 that was left).
//!
//! Site settings live in the `settings` table: `site.title`, `site.tagline`,
//! `site.timezone`, `site.locale`, `auth.registration` and `permalinks`
//! (type id → public route pattern). The site address is configuration
//! (`CMS_BASE_URL`); moving it is the domain change flow (E04-13).
//!
//! Module settings come from each manifest's `[settings]` table, e.g.
//! `reminder_hours = { type = "int", default = 24, min = 1, label = "…" }`, and
//! are stored as `module.<id>.<key>`. Types: `text`, `textarea`, `int`,
//! `bool`, `select` (`options`), `url`, `email` and `secret`. A secret is
//! write-only: it's sealed with the master key ([`crate::secrets::seal`]) and
//! the API only ever says whether it is set. Modules don't read secrets
//! through `settings.get` (they'll use them through capabilities, e.g. HTTP
//! egress); only core does.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::accounts::REGISTRATION_SETTING;
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::extension::Manifest;
use crate::state::AppState;
use crate::{audit, secrets, settings};

pub const TITLE: &str = "site.title";
pub const TAGLINE: &str = "site.tagline";
pub const TIMEZONE: &str = "site.timezone";
pub const LOCALE: &str = "site.locale";
pub const PERMALINKS: &str = "permalinks";
/// A page shown at `/` instead of the latest posts (WordPress's static front page).
pub const FRONT_PAGE: &str = "site.front_page";
/// The page whose address shows the latest posts when there's a front page.
pub const POSTS_PAGE: &str = "site.posts_page";

/// What every public page needs from the settings: the title and tagline,
/// and the front page and posts page when set.
#[derive(Debug, Clone, Default)]
pub struct Identity {
    pub title: String,
    pub tagline: String,
    pub front_page: Option<uuid::Uuid>,
    pub posts_page: Option<uuid::Uuid>,
    /// [`SEO_TEMPLATES`], or null.
    pub seo_templates: Value,
}

/// [`Identity`]: one statement, kept in the query tier (a settings write
/// invalidates everything, migration 0014).
pub async fn identity(state: &AppState) -> ApiResult<Identity> {
    let v = crate::cache::memo(state, "core:site-identity:3", || async {
        let found = settings::get_many(
            &state.pool,
            &[TITLE, TAGLINE, FRONT_PAGE, POSTS_PAGE, SEO_TEMPLATES],
        )
        .await?;
        Ok(json!(found))
    })
    .await?;
    let text = |key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
    let id = |key: &str| text(key).and_then(|s| s.parse().ok());
    Ok(Identity {
        title: text(TITLE).unwrap_or_else(|| "My Site".into()),
        tagline: text(TAGLINE).unwrap_or_default(),
        front_page: id(FRONT_PAGE),
        posts_page: id(POSTS_PAGE),
        seo_templates: v.get(SEO_TEMPLATES).cloned().unwrap_or(Value::Null),
    })
}

/// The setting holding title and description templates per type (from a
/// WordPress SEO plugin, E16c-04): `{separator, types: {type id: {title,
/// description}}}`, minijinja over `object`, `site` and `seo.separator`.
pub const SEO_TEMPLATES: &str = "seo.templates";

/// Ready-made patterns offered for dated content (WordPress's choices).
pub const PERMALINK_PRESETS: &[(&str, &str)] = &[
    ("/{yyyy}/{mm}/{slug}", "Month and name"),
    ("/{yyyy}/{mm}/{dd}/{slug}", "Day and name"),
    ("/{yyyy}/{slug}", "Year and name"),
    ("/{slug}", "Post name"),
];

/// Loads the permalink setting into `state` (call once at startup).
pub async fn load_permalinks(state: &AppState) -> sqlx::Result<()> {
    let links: BTreeMap<String, String> = settings::get(&state.pool, PERMALINKS)
        .await?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    state.set_permalinks(links);
    Ok(())
}

#[derive(Debug, Serialize)]
struct Permalink {
    #[serde(rename = "type")]
    type_id: String,
    label: String,
    pattern: String,
    /// The schema's own pattern.
    default: String,
    /// Hierarchical types keep `/{path}`.
    editable: bool,
}

/// `GET /settings`: the site settings and the form for each module.
pub async fn describe(state: &AppState) -> ApiResult<Value> {
    let pool = &state.pool;
    let get_str = |key: &'static str, default: &'static str| async move {
        settings::get_str(pool, key, default).await
    };
    let schema_types = state.active().types.clone();
    let live = state.types();
    let mut permalinks = Vec::new();
    for ty in schema_types.content_types() {
        let Some(default) = ty.routes.get("public") else {
            continue;
        };
        let pattern = live
            .content(&ty.id)
            .and_then(|t| t.routes.get("public"))
            .cloned()
            .unwrap_or_else(|| default.clone());
        permalinks.push(Permalink {
            type_id: ty.id.clone(),
            label: ty.label.many.clone(),
            editable: !default.contains("{path}"),
            pattern,
            default: default.clone(),
        });
    }
    let mut modules = Vec::new();
    for m in &state.registry().manifests {
        if !m.settings.is_empty() {
            modules.push(module_form(state, m).await?);
        }
    }
    Ok(json!({
        "site": {
            "title": get_str(TITLE, "My Site").await?,
            "tagline": get_str(TAGLINE, "").await?,
            "url": state.config.base(),
            "timezone": get_str(TIMEZONE, "UTC").await?,
            "locale": get_str(LOCALE, "en").await?,
            "registration": crate::accounts::registration_enabled(pool).await?,
            "front_page": settings::get(pool, FRONT_PAGE).await?.filter(|v| !v.is_null()),
            "posts_page": settings::get(pool, POSTS_PAGE).await?.filter(|v| !v.is_null()),
            "previous_hosts": crate::domain::previous_hosts(pool).await.unwrap_or_default(),
        },
        "permalinks": permalinks,
        "permalink_presets": PERMALINK_PRESETS
            .iter()
            .map(|(p, l)| json!({ "pattern": p, "label": l }))
            .collect::<Vec<_>>(),
        "modules": modules,
    }))
}

fn text_field(
    body: &Map<String, Value>,
    key: &str,
    max: usize,
    required: bool,
) -> ApiResult<Option<String>> {
    match body.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => {
            let s = s.trim();
            if required && s.is_empty() {
                return Err(ApiError::field(key, "This can't be empty."));
            }
            if s.chars().count() > max || s.chars().any(char::is_control) {
                return Err(ApiError::field(
                    key,
                    format!("Use up to {max} characters, on one line."),
                ));
            }
            Ok(Some(s.to_string()))
        }
        Some(_) => Err(ApiError::field(key, "Expected text.")),
    }
}

/// `Area/City` style IANA names, or `UTC`. [I] Checked by shape, not against
/// the tz database (core has none); the admin offers the browser's list.
pub fn valid_timezone(tz: &str) -> bool {
    tz == "UTC"
        || (tz.len() <= 64
            && tz.contains('/')
            && tz.split('/').all(|part| {
                !part.is_empty()
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "_-+".contains(c))
                    && part.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            }))
}

/// A BCP 47 tag of the common shapes: `en`, `en-AU`, `zh-Hant`, `es-419`.
pub fn valid_locale(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let Some(lang) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&lang.len()) || !lang.chars().all(|c| c.is_ascii_lowercase()) {
        return false;
    }
    parts.all(|p| {
        (p.len() == 2 && p.chars().all(|c| c.is_ascii_uppercase()))
            || (p.len() == 3 && p.chars().all(|c| c.is_ascii_digit()))
            || (p.len() == 4
                && p.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && p.chars().skip(1).all(|c| c.is_ascii_lowercase()))
    })
}

/// A permalink pattern: starts with `/`, uses only `{yyyy}`, `{mm}`, `{dd}`
/// and `{slug}` (which it must contain), and plain lowercase segments.
pub fn valid_permalink(pattern: &str) -> Result<(), String> {
    if !pattern.starts_with('/') || pattern.len() > 100 {
        return Err("Start with / and keep it under 100 characters.".into());
    }
    if !pattern.contains("{slug}") {
        return Err("Include {slug} so every item has its own address.".into());
    }
    for segment in pattern[1..].split('/') {
        let mut rest = segment;
        while let Some(start) = rest.find('{') {
            let literal = &rest[..start];
            check_literal(literal)?;
            let end = rest[start..].find('}').ok_or("Close every { with }.")?;
            let name = &rest[start + 1..start + end];
            if !["yyyy", "mm", "dd", "slug"].contains(&name) {
                return Err(format!(
                    "{{{name}}} isn't available: use {{yyyy}}, {{mm}}, {{dd}} and {{slug}}."
                ));
            }
            rest = &rest[start + end + 1..];
        }
        check_literal(rest)?;
        if segment.is_empty() {
            return Err("Remove the empty segment (//).".into());
        }
    }
    Ok(())
}

fn check_literal(s: &str) -> Result<(), String> {
    if s.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        Ok(())
    } else {
        Err(format!(
            "“{s}”: use lowercase letters, digits, - and _ between placeholders."
        ))
    }
}

/// `PATCH /settings {site: {...}, permalinks: {type: pattern | null}}`.
pub async fn update(
    state: &AppState,
    user: &AuthUser,
    body: &Map<String, Value>,
) -> ApiResult<Value> {
    let empty = Map::new();
    let site = match body.get("site") {
        None => &empty,
        Some(Value::Object(m)) => m,
        Some(_) => return Err(ApiError::bad_request("`site` must be an object.")),
    };
    if let Some(k) = site.keys().find(|k| {
        ![
            "title",
            "tagline",
            "timezone",
            "locale",
            "registration",
            "front_page",
            "posts_page",
        ]
        .contains(&k.as_str())
    }) {
        return Err(ApiError::field(
            k,
            "This setting can't be changed here (the site address is changed with the domain change flow).",
        ));
    }
    // Validate everything before writing anything.
    let title = text_field(site, "title", 200, true)?;
    let tagline = text_field(site, "tagline", 300, false)?;
    let timezone = text_field(site, "timezone", 64, true)?;
    if let Some(tz) = &timezone
        && !valid_timezone(tz)
    {
        return Err(ApiError::field(
            "timezone",
            "Choose a time zone like Europe/London or UTC.",
        ));
    }
    let locale = text_field(site, "locale", 20, true)?;
    if let Some(l) = &locale
        && !valid_locale(l)
    {
        return Err(ApiError::field(
            "locale",
            "Use a language tag like en or en-AU.",
        ));
    }
    // A page id, or null to show the latest posts at `/`.
    let mut reading = Vec::new();
    for (key, setting) in [("front_page", FRONT_PAGE), ("posts_page", POSTS_PAGE)] {
        match site.get(key) {
            None => {}
            Some(Value::Null) => reading.push((setting, Value::Null)),
            Some(Value::String(s)) => {
                let id: uuid::Uuid = s
                    .parse()
                    .map_err(|_| ApiError::field(key, "Choose a page."))?;
                let exists: bool =
                    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM obj_core_page WHERE id = $1)")
                        .bind(id)
                        .fetch_one(&state.pool)
                        .await?;
                if !exists {
                    return Err(ApiError::field(key, "There is no such page."));
                }
                reading.push((setting, json!(id)));
            }
            Some(_) => return Err(ApiError::field(key, "Choose a page.")),
        }
    }
    if let [(_, Value::String(a)), (_, Value::String(b))] = reading.as_slice()
        && a == b
    {
        return Err(ApiError::field(
            "posts_page",
            "The posts page can't also be the front page.",
        ));
    }
    let registration = match site.get("registration") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(ApiError::field("registration", "Expected true or false.")),
    };
    let mut links = (*state.permalinks()).clone();
    let mut changed_types = Vec::new();
    match body.get("permalinks") {
        None => {}
        Some(Value::Object(m)) => {
            let schema_types = state.active().types.clone();
            for (type_id, v) in m {
                let ty = schema_types.content(type_id).ok_or_else(|| {
                    ApiError::field("permalinks", format!("Unknown type {type_id}."))
                })?;
                let default = ty.routes.get("public").ok_or_else(|| {
                    ApiError::field("permalinks", format!("{type_id} has no public address."))
                })?;
                if default.contains("{path}") {
                    return Err(ApiError::field(
                        "permalinks",
                        format!("{} keep their parent-based addresses.", ty.label.many),
                    ));
                }
                let next = match v {
                    Value::Null => None,
                    Value::String(p) => {
                        valid_permalink(p).map_err(|e| ApiError::field("permalinks", e))?;
                        (p != default).then(|| p.clone())
                    }
                    _ => return Err(ApiError::field("permalinks", "Expected a pattern or null.")),
                };
                if links.get(type_id) != next.as_ref() {
                    match next {
                        Some(p) => links.insert(type_id.clone(), p),
                        None => links.remove(type_id),
                    };
                    changed_types.push(type_id.clone());
                }
            }
        }
        Some(_) => return Err(ApiError::bad_request("`permalinks` must be an object.")),
    }

    // Re-route items first: if two would collide, nothing changes.
    let mut rerouted = 0;
    if !changed_types.is_empty() {
        let patched = state.active().types.with_routes(&links);
        for type_id in &changed_types {
            let ty = patched.content(type_id).ok_or_else(ApiError::not_found)?;
            rerouted += crate::objects::permalinks::reroute_all(state, ty).await?;
        }
        settings::set(&state.pool, PERMALINKS, &json!(links)).await?;
        state.set_permalinks(links.clone());
    }
    let pool = &state.pool;
    for (key, value) in [
        (TITLE, title),
        (TAGLINE, tagline),
        (TIMEZONE, timezone),
        (LOCALE, locale),
    ] {
        if let Some(v) = value {
            settings::set(pool, key, &json!(v)).await?;
        }
    }
    if let Some(r) = registration {
        settings::set(pool, REGISTRATION_SETTING, &json!(r)).await?;
    }
    for (key, value) in reading {
        settings::set(pool, key, &value).await?;
    }
    let mut changed: Vec<&str> = site.keys().map(String::as_str).collect();
    if !changed_types.is_empty() {
        changed.push("permalinks");
    }
    audit::record(
        pool,
        Some(user.id),
        "settings.updated",
        None,
        json!({ "changed": changed, "permalinks": links, "rerouted": rerouted }),
    )
    .await?;
    let mut out = describe(state).await?;
    out["rerouted"] = json!(rerouted);
    Ok(out)
}

/// One module's settings as a form: field definitions and current values
/// (secrets only as `set`).
pub async fn module_form(state: &AppState, m: &Manifest) -> ApiResult<Value> {
    let mut fields = Vec::new();
    for (key, def) in &m.settings {
        let def = def.as_table().cloned().unwrap_or_default();
        let kind = def.get("type").and_then(|v| v.as_str()).unwrap_or("text");
        let stored = settings::get(&state.pool, &format!("module.{}.{key}", m.id)).await?;
        let mut field = json!({
            "key": key,
            "type": kind,
            "label": def.get("label").and_then(|v| v.as_str()).unwrap_or(key),
            "help": def.get("help").and_then(|v| v.as_str()),
            "min": def.get("min").and_then(|v| v.as_integer()),
            "max": def.get("max").and_then(|v| v.as_integer()),
            "options": def.get("options").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|o| o.as_str()).collect::<Vec<_>>()),
            "supported": FIELD_TYPES.contains(&kind),
        });
        if kind == "secret" {
            field["set"] = json!(stored.is_some());
        } else {
            let default = def
                .get("default")
                .and_then(|d| serde_json::to_value(d).ok())
                .unwrap_or(Value::Null);
            field["default"] = default.clone();
            field["value"] = stored.unwrap_or(default);
        }
        fields.push(field);
    }
    Ok(json!({
        "id": m.id,
        "description": m.description,
        "fields": fields,
    }))
}

const FIELD_TYPES: &[&str] = &[
    "text", "textarea", "int", "bool", "select", "url", "email", "secret",
];

/// `PUT /settings/modules/{id} {key: value}`: validates against the manifest.
/// For a secret, a string sets it and `null` clears it; for anything else
/// `null` goes back to the default.
pub async fn update_module(
    state: &AppState,
    user: &AuthUser,
    module: &str,
    body: &Map<String, Value>,
) -> ApiResult<Value> {
    let registry = state.registry();
    let m = registry
        .manifests
        .iter()
        .find(|m| m.id == module)
        .ok_or_else(ApiError::not_found)?;
    let mut writes: Vec<(String, Option<Value>)> = Vec::new();
    for (key, value) in body {
        let def = m
            .settings
            .get(key)
            .and_then(|d| d.as_table())
            .ok_or_else(|| ApiError::field(key, "This module has no such setting."))?;
        let kind = def.get("type").and_then(|v| v.as_str()).unwrap_or("text");
        let storage = format!("module.{}.{key}", m.id);
        let bad = |msg: &str| ApiError::field(key, msg.to_string());
        let stored = match (kind, value) {
            (_, Value::Null) => None,
            ("secret", Value::String(s)) => {
                if s.is_empty() || s.len() > 4096 {
                    return Err(bad("Enter the secret (up to 4096 characters)."));
                }
                let master =
                    secrets::master_key(&state.config.data_root()).map_err(ApiError::internal)?;
                Some(json!({ "sealed": secrets::seal(&master, &storage, s.as_bytes()) }))
            }
            ("int", Value::Number(n)) => {
                let n = n.as_i64().ok_or_else(|| bad("Expected a whole number."))?;
                let min = def.get("min").and_then(|v| v.as_integer());
                let max = def.get("max").and_then(|v| v.as_integer());
                if min.is_some_and(|x| n < x) || max.is_some_and(|x| n > x) {
                    return Err(bad("That number is out of range."));
                }
                Some(json!(n))
            }
            ("bool", Value::Bool(b)) => Some(json!(b)),
            ("select", Value::String(s)) => {
                let ok = def
                    .get("options")
                    .and_then(|v| v.as_array())
                    .is_some_and(|o| o.iter().any(|x| x.as_str() == Some(s)));
                if !ok {
                    return Err(bad("Choose one of the options."));
                }
                Some(json!(s))
            }
            ("url", Value::String(s)) => {
                let lower = s.to_ascii_lowercase();
                if !(lower.starts_with("https://") || lower.starts_with("http://"))
                    || s.len() > 2000
                {
                    return Err(bad("Enter an http(s) address."));
                }
                Some(json!(s))
            }
            ("email", Value::String(s)) => {
                if !s.contains('@') || s.len() > 254 || s.chars().any(char::is_whitespace) {
                    return Err(bad("Enter an email address."));
                }
                Some(json!(s))
            }
            ("text" | "textarea", Value::String(s)) => {
                let max = def
                    .get("max")
                    .and_then(|v| v.as_integer())
                    .and_then(|m| usize::try_from(m).ok())
                    .unwrap_or(2000);
                if s.chars().count() > max {
                    return Err(bad(&format!("Use up to {max} characters.")));
                }
                Some(json!(s))
            }
            _ => return Err(bad("That value doesn't fit this setting.")),
        };
        writes.push((storage, stored));
    }
    for (key, value) in &writes {
        match value {
            Some(v) => settings::set(&state.pool, key, v).await?,
            None => settings::delete(&state.pool, key).await?,
        }
    }
    // Secrets are named in the audit log, never their values.
    let keys: Vec<&String> = body.keys().collect();
    audit::record(
        &state.pool,
        Some(user.id),
        "settings.module_updated",
        Some(&m.id),
        json!({ "keys": keys }),
    )
    .await?;
    module_form(state, m).await
}

/// Core's read of a module secret (for capabilities such as HTTP egress).
pub async fn module_secret(state: &AppState, module: &str, key: &str) -> ApiResult<Option<String>> {
    let storage = format!("module.{module}.{key}");
    let Some(v) = settings::get(&state.pool, &storage).await? else {
        return Ok(None);
    };
    let sealed = v
        .get("sealed")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::internal("a secret setting isn't sealed"))?;
    let master = secrets::master_key(&state.config.data_root()).map_err(ApiError::internal)?;
    let plain = secrets::open(&master, &storage, sealed).map_err(ApiError::internal)?;
    String::from_utf8(plain)
        .map(Some)
        .map_err(ApiError::internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_timezones_locales_and_patterns() {
        for tz in [
            "UTC",
            "Europe/London",
            "America/Argentina/Buenos_Aires",
            "Etc/GMT+10",
        ] {
            assert!(valid_timezone(tz), "{tz}");
        }
        for tz in ["", "London", "Europe//London", "Europe/<x>", "../etc"] {
            assert!(!valid_timezone(tz), "{tz}");
        }
        for l in ["en", "en-AU", "zh-Hant", "es-419", "fil"] {
            assert!(valid_locale(l), "{l}");
        }
        for l in ["EN", "english", "en_AU", "en-au", ""] {
            assert!(!valid_locale(l), "{l}");
        }
        for p in [
            "/{yyyy}/{mm}/{slug}",
            "/{slug}",
            "/blog/{slug}",
            "/news-{yyyy}/{slug}",
        ] {
            assert!(valid_permalink(p).is_ok(), "{p}");
        }
        for p in [
            "{slug}",
            "/{yyyy}/{mm}",
            "/{path}",
            "/{title}/{slug}",
            "/Blog/{slug}",
            "//{slug}",
            "/{slug",
        ] {
            assert!(valid_permalink(p).is_err(), "{p}");
        }
    }
}
