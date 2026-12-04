//! Builds the per-request template context: the `page` value every section sees,
//! site settings, SEO metadata, and the arguments declared queries may reference.

use std::collections::BTreeMap;

use cms_core::AppState;
use cms_core::error::ApiResult;
use cms_core::media;
use cms_core::public::Page;
use cms_schema::model::FieldType;
use minijinja::Value;
use minijinja::value::Serde;
use serde_json::{Map, Value as Json, json};
use uuid::Uuid;

use crate::queries::ContextArgs;
use crate::richtext::{RichTextCache, excerpt};
use crate::theme::Theme;

pub struct PageData {
    pub template: String,
    /// A page's section-list body (E04-04), when it has sections: they
    /// replace the template's `body` section.
    pub sections: Option<Json>,
    /// `{type, id, version}` of the item shown, keying its sections'
    /// rich-text settings in the cache.
    pub owner: Json,
    pub args: ContextArgs,
    pub page: Value,
    pub site: Json,
    pub seo: Json,
}

/// Longest meta description, in characters.
const DESCRIPTION_CHARS: usize = 160;

/// Whether `out` is a `seo.meta.transform@1` value a filter may produce from
/// `input` (E08-08): the same six keys; a non-empty title and a description
/// within limits; `canonical` on the same origin as the page's own (null when
/// the page has none), so a filter can't hand a page's ranking to another
/// site; `type`
/// `website` or `article`; `image` unchanged (a share image is a media item,
/// not something a filter can point elsewhere).
pub fn valid_seo(input: &Json, out: &Json) -> bool {
    let Some(map) = out.as_object() else {
        return false;
    };
    let text = |k: &str, max: usize| {
        map.get(k)
            .and_then(Json::as_str)
            .is_some_and(|s| s.chars().count() <= max && !s.chars().any(char::is_control))
    };
    let origin = |s: &str| {
        url::Url::parse(s)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .map(|u| u.origin())
    };
    let canonical = match (input.get("canonical"), map.get("canonical")) {
        (_, Some(Json::Null)) => true,
        (Some(Json::String(was)), Some(Json::String(s))) => {
            s.len() <= 2000
                && !s.chars().any(|c| c.is_control() || c.is_whitespace())
                && origin(s).is_some()
                && origin(s) == origin(was)
        }
        _ => false,
    };
    map.len() == 6
        && text("title", 300)
        && map
            .get("title")
            .and_then(Json::as_str)
            .is_some_and(|t| !t.trim().is_empty())
        && text("description", 2 * DESCRIPTION_CHARS)
        && canonical
        && map.get("noindex").is_some_and(Json::is_boolean)
        && matches!(
            map.get("type").and_then(Json::as_str),
            Some("website" | "article")
        )
        && map.get("image") == input.get("image")
}

