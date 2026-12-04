//! Writes what the T0 importers found that isn't an item's field (E16c):
//! redirect rules, forms and their stored messages, and the SEO title
//! templates. Runs after the content import, and again on a re-run without
//! duplicating anything: forms are found by their origin (`cf7:<id>`),
//! messages by theirs (`flamingo:<id>`), and an existing redirect rule for
//! the same address is left as it is.

use std::collections::BTreeMap;

use chrono::{NaiveDateTime, TimeZone, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use super::Found;
use crate::error::ApiResult;
use crate::forms;
use crate::redirects::{self, RuleInput};
use crate::settings;
use crate::state::AppState;

/// What [`apply`] did: counts, and what it couldn't write and why.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Applied {
    pub counts: BTreeMap<&'static str, u64>,
    pub problems: Vec<(String, String)>,
}

impl Applied {
    fn bump(&mut self, k: &'static str) {
        *self.counts.entry(k).or_default() += 1;
    }
}

/// The forms and their messages: before the content, whose CF7 shortcodes
/// become form sections naming them. Returns each CF7 form id's slug here.
pub async fn forms(
    state: &AppState,
    found: &Found,
    out: &mut Applied,
) -> ApiResult<BTreeMap<u64, String>> {
    forms_and_messages(state, found, out).await
}

/// Redirect rules and the SEO templates: after the content. `types` is the
/// plan's WordPress post type → object type, which the templates are keyed
/// by here (a post type that isn't imported keeps none).
pub async fn apply(
    state: &AppState,
    found: &Found,
    actor: Option<Uuid>,
    types: &BTreeMap<String, String>,
) -> ApiResult<Applied> {
    let mut out = Applied::default();
    redirect_rules(state, found, actor, &mut out).await?;
    if !found.seo.settings.is_null() {
        let mut templates = found.seo.settings.clone();
        let by_type: serde_json::Map<String, Value> = found.seo.settings["types"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(wp, t)| Some((types.get(wp)?.clone(), t.clone())))
            .collect();
        templates["types"] = Value::Object(by_type);
        settings::set(&state.pool, crate::site_settings::SEO_TEMPLATES, &templates).await?;
        out.bump("seo_templates");
    }
    Ok(out)
}

async fn redirect_rules(
    state: &AppState,
    found: &Found,
    actor: Option<Uuid>,
    out: &mut Applied,
) -> ApiResult<()> {
    for r in &found.redirects {
        let input = RuleInput {
            source: r.source.clone(),
            match_kind: r.match_kind.clone(),
            target: r.target.clone(),
            status_code: r.status_code,
            note: r.note.clone(),
        };
        let mut tx = state.pool.begin().await?;
        match redirects::save(&mut tx, None, &input, actor, state.config.base()).await {
            Ok(_) => {
                tx.commit().await?;
                out.bump("redirect_rules");
            }
            Err(e) if e.code == "redirect_exists" => out.bump("redirect_rules_unchanged"),
            Err(e) => out
                .problems
                .push((format!("redirect {}", r.source), e.message)),
        }
    }
    Ok(())
}

/// Creates or updates each form, then stores its messages.
async fn forms_and_messages(
    state: &AppState,
    found: &Found,
    out: &mut Applied,
) -> ApiResult<BTreeMap<u64, String>> {
    let mut slugs = BTreeMap::new();
    let mut by_slug = BTreeMap::new();
    for f in &found.forms {
        let mut input = match f.input() {
            Ok(i) => i,
            Err(e) => {
                out.problems.push((format!("form {}", f.title), e));
                continue;
            }
        };
        let origin = input.origin.clone();
        let existing: Option<Uuid> = sqlx::query_scalar("SELECT id FROM forms WHERE origin = $1")
            .bind(&origin)
            .fetch_optional(&state.pool)
            .await?;
        if existing.is_none() {
            // Another form may have the slug: take the next free one.
            let base = input.slug.clone();
            let mut n = 2;
            while forms::find_by_slug(&state.pool, &input.slug)
                .await?
                .is_some()
            {
                input.slug = format!("{base}-{n}");
                n += 1;
            }
        } else if let Some(id) = existing
            && let Some(current) = forms::find(&state.pool, id).await?
        {
            // A re-run keeps the slug (pages name it) and any edits made
            // since: only a form still as imported is replaced.
            input.slug = current.slug.clone();
        }
        let mut tx = state.pool.begin().await?;
        match forms::save(&mut tx, existing, &input).await {
            Ok(saved) => {
                tx.commit().await?;
                out.bump(if existing.is_some() {
                    "forms_updated"
                } else {
                    "forms"
                });
                slugs.insert(f.wp_id, saved.slug.clone());
                by_slug.insert(f.wp_slug.clone(), saved);
            }
            Err(e) => out.problems.push((format!("form {}", f.title), e.message)),
        }
    }
    for s in &found.submissions {
        let form = s.form_slug.as_deref().and_then(|slug| by_slug.get(slug));
        let at = NaiveDateTime::parse_from_str(&s.submitted_at, "%Y-%m-%d %H:%M:%S")
            .map(|d| Utc.from_utc_datetime(&d))
            .unwrap_or_else(|_| Utc::now());
        let data: serde_json::Map<String, Value> =
            s.data.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
        let mut conn = state.pool.acquire().await?;
        let added = forms::import_submission(
            &mut conn,
            form,
            &Value::Object(data),
            s.remote_ip.as_deref(),
            at,
            &format!("flamingo:{}", s.wp_id),
        )
        .await?;
        out.bump(if added {
            "form_submissions"
        } else {
            "form_submissions_unchanged"
        });
    }
    Ok(slugs)
}
