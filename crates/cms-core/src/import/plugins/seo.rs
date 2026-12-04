//! Yoast SEO and Rank Math (E16c-04, `docs/migration/plugins.md` §6.3).
//!
//! Per item: the SEO title and description go to the core types'
//! `seo_title` and `seo_description` (template variables translated to
//! what they mean for that item, as the plugin would have rendered them,
//! [`expand`]); `noindex` to `noindex`; everything else (canonical, robots
//! flags, focus keyphrase, Open Graph and Twitter values, breadcrumb title,
//! primary term) into an `seo` object in the item's `ext` tail.
//!
//! Site level: the per-type title and description templates go to the
//! `seo.templates` setting (variables translated to minijinja), with the
//! separator. Yoast's indexable tables are derived caches and skipped.

use std::collections::BTreeMap;

use cms_wp::dump::Dump;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{Item, php_json};

/// SEO for one WordPress post.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemSeo {
    /// `seo_title`, `seo_description`, `noindex`.
    pub fields: Map<String, Value>,
    /// The `seo` object for `ext`.
    pub ext: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Seo {
    /// WordPress post id → its SEO.
    pub items: BTreeMap<u64, ItemSeo>,
    /// The `seo.templates` setting: `{separator, types: {type: {title, description}}}`.
    pub settings: Value,
    /// Meta keys the importer consumes (the mapping plan skips them).
    pub keys: Vec<String>,
    #[serde(skip)]
    pub report: Vec<Item>,
}

/// Yoast's separator names.
fn separator(name: &str) -> &str {
    match name {
        "sc-dash" => "-",
        "sc-ndash" => "–",
        "sc-mdash" => "—",
        "sc-middot" => "·",
        "sc-bull" => "•",
        "sc-star" => "*",
        "sc-pipe" => "|",
        "sc-tilde" => "~",
        "sc-laquo" => "«",
        "sc-raquo" => "»",
        "sc-lt" => "<",
        "sc-gt" => ">",
        other => other,
    }
}