pub async fn build(
    state: &AppState,
    theme: &Theme,
    rich: &RichTextCache,
    page: Page,
) -> ApiResult<PageData> {
    let identity = cms_core::site_settings::identity(state).await?;
    let (site_title, tagline) = (identity.title, identity.tagline);
    let base = state.config.base().to_string();
    let site = json!({ "title": site_title, "tagline": tagline, "base_url": base });
    let titled = |t: &str| {
        if t.is_empty() {
            site_title.clone()
        } else {
            format!("{t} – {site_title}")
        }
    };
    let paged = |path: &str, n: u32| {
        if n > 1 {
            format!("{path}?page={n}")
        } else {
            path.to_string()
        }
    };

    let mut values: BTreeMap<String, Value> = BTreeMap::new();
    let none = || Value::from(());
    for key in [
        "object",
        "body_html",
        "featured_image",
        "term",
        "search",
        "commerce",
    ] {
        values.insert(key.into(), none());
    }
    values.insert("terms".into(), Value::from(Serde(json!([]))));

    let mut sections = None;
    let mut owner = Json::Null;
    // The front page renders as its page, titled and addressed as the home
    // page; the posts page as the post list, at its own address.
    let (page, front, posts_page) = match page {
        Page::Front { object } => (
            Page::Object {
                type_id: "core.page".into(),
                object,
            },
            true,
            None,
        ),
        Page::Posts { object, page } => (Page::Home { page }, false, Some(object)),
        other => (other, false, None),
    };
    // WordPress titles the home page "Site – Tagline".
    let home_title = if tagline.trim().is_empty() {
        site_title.clone()
    } else {
        format!("{site_title} – {}", tagline.trim())
    };
    let (kind, template, args, seo) = match page {
        Page::Object { type_id, object } => {
            sections = page_sections(state, &type_id, &object);
            owner = json!({
                "type": type_id, "id": object.get("id"), "version": object.get("version"),
            });
            let template =
                theme.template_name_for(&type_id, object.get("template").and_then(Json::as_str));
            let path = object
                .get("path")
                .and_then(Json::as_str)
                .unwrap_or("/")
                .to_string();
            let rendered = body(state, rich, &type_id, &object).await?;
            let title = str_field(&object, "title");
            // Title and description templates per type, from a WordPress
            // SEO plugin (E16c-04): for what the editor didn't write.
            let templates = &identity.seo_templates;
            let tpl = &templates["types"][type_id.as_str()];
            let tpl_ctx = json!({
                "object": { "title": title, "excerpt": str_field(&object, "excerpt") },
                "site": { "title": site_title, "tagline": tagline },
                "seo": { "separator": templates["separator"].as_str().unwrap_or("–") },
            });
            let from_template =
                |key: &str| tpl[key].as_str().and_then(|t| seo_template(t, &tpl_ctx));
            let description = first_non_empty(&[
                str_field(&object, "seo_description"),
                from_template("description").unwrap_or_default(),
                str_field(&object, "excerpt"),
                excerpt(&rendered.text, 40),
            ]);
            let seo = json!({
                // An SEO title is the full <title> as the editor wrote it (Yoast and
                // Rank Math titles already include the site name), so it gets no suffix.
                "title": match str_field(&object, "seo_title") {
                    _ if front => home_title.clone(),
                    t if t.is_empty() => from_template("title").unwrap_or_else(|| titled(&title)),
                    t => t,
                },
                "description": clip(&description, DESCRIPTION_CHARS),
                "canonical": if front { json!(format!("{base}/")) } else { object.get("url").cloned().unwrap_or(Json::Null) },
                "noindex": object.get("noindex").and_then(Json::as_bool).unwrap_or(false),
                "type": if type_id == "core.article" { "article" } else { "website" },
                "image": share_image(state, &object).await?,
            });
            values.insert(
                "featured_image".into(),
                featured_image(state, &object).await?,
            );
            values.insert(
                "terms".into(),
                Value::from(Serde(terms_of(state, &type_id, &object).await?)),
            );
            values.insert(
                "body_html".into(),
                Value::from_safe_string(rendered.html.clone()),
            );
            let object_id = object
                .get("id")
                .and_then(Json::as_str)
                .and_then(|s| s.parse().ok());
            values.insert(
                "object".into(),
                Value::from(Serde(without_rich_text(state, &type_id, object))),
            );
            let args = ContextArgs {
                path,
                page_number: 1,
                term_id: None,
                search: None,
                object_id,
            };
            ("object", template, args, seo)
        }
        Page::Home { page } => {
            let at = posts_page
                .as_ref()
                .and_then(|o| o.get("path").and_then(Json::as_str))
                .unwrap_or("/")
                .to_string();
            let posts_title = posts_page.as_ref().map(|o| str_field(o, "title"));
            let seo = json!({
                "title": match (&posts_title, page) {
                    (Some(t), 1) => titled(t),
                    (Some(t), n) => titled(&format!("{t} – Page {n}")),
                    (None, 1) => home_title.clone(),
                    (None, n) => titled(&format!("Page {n}")),
                },
                // Every indexable page gets a description (Lighthouse SEO, E06-09).
                "description": clip(
                    &first_non_empty(&[tagline.clone(), format!("The latest posts from {site_title}.")]),
                    DESCRIPTION_CHARS,
                ),
                "canonical": format!("{base}{}", paged(&at, page)),
                "noindex": false,
                "type": "website",
                "image": Json::Null,
            });
            let args = ContextArgs {
                path: at.clone(),
                page_number: page,
                term_id: None,
                search: None,
                object_id: None,
            };
            ("home", "home".to_string(), args, seo)
        }
        Page::Archive {
            taxonomy,
            term,
            page,
        } => {
            let prefix = if taxonomy == "core.tag" {
                "tag"
            } else {
                "category"
            };
            let path = format!("/{prefix}/{}", term.slug);
            let label = state
                .types()
                .taxonomy(&taxonomy)
                .map(|t| t.label.one.clone())
                .unwrap_or_else(|| "Archive".into());
            let seo = json!({
                "title": titled(&term.name),
                "description": clip(
                    &first_non_empty(&[
                        term.description.trim().to_string(),
                        format!("Posts filed under {} on {site_title}.", term.name),
                    ]),
                    DESCRIPTION_CHARS,
                ),
                "canonical": format!("{base}{}", paged(&path, page)),
                "noindex": false,
                "type": "website",
                "image": Json::Null,
            });
            values.insert(
                "term".into(),
                Value::from(Serde(json!({
                    "id": term.id, "name": term.name, "slug": term.slug,
                    "description": term.description, "taxonomy": taxonomy, "label": label,
                }))),
            );
            let args = ContextArgs {
                path,
                page_number: page,
                term_id: Some(term.id),
                search: None,
                object_id: None,
            };
            ("archive", "archive".to_string(), args, seo)
        }
        Page::Search { query, page } => {
            let seo = json!({
                "title": titled(&if query.is_empty() { "Search".to_string() } else { format!("Search results for “{query}”") }),
                "description": "",
                "canonical": Json::Null,
                // Search result pages shouldn't be indexed.
                "noindex": true,
                "type": "website",
                "image": Json::Null,
            });
            values.insert("search".into(), Value::from(query.clone()));
            let args = ContextArgs {
                path: "/search".into(),
                page_number: page,
                term_id: None,
                search: Some(query),
                object_id: None,
            };
            // A theme without a search template falls back to its 404 layout,
            // which still has the header, footer and a search-friendly message.
            let template = if theme.template("search").is_some() {
                "search"
            } else {
                "404"
            };
            ("search", template.to_string(), args, seo)
        }
        Page::Front { .. } | Page::Posts { .. } => unreachable!("mapped to Object and Home above"),
        Page::NotFound { path } => {
            let seo = json!({
                "title": titled("Page not found"),
                "description": "",
                "canonical": Json::Null,
                "noindex": true,
                "type": "website",
                "image": Json::Null,
            });
            let args = ContextArgs {
                path,
                page_number: 1,
                term_id: None,
                search: None,
                object_id: None,
            };
            ("not_found", "404".to_string(), args, seo)
        }
        Page::Commerce { view, title, data } => {
            // Carts and orders are one shopper's: nothing here is shared.
            cms_core::cache::no_store();
            let seo = json!({
                "title": titled(&title),
                "description": "",
                "canonical": Json::Null,
                "noindex": true,
                "type": "website",
                "image": Json::Null,
            });
            values.insert("commerce".into(), Value::from(Serde(data)));
            let args = ContextArgs {
                path: format!("/{view}"),
                page_number: 1,
                term_id: None,
                search: None,
                object_id: None,
            };
            // A theme without the template shows the 404 layout's frame.
            let template = if theme.template(&view).is_some() {
                view
            } else {
                "404".to_string()
            };
            ("commerce", template, args, seo)
        }
    };
    values.insert("kind".into(), Value::from(kind));
    values.insert("path".into(), Value::from(args.path.clone()));
    values.insert("number".into(), Value::from(args.page_number));
    Ok(PageData {
        template,
        sections,
        owner,
        args,
        page: Value::from(values),
        site,
        seo,
    })
}

