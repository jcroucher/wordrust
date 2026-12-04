//! Turning one WordPress post or page into the objects-service input.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::LazyLock;

use chrono::{SecondsFormat, TimeZone, Utc};
use cms_wp::wxr::Item;
use cms_wp::{AttachmentIndex, ConvertContext, UrlKind};
use regex::Regex;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::links::{OldSite, percent_decode};
use super::report::{ItemWarning, describe, note};
use crate::slug;

pub const PAGE: &str = "core.page";

/// A stored media file, as content refers to it.
#[derive(Debug, Clone)]
pub struct MediaRef {
    pub id: Uuid,
    /// Site-relative URL, e.g. `/media/<sha>/photo.jpg`.
    pub path: String,
}

/// An imported item's new home.
#[derive(Debug, Clone)]
pub struct Target {
    pub id: Uuid,
    pub path: String,
}

/// Everything already known while building one item.
pub struct Lookup<'a> {
    pub old_site: &'a OldSite,
    pub attachments: &'a AttachmentIndex,
    /// Canonical upload path (`2024/03/harbour.jpg`) → stored media.
    pub media_by_upload: &'a HashMap<String, MediaRef>,
    pub media_by_wp: &'a HashMap<u64, MediaRef>,
    /// Old permalink path → (WordPress type, id), for every item in the file.
    pub old_paths: &'a HashMap<String, (String, u64)>,
    /// (WordPress type, id) → where it lives now (items imported so far).
    pub targets: &'a HashMap<(String, u64), Target>,
    /// (WordPress taxonomy, slug) → term id.
    pub terms: &'a HashMap<(String, String), Uuid>,
    /// WordPress taxonomy → the taxonomy it imports into (the mapping plan).
    pub taxonomy_map: &'a HashMap<String, String>,
    /// Reusable blocks (`wp_block`): id → content, inlined where used.
    pub reusable: &'a HashMap<u64, String>,
    /// Section types the active theme offers for page sections.
    pub section_types: &'a [String],
    /// Old-site path prefixes whose links stay pointing at the old host (the
    /// plan's `urls.keep`: parts the legacy site still serves).
    pub keep_external: &'a [String],
    pub types: &'a crate::types::TypeRegistry,
    /// WordPress login → user id.
    pub authors: &'a HashMap<String, Uuid>,
    /// Page templates the active theme offers.
    pub page_templates: &'a [String],
    pub site_title: &'a str,
    /// Contact Form 7 form id → the form it became (E16c-07).
    pub forms: &'a std::collections::BTreeMap<u64, String>,
}

/// What to do with an item, from its WordPress status.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    Import {
        status: &'static str,
        note: Option<&'static str>,
    },
    Skip(&'static str),
}

pub fn plan(item: &Item) -> Plan {
    if !item.post_password.is_empty() && item.status == "publish" {
        return Plan::Import {
            status: "draft",
            note: Some("Was password-protected in WordPress; imported as a draft."),
        };
    }
    match item.status.as_str() {
        "publish" => Plan::Import {
            status: "published",
            note: None,
        },
        "future" if item.date_utc().is_some() => Plan::Import {
            status: "scheduled",
            note: None,
        },
        "future" => Plan::Import {
            status: "draft",
            note: Some("Was scheduled without a date; imported as a draft."),
        },
        "draft" => Plan::Import {
            status: "draft",
            note: None,
        },
        "pending" => Plan::Import {
            status: "draft",
            note: Some("Was pending review in WordPress; imported as a draft."),
        },
        "private" => Plan::Import {
            status: "draft",
            note: Some("Was private in WordPress; imported as a draft so it stays hidden."),
        },
        "trash" => Plan::Skip("In the WordPress trash."),
        _ => Plan::Skip("Not a post or page status the importer handles (auto-draft or revision)."),
    }
}

/// The objects-service input for one item.
pub struct Built {
    pub input: Map<String, Value>,
    pub warnings: Vec<ItemWarning>,
    /// Some links point at items not imported yet; build again once they are.
    pub unresolved_links: bool,
}