/// Variables → minijinja (for the site templates). Unknown ones are kept as
/// they are and listed.
pub fn to_template(t: &str, unknown: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mut rest = t;
    let map = |v: &str| -> Option<&'static str> {
        Some(match v {
            "title" => "{{ object.title }}",
            "sitename" | "sitetitle" => "{{ site.title }}",
            "sitedesc" => "{{ site.tagline }}",
            "sep" => "{{ seo.separator }}",
            "excerpt" | "excerpt_only" => "{{ object.excerpt }}",
            "category" | "primary_category" => "{{ object.category }}",
            "page" | "pagenumber" => "",
            "term_title" => "{{ term.name }}",
            "searchphrase" | "search_query" => "{{ search }}",
            _ => return None,
        })
    };
    while !rest.is_empty() {
        // Yoast %%var%%, Rank Math %var%.
        let (open, close) = if rest.starts_with("%%") {
            ("%%", "%%")
        } else if rest.starts_with('%') {
            ("%", "%")
        } else {
            ("", "")
        };
        if !open.is_empty()
            && let Some(end) = rest[open.len()..].find(close)
        {
            let var = &rest[open.len()..open.len() + end];
            if !var.is_empty() && var.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                match map(var) {
                    Some(r) => out.push_str(r),
                    None => {
                        unknown.push(var.to_string());
                        out.push_str(&rest[..open.len() * 2 + end]);
                    }
                }
                rest = &rest[open.len() * 2 + end..];
                continue;
            }
        }
        let c = rest.chars().next().expect("non-empty");
        if c == '{' {
            out.push_str(&super::template_literal("{"));
        } else {
            out.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Expands variables for one item, as the plugin would have rendered them.
pub fn expand(
    t: &str,
    title: &str,
    site: &str,
    sep: &str,
    excerpt: &str,
    category: &str,
) -> String {
    let mut unknown = Vec::new();
    let tpl = to_template(t, &mut unknown);
    tpl.replace("{{ object.title }}", title)
        .replace("{{ site.title }}", site)
        .replace("{{ seo.separator }}", sep)
        .replace("{{ object.excerpt }}", excerpt)
        .replace("{{ object.category }}", category)
        .replace("{{ site.tagline }}", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reads Yoast and Rank Math data for posts of `post_types` (WordPress
/// types that are imported).
pub fn read(dump: &Dump) -> Seo {
    let mut out = Seo::default();
    let site = dump.option("blogname").unwrap_or_default().to_string();
    let titles = dump
        .option("wpseo_titles")
        .and_then(php_json)
        .unwrap_or(Value::Null);
    let rank = dump
        .option("rank-math-options-titles")
        .and_then(php_json)
        .unwrap_or(Value::Null);
    let yoast_sep = separator(titles["separator"].as_str().unwrap_or("sc-dash")).to_string();
    let rank_sep = rank["title_separator"].as_str().unwrap_or("-").to_string();

    // Names of the posts and terms the variables need.
    let posts: BTreeMap<u64, &cms_wp::dump::Row> = dump
        .rows("posts")
        .iter()
        .filter_map(|r| Some((r.get("ID")?.as_deref()?.parse().ok()?, r)))
        .collect();
    let term_names: BTreeMap<String, String> = dump
        .rows("terms")
        .iter()
        .filter_map(|r| Some((r.get("term_id")?.clone()?, r.get("name")?.clone()?)))
        .collect();

    let yoast_keys = [
        "_yoast_wpseo_title",
        "_yoast_wpseo_metadesc",
        "_yoast_wpseo_canonical",
        "_yoast_wpseo_meta-robots-noindex",
        "_yoast_wpseo_meta-robots-nofollow",
        "_yoast_wpseo_meta-robots-adv",
        "_yoast_wpseo_focuskw",
        "_yoast_wpseo_opengraph-title",
        "_yoast_wpseo_opengraph-description",
        "_yoast_wpseo_opengraph-image",
        "_yoast_wpseo_opengraph-image-id",
        "_yoast_wpseo_twitter-title",
        "_yoast_wpseo_twitter-description",
        "_yoast_wpseo_twitter-image",
        "_yoast_wpseo_bctitle",
        "_yoast_wpseo_primary_category",
        "_yoast_wpseo_schema_page_type",
        "_yoast_wpseo_schema_article_type",
    ];
    let rank_keys = [
        "rank_math_title",
        "rank_math_description",
        "rank_math_canonical_url",
        "rank_math_robots",
        "rank_math_focus_keyword",
        "rank_math_facebook_title",
        "rank_math_facebook_description",
        "rank_math_facebook_image",
        "rank_math_twitter_title",
        "rank_math_twitter_description",
        "rank_math_breadcrumb_title",
        "rank_math_primary_category",
        "rank_math_rich_snippet",
    ];
    out.keys = yoast_keys
        .iter()
        .chain(rank_keys.iter())
        .map(|k| k.to_string())
        .collect();

    for (id, meta) in dump.postmeta() {
        let get = |k: &str| meta.iter().find(|(mk, _)| mk == k).map(|(_, v)| v.as_str());
        let has_yoast = meta
            .iter()
            .any(|(k, _)| k.starts_with("_yoast_wpseo_") && yoast_keys.contains(&k.as_str()));
        let has_rank = meta.iter().any(|(k, _)| rank_keys.contains(&k.as_str()));
        if !has_yoast && !has_rank {
            continue;
        }
        let post = posts.get(&id);
        let title = post
            .and_then(|p| p.get("post_title").cloned().flatten())
            .unwrap_or_default();
        let excerpt = post
            .and_then(|p| p.get("post_excerpt").cloned().flatten())
            .unwrap_or_default();
        let primary =
            get("_yoast_wpseo_primary_category").or_else(|| get("rank_math_primary_category"));
        let category = primary
            .and_then(|t| term_names.get(t))
            .cloned()
            .unwrap_or_default();
        let mut seo = ItemSeo::default();
        let (plugin, sep) = if has_yoast {
            ("yoast", yoast_sep.as_str())
        } else {
            ("rank-math", rank_sep.as_str())
        };
        let mut take = |field: &str, v: Option<&str>| {
            if let Some(v) = v.filter(|v| !v.trim().is_empty()) {
                let text = expand(v, &title, &site, sep, &excerpt, &category);
                seo.fields.insert(field.into(), json!(text));
            }
        };
        take(
            "seo_title",
            get("_yoast_wpseo_title").or_else(|| get("rank_math_title")),
        );
        take(
            "seo_description",
            get("_yoast_wpseo_metadesc").or_else(|| get("rank_math_description")),
        );
        let robots: Vec<String> = match get("rank_math_robots").and_then(php_json) {
            Some(Value::Array(a)) => a
                .into_iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            Some(Value::Object(m)) => m
                .values()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        };
        if get("_yoast_wpseo_meta-robots-noindex") == Some("1")
            || robots.iter().any(|r| r == "noindex")
        {
            seo.fields.insert("noindex".into(), json!(true));
        }
        if get("_yoast_wpseo_meta-robots-nofollow") == Some("1")
            || robots.iter().any(|r| r == "nofollow")
        {
            seo.ext.insert("nofollow".into(), json!(true));
        }
        for (key, name) in [
            ("_yoast_wpseo_canonical", "canonical"),
            ("rank_math_canonical_url", "canonical"),
            ("_yoast_wpseo_focuskw", "focus_keyphrase"),
            ("rank_math_focus_keyword", "focus_keyphrase"),
            ("_yoast_wpseo_opengraph-title", "og_title"),
            ("rank_math_facebook_title", "og_title"),
            ("_yoast_wpseo_opengraph-description", "og_description"),
            ("rank_math_facebook_description", "og_description"),
            ("_yoast_wpseo_twitter-title", "twitter_title"),
            ("rank_math_twitter_title", "twitter_title"),
            ("_yoast_wpseo_twitter-description", "twitter_description"),
            ("rank_math_twitter_description", "twitter_description"),
            ("_yoast_wpseo_bctitle", "breadcrumb_title"),
            ("rank_math_breadcrumb_title", "breadcrumb_title"),
            ("_yoast_wpseo_schema_page_type", "schema_type"),
            ("_yoast_wpseo_schema_article_type", "schema_type"),
            ("rank_math_rich_snippet", "schema_type"),
            ("_yoast_wpseo_opengraph-image", "og_image_url"),
            ("rank_math_facebook_image", "og_image_url"),
        ] {
            if let Some(v) = get(key).filter(|v| !v.trim().is_empty()) {
                seo.ext.insert(name.into(), json!(v));
            }
        }
        if !category.is_empty() {
            seo.ext.insert("primary_term".into(), json!(category));
        }
        let shown = seo
            .fields
            .keys()
            .chain(seo.ext.keys())
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        out.report.push(Item::mapped(
            plugin,
            format!("SEO of post {id} ({title})"),
            format!("fields and ext.seo: {shown}"),
        ));
        out.items.insert(id, seo);
    }

    // Site-level templates.
    let mut unknown = Vec::new();
    let mut types = Map::new();
    for (k, v) in titles.as_object().into_iter().flatten() {
        let Some(v) = v.as_str() else { continue };
        if let Some(ty) = k.strip_prefix("title-") {
            types.entry(ty).or_insert_with(|| json!({}))["title"] =
                json!(to_template(v, &mut unknown));
            out.report.push(Item::mapped(
                "yoast",
                format!("title template for {ty}"),
                "seo.templates",
            ));
        } else if let Some(ty) = k.strip_prefix("metadesc-") {
            types.entry(ty).or_insert_with(|| json!({}))["description"] =
                json!(to_template(v, &mut unknown));
            out.report.push(Item::mapped(
                "yoast",
                format!("description template for {ty}"),
                "seo.templates",
            ));
        }
    }
    for (k, v) in rank.as_object().into_iter().flatten() {
        let Some(v) = v.as_str() else { continue };
        if let Some(ty) = k.strip_prefix("pt_").and_then(|r| r.strip_suffix("_title")) {
            types.entry(ty).or_insert_with(|| json!({}))["title"] =
                json!(to_template(v, &mut unknown));
            out.report.push(Item::mapped(
                "rank-math",
                format!("title template for {ty}"),
                "seo.templates",
            ));
        } else if let Some(ty) = k
            .strip_prefix("pt_")
            .and_then(|r| r.strip_suffix("_description"))
        {
            types.entry(ty).or_insert_with(|| json!({}))["description"] =
                json!(to_template(v, &mut unknown));
            out.report.push(Item::mapped(
                "rank-math",
                format!("description template for {ty}"),
                "seo.templates",
            ));
        }
    }
    unknown.sort();
    unknown.dedup();
    for u in unknown {
        out.report.push(Item::reported(
            "yoast",
            format!("template variable {u}"),
            "no counterpart: kept literally",
        ));
    }
    if titles.is_object() || rank.is_object() {
        out.settings = json!({ "separator": if titles.is_object() { yoast_sep } else { rank_sep }, "types": types });
    }
    for table in [
        "yoast_indexable",
        "yoast_indexable_hierarchy",
        "yoast_seo_links",
    ] {
        if dump.has(table) {
            out.report.push(Item::reported(
                "yoast",
                format!("table {table}"),
                "a derived cache: not imported",
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_translate_and_expand() {
        let mut unknown = Vec::new();
        assert_eq!(
            to_template("%%title%% %%page%% %%sep%% %%sitename%%", &mut unknown),
            "{{ object.title }} {{ seo.separator }} {{ site.title }}"
        );
        assert_eq!(
            to_template("%title% %sep% %sitename%", &mut unknown),
            "{{ object.title }} {{ seo.separator }} {{ site.title }}"
        );
        assert_eq!(
            to_template("100% %%cf_foo%% off", &mut unknown),
            "100% %%cf_foo%% off"
        );
        assert_eq!(unknown, ["cf_foo"]);
        // Template syntax in the source renders as the text it was.
        let t = to_template("{{ 7*7 }}{% if 1 %}%%sep%%", &mut unknown);
        let env = minijinja::Environment::new();
        let out = env
            .render_str(
                &t,
                minijinja::context! { seo => minijinja::context! { separator => "|" } },
            )
            .unwrap();
        assert_eq!(out, "{{ 7*7 }}{% if 1 %}|");
        assert_eq!(
            expand(
                "%%title%% %%sep%% %%sitename%%",
                "Hello",
                "My Site",
                "-",
                "",
                ""
            ),
            "Hello - My Site"
        );
    }
}