/// An item's body, rendered: through `render.content.transform@1` when a
/// module subscribes (E16c-13). A changed document is cached by its hash
/// beside the item's own render, so the filter's output is rendered once.
async fn body(
    state: &AppState,
    rich: &RichTextCache,
    type_id: &str,
    object: &Json,
) -> ApiResult<std::sync::Arc<crate::richtext::Rendered>> {
    use sha2::{Digest, Sha256};
    let contract = cms_core::extension::registry::RENDER_CONTENT;
    let doc = object.get("body").cloned().unwrap_or(Json::Null);
    if !doc.is_object() || state.registry().filters_for(contract).is_empty() {
        return Ok(rich.get(object, "body"));
    }
    let input = json!({ "type": type_id, "field": "body", "doc": doc });
    let out =
        cms_core::extension::filter::apply(state, contract, input.clone(), valid_content).await?;
    if out["doc"] == input["doc"] {
        return Ok(rich.get(object, "body"));
    }
    let hash = Sha256::digest(out["doc"].to_string().as_bytes());
    let key = format!(
        "body#{}",
        hash.iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    Ok(rich.get_nested(object, &key, &out["doc"]))
}

/// Largest document a content filter may return: twice its input, plus 256 KB.
fn valid_content(original: &Json, out: &Json) -> bool {
    let size = |v: &Json| v.to_string().len();
    out.get("type") == original.get("type")
        && out.get("field") == original.get("field")
        && out["doc"]["type"] == "doc"
        && out["doc"]["content"].is_array()
        && size(&out["doc"]) <= 2 * size(&original["doc"]) + 256 * 1024
}

/// A title or description template from the SEO settings, rendered as
/// text: unknown names are empty, a loop runs out of fuel, and a broken or
/// empty result is `None` (the usual title is used).
fn seo_template(template: &str, ctx: &Json) -> Option<String> {
    let mut env = minijinja::Environment::new();
    env.set_fuel(Some(10_000));
    env.set_auto_escape_callback(|_| minijinja::AutoEscape::None);
    let out = env.render_str(template, Value::from(Serde(ctx))).ok()?;
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    (!out.is_empty()).then(|| clip(&out, 300))
}

fn str_field(object: &Json, key: &str) -> String {
    object
        .get(key)
        .and_then(Json::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn first_non_empty(options: &[String]) -> String {
    options
        .iter()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_default()
}

/// Cuts `s` to at most `max` characters on a word boundary, adding an ellipsis.
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max.saturating_sub(1)).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", cut.trim_end())
}

/// The object without its rich-text fields and section lists: templates get
/// those only as cached HTML (`page.body_html`) and rendered sections, never
/// as the AST.
fn without_rich_text(state: &AppState, type_id: &str, object: Json) -> Json {
    let Json::Object(mut map) = object else {
        return object;
    };
    let types = state.types();
    if let Some(ty) = types.content(type_id) {
        for (name, f) in &ty.fields {
            if f.ty == FieldType::Richtext || cms_schema::admin::is_sections(f) {
                map.remove(name);
            }
        }
    }
    Json::Object(map)
}

/// The item's section-list body (E04-04) when it has at least one section.
/// The first sections field wins (core types have one).
fn page_sections(state: &AppState, type_id: &str, object: &Json) -> Option<Json> {
    let types = state.types();
    let ty = types.content(type_id)?;
    ty.fields
        .iter()
        .filter(|(_, f)| cms_schema::admin::is_sections(f))
        .find_map(|(name, _)| {
            object
                .get(name)
                .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
                .cloned()
        })
}

/// The absolute URL of the share image (`og_image`, else the featured image),
/// or null.
async fn share_image(state: &AppState, object: &Json) -> ApiResult<Json> {
    for field in ["og_image", "featured_image"] {
        let Some(id) = object
            .get(field)
            .and_then(Json::as_str)
            .and_then(|s| s.parse::<Uuid>().ok())
        else {
            continue;
        };
        if let Some(m) = media::find(&state.pool, id).await?
            && m.mime.starts_with("image/")
        {
            return Ok(json!(format!("{}{}", state.config.base(), m.path())));
        }
    }
    Ok(Json::Null)
}

async fn featured_image(state: &AppState, object: &Json) -> ApiResult<Value> {
    let id = object
        .get("featured_image")
        .and_then(Json::as_str)
        .and_then(|s| s.parse::<Uuid>().ok());
    let Some(id) = id else {
        return Ok(Value::from(()));
    };
    Ok(match media::find(&state.pool, id).await? {
        // Private files never appear on public pages.
        Some(m) if m.mime.starts_with("image/") && !m.private => Value::from(Serde(json!({
            "url": m.path(),
            "alt": m.alt,
            "width": m.width,
            "height": m.height,
            "caption": m.caption,
            "mime": m.mime,
            "sha256": m.sha256,
            "focal": m.focal().map(|(x, y)| json!({ "x": x, "y": y })),
        }))),
        _ => Value::from(()),
    })
}

/// The site title and tagline ([`site_settings::identity`]).
/// Terms attached to `object` in any terms field, with archive paths, grouped by
/// taxonomy label in field order: `[{label, items: [{name, path}]}]`. One
/// statement for every field, kept in the query tier per id set (a rename or
/// delete sends `term:<id>`, migration 0014).
async fn terms_of(state: &AppState, type_id: &str, object: &Json) -> ApiResult<Json> {
    let types = state.types();
    let Some(ty) = types.content(type_id) else {
        return Ok(json!([]));
    };
    let fields: Vec<(&String, Vec<Uuid>)> = ty
        .fields
        .iter()
        .filter(|(_, f)| f.ty == FieldType::Terms)
        .map(|(name, _)| {
            let ids = object
                .get(name)
                .and_then(Json::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str()?.parse().ok()).collect())
                .unwrap_or_default();
            (name, ids)
        })
        .filter(|(_, ids): &(_, Vec<Uuid>)| !ids.is_empty())
        .collect();
    if fields.is_empty() {
        return Ok(json!([]));
    }
    let mut all: Vec<Uuid> = fields.iter().flat_map(|(_, ids)| ids.clone()).collect();
    all.sort_unstable();
    all.dedup();
    let key = format!(
        "core:term-names|{}",
        all.iter()
            .map(Uuid::to_string)
            .collect::<Vec<_>>()
            .join(",")
    );
    // `[[id, taxonomy, slug, name]]`, by name in the database's collation.
    let found = cms_core::cache::memo(state, &key, || async {
        cms_core::cache::tags(all.iter().map(|t| format!("term:{t}")));
        let rows: Vec<(Uuid, String, String, String)> = sqlx::query_as(
            "SELECT id, taxonomy, slug, name FROM terms WHERE id = ANY($1) ORDER BY name",
        )
        .bind(&all)
        .fetch_all(&state.pool)
        .await?;
        Ok(json!(rows))
    })
    .await?;
    let found: Vec<(Uuid, String, String, String)> =
        serde_json::from_value(found).map_err(cms_core::error::ApiError::internal)?;
    let mut groups = Vec::new();
    for (name, ids) in fields {
        let items: Vec<Json> = found
            .iter()
            .filter(|(id, ..)| ids.contains(id))
            .map(|(_, taxonomy, slug, name)| {
                let prefix = if taxonomy == "core.tag" {
                    "tag"
                } else {
                    "category"
                };
                json!({ "name": name, "path": format!("/{prefix}/{slug}") })
            })
            .collect();
        let label = ty.fields[name]
            .taxonomy
            .as_deref()
            .and_then(|t| types.taxonomy(t))
            .map(|t| t.label.many.clone())
            .unwrap_or_else(|| name.clone());
        let mut group = Map::new();
        group.insert("label".into(), json!(label));
        group.insert("items".into(), Json::Array(items));
        groups.push(Json::Object(group));
    }
    Ok(Json::Array(groups))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_cuts_on_words() {
        assert_eq!(clip("short", 10), "short");
        assert_eq!(clip("one two three four", 10), "one two…");
    }
}