pub fn build(item: &Item, type_id: &str, status: &str, lk: &Lookup<'_>) -> Built {
    let mut warnings = Vec::new();
    let mut input = Map::new();

    let title = item.title.trim();
    if title.is_empty() {
        warnings.push(note("Had no title; called it “Untitled”."));
    }
    input.insert(
        "title".into(),
        json!(if title.is_empty() { "Untitled" } else { title }),
    );
    if let Some(s) = wp_slug(&item.post_name) {
        input.insert("slug".into(), json!(s));
    }

    let converted = cms_wp::convert_content(
        &item.content,
        &ConvertContext {
            attachments: lk.attachments,
            post_id: item.post_id,
            reusable: Some(lk.reusable),
        },
    );
    warnings.extend(converted.warnings.iter().map(describe));
    let mut body = converted.doc;
    let fields = lk
        .types
        .content(type_id)
        .map(|t| t.fields.clone())
        .unwrap_or_default();
    let sections_field = fields
        .iter()
        .find(|(_, f)| cms_schema::admin::is_sections(f))
        .map(|(name, _)| name.clone());
    name_forms(&mut body, lk.forms, &mut warnings);
    let sections = place_dynamic(
        &mut body,
        sections_field.is_some(),
        lk.section_types,
        &mut warnings,
    );
    let unresolved = Cell::new(false);
    cms_wp::rewrite_doc_urls(&mut body, &|kind, url| map_url(lk, kind, url, &unresolved));
    link_images(&mut body, lk);
    input.insert("body".into(), body);

    input.insert("status".into(), json!(status));
    if let Some(date) = item.date_utc() {
        let at = Utc.from_utc_datetime(&date);
        input.insert(
            "published_at".into(),
            json!(at.to_rfc3339_opts(SecondsFormat::Secs, true)),
        );
    }
    match lk.authors.get(&item.creator) {
        Some(id) => {
            input.insert("author_id".into(), json!(id));
        }
        None if !item.creator.is_empty() => {
            warnings.push(note(format!(
                "Author “{}” wasn't in the export; you are the author.",
                item.creator
            )));
        }
        None => {}
    }

    if let Some(thumb) = item
        .meta("_thumbnail_id")
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        match lk.media_by_wp.get(&thumb) {
            Some(m) => {
                input.insert("featured_image".into(), json!(m.id));
            }
            None => warnings.push(note("The featured image couldn't be imported.")),
        }
    }

    let seo_title = item
        .meta("_yoast_wpseo_title")
        .or_else(|| item.meta("rank_math_title"))
        .and_then(|t| seo_text(t, title, lk.site_title));
    let seo_description = item
        .meta("_yoast_wpseo_metadesc")
        .or_else(|| item.meta("rank_math_description"))
        .and_then(|t| seo_text(t, title, lk.site_title));
    if let Some(t) = seo_title {
        input.insert("seo_title".into(), json!(truncate(&t, 300)));
    }
    if let Some(d) = seo_description {
        input.insert("seo_description".into(), json!(truncate(&d, 1000)));
    }

    if let (Some(name), Some(sections)) = (sections_field, sections) {
        // Section rich text gets the same URL rewrite as the body.
        let mut sections = sections;
        for s in sections.as_array_mut().into_iter().flatten() {
            if let Some(doc) = s.pointer_mut("/settings/body") {
                cms_wp::rewrite_doc_urls(doc, &|kind, url| map_url(lk, kind, url, &unresolved));
                link_images(doc, lk);
            }
        }
        input.insert(name, sections);
    }
    // What else the target type has room for (core.article: excerpt and
    // terms; core.page: order, parent and template).
    if fields.contains_key("excerpt") {
        let excerpt = excerpt_text(&item.excerpt);
        if !excerpt.is_empty() {
            input.insert("excerpt".into(), json!(truncate(&excerpt, 5000)));
        }
    }
    for (name, f) in &fields {
        if f.ty == cms_schema::model::FieldType::Terms
            && let Some(taxonomy) = &f.taxonomy
        {
            input.insert(name.clone(), json!(term_ids(item, taxonomy, lk)));
        }
    }
    if fields.contains_key("menu_order") {
        input.insert("menu_order".into(), json!(item.menu_order));
    }
    if fields.contains_key("parent") && item.post_parent != 0 {
        match lk.targets.get(&(item.post_type.clone(), item.post_parent)) {
            Some(parent) => {
                input.insert("parent".into(), json!(parent.id));
            }
            None => warnings.push(note(
                "Its parent wasn't imported, so it is now at the top level.",
            )),
        }
    }
    if fields.contains_key("template")
        && let Some(t) = item.meta("_wp_page_template")
    {
        let name = template_name(t);
        if !name.is_empty() && name != "default" {
            if lk.page_templates.iter().any(|x| x == &name) {
                input.insert("template".into(), json!(name));
            } else {
                warnings.push(note(format!(
                    "Used the WordPress template “{t}”, which this theme doesn't have; using the default."
                )));
            }
        }
    }

    Built {
        input,
        warnings,
        unresolved_links: unresolved.get(),
    }
}

/// Takes the dynamic-block nodes ([`cms_wp::DYNAMIC_NODE`]) out of `doc`.
/// When the type has a sections field and the theme offers every section
/// they map to, returns the item's section list: the content between them as
/// `text` sections, in order, around one live section each. Otherwise each
/// becomes a reported placeholder and `None` is returned. `doc` keeps the
/// rest either way (it is the body search, feeds and excerpts read).
/// Points each Contact Form 7 form section at the form its id became. One
/// whose form wasn't imported stays the shortcode, as text, and is listed.
fn name_forms(
    doc: &mut Value,
    forms: &std::collections::BTreeMap<u64, String>,
    warnings: &mut Vec<ItemWarning>,
) {
    let Some(nodes) = doc.get_mut("content").and_then(Value::as_array_mut) else {
        return;
    };
    for n in nodes
        .iter_mut()
        .filter(|n| n["type"] == cms_wp::DYNAMIC_NODE && n["attrs"]["block"] == "contact-form-7")
    {
        let id = n["attrs"]["cf7"].as_u64().unwrap_or_default();
        match forms.get(&id) {
            Some(slug) => n["attrs"]["settings"]["form"] = json!(slug),
            None => {
                warnings.push(describe(&cms_wp::Warning::unsupported_shortcode(
                    "contact-form-7",
                )));
                *n = json!({"type": "legacyHtml", "attrs": {
                    "html": format!("<p>[contact-form-7 id=\"{id}\"]</p>"),
                    "source": "shortcode:contact-form-7",
                    "shortcode": format!("[contact-form-7 id=\"{id}\"]")}});
            }
        }
    }
}

pub fn place_dynamic(
    doc: &mut Value,
    has_sections: bool,
    offered: &[String],
    warnings: &mut Vec<ItemWarning>,
) -> Option<Value> {
    let nodes = doc.get_mut("content").and_then(Value::as_array_mut)?;
    let is_dynamic = |n: &Value| n["type"] == cms_wp::DYNAMIC_NODE;
    if !nodes.iter().any(is_dynamic) {
        return None;
    }
    let placeable = has_sections
        && nodes.iter().filter(|n| is_dynamic(n)).all(|n| {
            n["attrs"]["section"]
                .as_str()
                .is_some_and(|s| offered.iter().any(|o| o == s))
        });
    if !placeable {
        for n in nodes.iter_mut().filter(|n| is_dynamic(n)) {
            let block = n["attrs"]["block"]
                .as_str()
                .unwrap_or("dynamic block")
                .to_string();
            warnings.push(describe(&cms_wp::Warning::unsupported_block(&block)));
            *n = json!({"type": "legacyHtml", "attrs": {"html": "", "source": format!("block:{block}"),
                "note": format!("The WordPress block {block} listed content live; this item can't hold sections, so it was left out.")}});
        }
        return None;
    }
    let mut sections: Vec<Value> = Vec::new();
    let mut text: Vec<Value> = Vec::new();
    let mut kept: Vec<Value> = Vec::new();
    let flush = |text: &mut Vec<Value>, sections: &mut Vec<Value>| {
        if !text.is_empty() {
            let n = sections.len() + 1;
            sections.push(json!({"id": format!("text-{n}"), "type": "text",
                "settings": {"body": {"type": "doc", "content": std::mem::take(text)}}}));
        }
    };
    for n in nodes.drain(..) {
        if is_dynamic(&n) {
            flush(&mut text, &mut sections);
            let kind = n["attrs"]["section"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            sections.push(
                json!({"id": format!("{kind}-{}", sections.len() + 1), "type": kind,
                "settings": n["attrs"]["settings"].clone()}),
            );
        } else {
            text.push(n.clone());
            kept.push(n);
        }
    }
    flush(&mut text, &mut sections);
    if kept.is_empty() {
        kept.push(json!({"type": "paragraph"}));
    }
    *nodes = kept;
    Some(Value::Array(sections))
}

/// A WordPress `post_name` as a slug: percent-decoded, `__trashed` removed,
/// re-slugified when it isn't already valid.
pub fn wp_slug(post_name: &str) -> Option<String> {
    let decoded = percent_decode(post_name.trim());
    let decoded = decoded.trim_end_matches("__trashed");
    if slug::is_valid(decoded) {
        Some(decoded.to_string())
    } else {
        slug::slugify(decoded)
    }
}

/// Maps a URL in content: uploads → the stored media; links to the old site → the
/// item's new path (or a site-relative path when the target isn't known).
fn map_url(lk: &Lookup<'_>, kind: UrlKind, url: &str, unresolved: &Cell<bool>) -> Option<String> {
    let internal = lk.old_site.internal(url)?;
    // Paths the legacy site keeps serving stay as they are.
    let kept = |prefix: &String| {
        let p = prefix.trim_end_matches('/');
        !p.is_empty() && (internal.path == p || internal.path.starts_with(&format!("{p}/")))
    };
    if lk.keep_external.iter().any(kept) {
        return None;
    }
    if let Some(up) = cms_wp::parse_upload_url(url)
        && let Some(m) = lk.media_by_upload.get(&up.canonical)
    {
        return Some(m.path.clone());
    }
    if kind == UrlKind::Media || cms_wp::parse_upload_url(url).is_some() {
        // Media that wasn't imported (it's in the report): the same path on
        // this site, so nothing points at the old host after cutover.
        return lk.old_site.relative(url);
    }
    let key = match internal.wp_id {
        Some(id) => ["page", "post", "attachment"]
            .iter()
            .map(|t| (t.to_string(), id))
            .find(|k| {
                lk.targets.contains_key(k)
                    || (k.0 == "attachment" && lk.media_by_wp.contains_key(&id))
            }),
        None => lk.old_paths.get(&internal.path).cloned(),
    };
    if let Some((wp_type, id)) = &key {
        if wp_type == "attachment" {
            if let Some(m) = lk.media_by_wp.get(id) {
                return Some(m.path.clone());
            }
        } else if let Some(t) = lk.targets.get(&(wp_type.clone(), *id)) {
            return Some(format!("{}{}", t.path, internal.suffix));
        } else {
            unresolved.set(true);
        }
    } else if internal.wp_id.is_some() {
        unresolved.set(true);
    }
    // Unknown target: keep pointing at the same path on this site.
    let keep = if internal.wp_id.is_some() {
        // `?p=` links resolve through the import map at request time.
        format!("/?p={}", internal.wp_id.unwrap_or_default())
    } else {
        format!("{}{}", internal.path, internal.suffix)
    };
    (keep != url).then_some(keep)
}

/// Rewrites the string values of mapped meta that are whole URLs on the old
/// site (link and image fields, …), as content links are.
/// A meta value for a field whose values name WordPress things: rich text
/// is HTML (converted like a body), a ref or refs are post ids (the items
/// they became), media is an attachment id. Other types pass through. A ref
/// to an item not imported yet sets `unresolved`, so the item is built
/// again once everything is in.
pub fn meta_field(
    value: Value,
    ty: cms_schema::model::FieldType,
    item: &Item,
    lk: &Lookup<'_>,
    unresolved: &Cell<bool>,
) -> Result<Value, String> {
    use cms_schema::model::FieldType;
    let target = |id: u64| -> Option<Uuid> {
        lk.targets
            .iter()
            .find(|((_, wp), _)| *wp == id)
            .map(|(_, t)| t.id)
    };
    let ids = |v: &Value| -> Vec<u64> {
        let one = |v: &Value| match v {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        };
        match v {
            Value::Array(a) => a.iter().filter_map(one).collect(),
            Value::Object(m) => m.values().filter_map(one).collect(),
            Value::String(s) if cms_wp::php::is_serialized(s) => {
                cms_wp::php::unserialize(s.trim().as_bytes())
                    .map(|p| p.to_json())
                    .ok()
                    .map(|j| match j {
                        Value::Array(a) => a.iter().filter_map(one).collect(),
                        Value::Object(m) => m.values().filter_map(one).collect(),
                        other => one(&other).into_iter().collect(),
                    })
                    .unwrap_or_default()
            }
            Value::String(s) => s.split(',').filter_map(|p| p.trim().parse().ok()).collect(),
            other => one(other).into_iter().collect(),
        }
    };
    match (ty, value) {
        (FieldType::Richtext, Value::String(html)) => {
            let converted = cms_wp::convert_content(
                &html,
                &ConvertContext {
                    attachments: lk.attachments,
                    post_id: item.post_id,
                    reusable: Some(lk.reusable),
                },
            );
            let mut doc = converted.doc;
            cms_wp::rewrite_doc_urls(&mut doc, &|kind, url| map_url(lk, kind, url, unresolved));
            link_images(&mut doc, lk);
            Ok(doc)
        }
        (FieldType::Ref, v) => {
            let Some(id) = ids(&v).into_iter().next() else {
                return Err("isn't a WordPress item id".into());
            };
            target(id).map(|t| json!(t)).ok_or_else(|| {
                unresolved.set(true);
                format!("points at item {id}, which wasn't imported")
            })
        }
        (FieldType::Refs, v) => {
            let mut out = Vec::new();
            for id in ids(&v) {
                match target(id) {
                    Some(t) => out.push(json!(t)),
                    None => unresolved.set(true),
                }
            }
            Ok(Value::Array(out))
        }
        (FieldType::Media, v) => {
            let Some(id) = ids(&v).into_iter().next() else {
                return Err("isn't a WordPress attachment id".into());
            };
            lk.media_by_wp
                .get(&id)
                .map(|m| json!(m.id))
                .ok_or_else(|| format!("attachment {id} wasn't imported"))
        }
        (_, v) => Ok(v),
    }
}

pub fn rewrite_meta_urls(value: &mut Value, lk: &Lookup<'_>) {
    match value {
        Value::String(s) => {
            let t = s.trim();
            let whole_url =
                (t.starts_with("http://") || t.starts_with("https://") || t.starts_with("//"))
                    && !t.contains(char::is_whitespace);
            if whole_url && let Some(new) = map_url(lk, UrlKind::Link, t, &Cell::new(false)) {
                *s = new;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|v| rewrite_meta_urls(v, lk)),
        Value::Object(o) => o.values_mut().for_each(|v| rewrite_meta_urls(v, lk)),
        _ => {}
    }
}

/// Replaces WordPress attachment ids in image nodes with media ids.
fn link_images(doc: &mut Value, lk: &Lookup<'_>) {
    cms_wp::for_each_image_mut(doc, &mut |attrs| {
        let by_wp = attrs
            .get("wpId")
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            .and_then(|id| lk.media_by_wp.get(&id));
        let by_src = || {
            let src = attrs.get("src").and_then(Value::as_str)?;
            lk.media_by_upload.values().find(|m| m.path == src)
        };
        if let Some(m) = by_wp.or_else(by_src) {
            attrs.insert("mediaId".into(), json!(m.id));
        }
        attrs.remove("wpId");
    });
}

/// The item's terms of every WordPress taxonomy the plan imports into `target`.
fn term_ids(item: &Item, target: &str, lk: &Lookup<'_>) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = Vec::new();
    for t in &item.terms {
        if lk.taxonomy_map.get(&t.domain).map(String::as_str) == Some(target)
            && let Some(id) = lk.terms.get(&(t.domain.clone(), t.slug.clone()))
            && !ids.contains(id)
        {
            ids.push(*id);
        }
    }
    ids
}

/// `templates/page-contact.php` → `page-contact`.
fn template_name(t: &str) -> String {
    let base = t.rsplit('/').next().unwrap_or(t);
    base.strip_suffix(".php").unwrap_or(base).trim().to_string()
}

/// Yoast and Rank Math titles use variables like `%%title%%` and `%sitename%`;
/// fill in the ones we know and drop the rest.
fn seo_text(raw: &str, title: &str, site: &str) -> Option<String> {
    let mut s = raw.to_string();
    for (vars, value) in [
        (["%%title%%", "%title%"], title),
        (["%%sitename%%", "%sitename%"], site),
        (["%%sep%%", "%sep%"], "–"),
        (["%%page%%", "%page%"], ""),
    ] {
        for v in vars {
            s = s.replace(v, value);
        }
    }
    static LEFTOVER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"%%[a-z_]+%%|%(excerpt|currentyear|category|primary_category|tag|term|date|focuskw)%",
        )
        .expect("static regex")
    });
    let s = LEFTOVER.replace_all(&s, "");
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

/// The excerpt as plain text (WordPress allows HTML in it).
fn excerpt_text(html: &str) -> String {
    if html.trim().is_empty() {
        return String::new();
    }
    let index = AttachmentIndex::default();
    let doc = cms_wp::convert_content(
        html,
        &ConvertContext {
            attachments: &index,
            post_id: 0,
            reusable: None,
        },
    )
    .doc;
    cms_richtext::plain_text(&doc).trim().to_string()
}

fn truncate(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn para(t: &str) -> Value {
        json!({"type": "paragraph", "content": [{"type": "text", "text": t}]})
    }

    fn dynamic(block: &str, section: &str) -> Value {
        json!({"type": cms_wp::DYNAMIC_NODE, "attrs": {"block": block, "section": section, "settings": {"count": 3}}})
    }

    #[test]
    fn dynamic_blocks_become_sections_around_the_text() {
        let mut doc = json!({"type": "doc", "content": [para("a"), dynamic("core/latest-posts", "latest-posts"), para("b"), para("c"), dynamic("core/categories", "term-list")]});
        let offered = [
            "text".to_string(),
            "latest-posts".into(),
            "term-list".into(),
        ];
        let mut w = Vec::new();
        let sections = place_dynamic(&mut doc, true, &offered, &mut w).unwrap();
        let kinds: Vec<(&str, &str)> = sections
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (s["id"].as_str().unwrap(), s["type"].as_str().unwrap()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("text-1", "text"),
                ("latest-posts-2", "latest-posts"),
                ("text-3", "text"),
                ("term-list-4", "term-list")
            ]
        );
        assert_eq!(
            sections[2]["settings"]["body"]["content"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(sections[1]["settings"]["count"], 3);
        // The body keeps the text only, for search and feeds.
        assert_eq!(doc["content"].as_array().unwrap().len(), 3);
        assert!(w.is_empty());
    }

    #[test]
    fn without_sections_dynamic_blocks_are_reported_placeholders() {
        let mut doc = json!({"type": "doc", "content": [para("a"), dynamic("core/latest-posts", "latest-posts")]});
        let mut w = Vec::new();
        // No sections field, or a theme without the section: the same.
        assert!(place_dynamic(&mut doc.clone(), true, &["text".into()], &mut w).is_none());
        assert!(place_dynamic(&mut doc, false, &[], &mut w).is_none());
        assert_eq!(doc["content"][1]["type"], "legacyHtml");
        assert!(w.iter().any(|x| x.name == "core/latest-posts"), "{w:?}");
    }

    /// Runs `f` with a lookup over an empty import of `https://old.test`.
    fn with_lookup<R>(keep: &[String], f: impl FnOnce(&Lookup<'_>) -> R) -> R {
        let old_site = OldSite::new(["https://old.test"]);
        let attachments = AttachmentIndex::default();
        let (mu, mw, op, tg, te, tm, re) = (
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
        );
        let types = crate::types::TypeRegistry::default();
        let lk = Lookup {
            old_site: &old_site,
            attachments: &attachments,
            media_by_upload: &mu,
            media_by_wp: &mw,
            old_paths: &op,
            targets: &tg,
            terms: &te,
            taxonomy_map: &tm,
            reusable: &re,
            section_types: &[],
            keep_external: keep,
            types: &types,
            authors: &HashMap::new(),
            page_templates: &[],
            site_title: "Old",
            forms: &std::collections::BTreeMap::new(),
        };
        f(&lk)
    }

    #[test]
    fn urls_to_the_old_site_never_stay_absolute() {
        with_lookup(&[], |lk| {
            let u = Cell::new(false);
            // Media that wasn't imported: same path here, case kept.
            assert_eq!(
                map_url(
                    lk,
                    UrlKind::Media,
                    "http://www.old.test/wp-content/uploads/2023/04/Lost.JPG",
                    &u
                )
                .as_deref(),
                Some("/wp-content/uploads/2023/04/Lost.JPG")
            );
            // A link to a page that isn't in the export: same path here.
            assert_eq!(
                map_url(lk, UrlKind::Link, "https://old.test/gone/?x=1#y", &u).as_deref(),
                Some("/gone?x=1#y")
            );
            // Other sites are left alone.
            assert_eq!(
                map_url(lk, UrlKind::Link, "https://elsewhere.test/a", &u),
                None
            );
        });
    }

    #[test]
    fn kept_paths_stay_on_the_old_host() {
        with_lookup(&["/shop/".to_string()], |lk| {
            let u = Cell::new(false);
            assert_eq!(
                map_url(lk, UrlKind::Link, "https://old.test/shop/cart/", &u),
                None
            );
            assert_eq!(
                map_url(lk, UrlKind::Link, "https://old.test/shopping/", &u).as_deref(),
                Some("/shopping")
            );
        });
    }

    #[test]
    fn meta_values_that_are_old_site_urls_are_rewritten() {
        with_lookup(&[], |lk| {
            let mut v = json!({"link": "https://www.old.test/contact/", "label": "see https://old.test/x inline", "n": 5,
                "list": ["//old.test/wp-content/uploads/a.pdf", "https://elsewhere.test/"]});
            rewrite_meta_urls(&mut v, lk);
            assert_eq!(
                v,
                json!({"link": "/contact", "label": "see https://old.test/x inline", "n": 5,
                "list": ["/wp-content/uploads/a.pdf", "https://elsewhere.test/"]})
            );
        });
    }

    #[test]
    fn slugs_from_wordpress() {
        assert_eq!(wp_slug("hello-world").as_deref(), Some("hello-world"));
        assert_eq!(
            wp_slug("trashed-post__trashed").as_deref(),
            Some("trashed-post")
        );
        assert_eq!(
            wp_slug("caf%c3%a9-cr%c3%a8me").as_deref(),
            Some("cafe-creme")
        );
        assert_eq!(wp_slug("Mixed_Case").as_deref(), Some("mixed-case"));
        assert_eq!(wp_slug(""), None);
    }

    #[test]
    fn seo_variables() {
        assert_eq!(
            seo_text("%%title%% %%sep%% %%sitename%%", "Hi", "Site").as_deref(),
            Some("Hi – Site")
        );
        assert_eq!(
            seo_text("%title% %sep% %sitename% %page%", "Hi", "Site").as_deref(),
            Some("Hi – Site")
        );
        assert_eq!(seo_text("50% off", "x", "y").as_deref(), Some("50% off"));
        assert_eq!(seo_text("%%excerpt%%", "x", "y"), None);
    }

    #[test]
    fn templates() {
        assert_eq!(template_name("page-contact.php"), "page-contact");
        assert_eq!(template_name("templates/full-width.php"), "full-width");
    }

    #[test]
    fn statuses() {
        let mut item = Item::default();
        for (wp, ours) in [
            ("publish", "published"),
            ("draft", "draft"),
            ("pending", "draft"),
            ("private", "draft"),
        ] {
            item.status = wp.into();
            assert!(
                matches!(plan(&item), Plan::Import { status, .. } if status == ours),
                "{wp}"
            );
        }
        item.status = "trash".into();
        assert!(matches!(plan(&item), Plan::Skip(_)));
        item.status = "publish".into();
        item.post_password = "secret".into();
        assert!(matches!(
            plan(&item),
            Plan::Import {
                status: "draft",
                ..
            }
        ));
    }
}
