//! Block templates and parts → JSON templates of converted sections
//! (E16b-04, `docs/migration/themes.md` §2.2).
//!
//! `wp:pattern` blocks are inlined first (their PHP evaluated statically,
//! [`crate::php`]). Then each top-level block of a template becomes one
//! section:
//!
//! - `core/template-part` → the part's `wp-header` or `wp-footer` (its id is
//!   the part's slug, so a part shared by templates is one part in the
//!   visual editor), or a `wp-group` for other areas;
//! - a group that wraps the page (`tagName: main`) or that holds blocks only
//!   a page context can render is flattened: its children become sections;
//!   a group of text and post-meta blocks ("Written by … in …") becomes one
//!   `wp-post-meta`;
//! - `core/query` → `wp-query` (follows the page: archives, the blog),
//!   `wp-search-results` (on the search template) or `wp-latest` (a fixed
//!   list);
//! - the post blocks → `wp-post-title`, `-featured-image`, `-content`,
//!   `-meta`, `-terms`, `-navigation`; `core/comments` → `wp-comments`;
//!   `core/query-title`, `core/term-description`;
//! - anything else static → a `wp-group` holding the block as a `tree`
//!   (see `cms_theme::tree`);
//! - a block with no counterpart at all → a `wp-group` holding sanitised
//!   HTML: that section is `legacy` and its template isn't fully mapped.

use std::collections::BTreeMap;

use cms_wp::blocks::{Block, parse_blocks};
use regex::Regex;
use serde_json::{Map, Value as Json, json};

use crate::php::THEME_URI;

/// A converted template.
#[derive(Debug, Clone, Default)]
pub struct TemplateOut {
    /// `{"sections": [...]}`.
    pub json: Json,
    /// Sections that are only sanitised HTML (unmapped blocks).
    pub legacy: Vec<String>,
    /// What was approximated or left out, for the report.
    pub notes: Vec<String>,
}

/// Where a part goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    Header,
    Footer,
    Other,
}

/// A part, converted once ([`convert_part`]).
#[derive(Debug, Clone)]
pub struct PartOut {
    pub area: Area,
    /// The part's `tree`.
    pub tree: Json,
    pub notes: Vec<String>,
}

/// What converting templates needs to look up.
pub struct Ctx<'a> {
    /// Pattern slug → evaluated markup (or why it isn't available).
    pub patterns: &'a BTreeMap<String, Result<String, String>>,
    /// Part slug → the converted part.
    pub parts: &'a BTreeMap<String, PartOut>,
    /// Colour slugs (tree colour keys must name one).
    pub colors: &'a std::collections::BTreeSet<String>,
}

/// Replaces `wp:pattern` blocks with their markup, recursively.
pub fn inline_patterns(
    markup: &str,
    patterns: &BTreeMap<String, Result<String, String>>,
    notes: &mut Vec<String>,
) -> String {
    let re = Regex::new(r#"<!--\s*wp:pattern\s+(\{[^}]*\})\s*/-->"#).expect("static regex");
    let mut out = markup.to_string();
    for _ in 0..8 {
        if !re.is_match(&out) {
            break;
        }
        out = re
            .replace_all(&out, |c: &regex::Captures| {
                let slug = serde_json::from_str::<Json>(&c[1])
                    .ok()
                    .and_then(|v| v["slug"].as_str().map(str::to_string))
                    .unwrap_or_default();
                match patterns.get(&slug) {
                    Some(Ok(m)) => m.clone(),
                    Some(Err(e)) => {
                        notes.push(format!("pattern {slug}: {e}"));
                        String::new()
                    }
                    None => {
                        notes.push(format!("pattern {slug}: not in the theme"));
                        String::new()
                    }
                }
            })
            .into_owned();
    }
    out
}

/// Blocks only a page's context renders (they can't live in a tree).
fn is_dynamic(name: &str) -> bool {
    name.starts_with("core/post-")
        || name.starts_with("core/query")
        || name.starts_with("core/comment")
        || name == "core/comments"
        || name == "core/term-description"
        || name == "core/template-part"
        || name == "core/avatar"
        || name == "core/read-more"
}

fn has_dynamic(b: &Block) -> bool {
    b.name.as_deref().is_some_and(is_dynamic) || b.inner_blocks.iter().any(has_dynamic)
}

/// Every named block under `b` (including `b`).
fn leaves<'a>(b: &'a Block, out: &mut Vec<&'a Block>) {
    if b.name.as_deref() == Some("core/group") {
        for c in &b.inner_blocks {
            leaves(c, out);
        }
    } else if b.name.is_some() {
        out.push(b);
    }
}

fn is_meta(name: &str) -> bool {
    matches!(
        name,
        "core/post-author"
            | "core/post-author-name"
            | "core/post-date"
            | "core/post-terms"
            | "core/paragraph"
    )
}

struct Builder<'a, 'c> {
    template: &'a str,
    ctx: &'a Ctx<'c>,
    sections: Vec<Json>,
    legacy: Vec<String>,
    notes: Vec<String>,
    counts: BTreeMap<String, usize>,
    /// Navigation locations handed out in the current part.
    nav: Vec<&'static str>,
}

impl Builder<'_, '_> {
    fn id(&mut self, kind: &str) -> String {
        let base = kind.trim_start_matches("wp-");
        let n = self.counts.entry(base.to_string()).or_insert(0);
        *n += 1;
        format!("{base}-{n}")
    }

    fn push(&mut self, kind: &str, settings: Json) {
        // Consecutive post navigation links are one section.
        if kind == "wp-post-navigation" && self.sections.last().is_some_and(|s| s["type"] == kind) {
            return;
        }
        let id = self.id(kind);
        let mut s = json!({ "id": id, "type": kind });
        if settings.as_object().is_some_and(|m| !m.is_empty()) {
            s["settings"] = settings;
        }
        self.sections.push(s);
    }

    fn top(&mut self, b: &Block) {
        let Some(name) = b.name.as_deref() else {
            if !b.inner_html.trim().is_empty() {
                self.legacy_html(&b.inner_html, "freeform HTML");
            }
            return;
        };
        match name {
            "core/template-part" => self.part(b),
            "core/group" if b.attrs["tagName"] == "main" => {
                for c in &b.inner_blocks {
                    self.top(c);
                }
            }
            "core/group" if has_dynamic(b) => {
                let mut ls = Vec::new();
                leaves(b, &mut ls);
                let names: Vec<&str> = ls.iter().filter_map(|l| l.name.as_deref()).collect();
                if !names.is_empty() && names.iter().all(|n| *n == "core/post-terms") {
                    self.push("wp-post-terms", json!({}));
                } else if names.iter().all(|n| is_meta(n))
                    && names.iter().any(|n| *n != "core/paragraph")
                {
                    let terms = names.contains(&"core/post-terms");
                    self.push("wp-post-meta", json!({ "show_terms": terms }));
                } else {
                    if group_has_style(b) {
                        self.notes.push(format!(
                            "{}: a group's layout and spacing around dynamic blocks were dropped",
                            self.template
                        ));
                    }
                    for c in &b.inner_blocks {
                        self.top(c);
                    }
                }
            }
            "core/query" => self.query(b),
            "core/query-title" => {
                let kind = if b.attrs["type"] == "search" {
                    "search"
                } else {
                    "archive"
                };
                self.push("wp-query-title", json!({ "kind": kind }));
            }
            "core/term-description" => self.push("wp-term-description", json!({})),
            "core/post-title" => {
                let level = b.attrs["level"].as_i64().unwrap_or(1).clamp(1, 3);
                self.push("wp-post-title", json!({ "level": level.to_string() }));
            }
            "core/post-featured-image" => {
                let aspect = match b.attrs["aspectRatio"].as_str() {
                    Some("3/2") => "3-2",
                    Some("16/9") => "16-9",
                    Some("1") | Some("1/1") => "1-1",
                    _ => "auto",
                };
                self.push("wp-post-featured-image", json!({ "aspect": aspect }));
            }
            "core/post-content" => self.push("wp-post-content", json!({})),
            "core/post-date" | "core/post-author" | "core/post-author-name" => {
                self.push("wp-post-meta", json!({ "show_terms": false }))
            }
            "core/post-terms" => self.push("wp-post-terms", json!({})),
            "core/post-navigation-link" | "core/post-navigation" => {
                self.notes.push(format!(
                    "{}: previous/next post links became a link back to the posts",
                    self.template
                ));
                self.push("wp-post-navigation", json!({}));
            }
            "core/comments" | "core/post-comments-form" | "core/comments-query-loop" => {
                self.notes.push(format!(
                    "{}: comments aren't shown yet (wp-comments keeps their place)",
                    self.template
                ));
                self.push("wp-comments", json!({}));
            }
            "core/pattern" => self.notes.push(format!(
                "{}: an unresolved pattern was left out",
                self.template
            )),
            _ if is_dynamic(name) => {
                self.notes.push(format!(
                    "{}: {name} has no counterpart and was left out",
                    self.template
                ));
            }
            _ => {
                self.nav.clear();
                if let Some(n) = self.node(b) {
                    self.push("wp-group", json!({ "content": [n] }));
                }
            }
        }
    }

    fn part(&mut self, b: &Block) {
        let slug = b.attrs["slug"].as_str().unwrap_or_default().to_string();
        let Some(part) = self.ctx.parts.get(&slug) else {
            self.notes.push(format!(
                "{}: template part {slug:?} isn't in the theme",
                self.template
            ));
            return;
        };
        let kind = match part.area {
            Area::Header => "wp-header",
            Area::Footer => "wp-footer",
            Area::Other => "wp-group",
        };
        let id = if part.area == Area::Other {
            self.id(kind)
        } else {
            slug_id(&slug)
        };
        self.sections
            .push(json!({ "id": id, "type": kind, "settings": { "content": part.tree } }));
    }

    fn node_area(&mut self, b: &Block, area: Area) -> Option<Json> {
        let saved = std::mem::take(&mut self.nav);
        self.nav = match area {
            Area::Header => vec!["secondary", "primary"],
            Area::Footer => vec!["footer-2", "footer"],
            Area::Other => Vec::new(),
        };
        let n = self.node(b);
        self.nav = saved;
        n
    }

    fn query(&mut self, b: &Block) {
        let q = &b.attrs["query"];
        let per_page = q["perPage"].as_i64().unwrap_or(10).clamp(1, 50);
        let mut ls = Vec::new();
        collect_names(b, &mut ls);
        if ls.contains(&"core/post-featured-image".to_string()) {
            self.notes.push(format!(
                "{}: post lists don't show featured images yet",
                self.template
            ));
        }
        if q["inherit"].as_bool().unwrap_or(false) {
            if self.template == "search" {
                self.push("wp-search-results", json!({ "per_page": per_page }));
            } else {
                let columns = b
                    .inner_blocks
                    .iter()
                    .find(|c| c.name.as_deref() == Some("core/post-template"))
                    .and_then(|t| t.attrs["layout"]["columnCount"].as_i64())
                    .unwrap_or(1)
                    .clamp(1, 3);
                self.push(
                    "wp-query",
                    json!({
                        "per_page": per_page,
                        "show_date": ls.contains(&"core/post-date".to_string()),
                        "show_excerpt": ls.iter().any(|n| n == "core/post-excerpt" || n == "core/post-content"),
                        "columns": columns.to_string(),
                    }),
                );
            }
        } else {
            self.push(
                "wp-latest",
                json!({ "count": per_page.min(12), "show_date": ls.contains(&"core/post-date".to_string()) }),
            );
        }
    }

    fn legacy_html(&mut self, html: &str, what: &str) {
        let id = self.id("wp-group");
        self.legacy.push(format!("{id} ({what})"));
        self.sections.push(json!({
            "id": id, "type": "wp-group",
            "settings": { "content": [{ "type": "html", "html": html }] }
        }));
    }

    /// A static block as a tree node; `None` when it has nothing to show.
    fn node(&mut self, b: &Block) -> Option<Json> {
        let Some(name) = b.name.as_deref() else {
            let html = b.inner_html.trim();
            return (!html.is_empty()).then(|| json!({ "type": "html", "html": html }));
        };
        let a = &b.attrs;
        let mut n = match name {
            "core/group" | "core/row" | "core/stack" => {
                let layout = &a["layout"];
                let kind = match layout["type"].as_str() {
                    Some("constrained") => "constrained",
                    Some("flex") if layout["orientation"] == "vertical" => "stack",
                    Some("flex") => "row",
                    Some("grid") => "grid",
                    _ => "flow",
                };
                let mut g = json!({ "type": "group", "layout": kind });
                if let Some(tag) = a["tagName"]
                    .as_str()
                    .filter(|t| ["section", "header", "footer", "aside"].contains(t))
                {
                    g["tag"] = json!(tag);
                }
                if let Some(j) = layout["justifyContent"].as_str() {
                    g["justify"] = json!(match j {
                        "left" => "start",
                        "right" => "end",
                        "center" => "center",
                        _ => "space-between",
                    });
                }
                if layout["flexWrap"] == "nowrap" {
                    g["wrap"] = json!(false);
                }
                if let Some(v) = layout["verticalAlignment"].as_str() {
                    g["valign"] = json!(match v {
                        "top" => "top",
                        "bottom" => "bottom",
                        "stretch" => "stretch",
                        _ => "center",
                    });
                }
                if let Some(c) = layout["columnCount"].as_i64() {
                    g["columns"] = json!(c.clamp(1, 6));
                }
                let kids = self.children(b);
                g["children"] = Json::Array(kids);
                g
            }
            "core/columns" => {
                let kids = self.children(b);
                json!({ "type": "columns", "children": kids })
            }
            "core/column" => {
                let kids = self.children(b);
                let mut c = json!({ "type": "column", "children": kids });
                if let Some(w) = a["width"].as_str().filter(|w| w.ends_with('%')) {
                    c["width"] = json!(w);
                }
                if let Some(v) = a["verticalAlignment"].as_str() {
                    c["valign"] = json!(if v == "bottom" {
                        "bottom"
                    } else if v == "top" {
                        "top"
                    } else {
                        "center"
                    });
                }
                c
            }
            "core/heading" => {
                let level = a["level"].as_i64().unwrap_or(2).clamp(1, 6);
                let html = inner_of(&b.inner_html, &format!("h{level}"));
                let mut h = json!({ "type": "heading", "level": level, "html": html });
                text_align(a, &mut h);
                h
            }
            "core/paragraph" => {
                let html = inner_of(&b.inner_html, "p");
                if html.trim().is_empty() {
                    return None;
                }
                let mut p = json!({ "type": "paragraph", "html": html });
                text_align(a, &mut p);
                p
            }
            "core/list" => {
                let items: Vec<Json> = b
                    .inner_blocks
                    .iter()
                    .map(|li| Json::from(inner_of(&li.full_html(), "li")))
                    .collect();
                json!({ "type": "list", "ordered": a["ordered"].as_bool().unwrap_or(false), "items": items })
            }
            "core/quote" | "core/pullquote" => {
                let html = b.full_html();
                let text = Regex::new(r"(?s)<p[^>]*>(.*?)</p>")
                    .expect("static regex")
                    .captures_iter(&html)
                    .map(|c| c[1].to_string())
                    .collect::<Vec<_>>()
                    .join("<br>");
                let cite = Regex::new(r"(?s)<cite[^>]*>(.*?)</cite>")
                    .expect("static regex")
                    .captures(&html)
                    .map(|c| c[1].to_string());
                json!({ "type": "quote", "html": text, "cite": cite })
            }
            "core/image" => {
                let src = attr_of(&b.inner_html, "img", "src").unwrap_or_default();
                if src.starts_with(THEME_URI) || !cms_theme::site_path(&src) {
                    self.notes.push(format!(
                        "{}: image {} wasn't reused (theme and remote images need a licence check; upload your own)",
                        self.template,
                        if src.starts_with(THEME_URI) { src.replacen(THEME_URI, "theme:", 1) } else { src.clone() }
                    ));
                    return None;
                }
                let alt = attr_of(&b.inner_html, "img", "alt").unwrap_or_default();
                json!({ "type": "image", "src": src, "alt": alt })
            }
            "core/buttons" => {
                let kids: Vec<Json> = b.inner_blocks.iter().filter_map(|c| self.node(c)).collect();
                json!({ "type": "buttons", "children": kids })
            }
            "core/button" => {
                let html = b.full_html();
                let text = strip_tags(&inner_of(&html, "a"));
                let href = attr_of(&html, "a", "href")
                    .filter(|h| safe_href(h))
                    .unwrap_or_else(|| "#".into());
                let outline = a["className"]
                    .as_str()
                    .is_some_and(|c| c.contains("is-style-outline"));
                json!({ "type": "button", "text": text, "href": href, "variant": if outline { "outline" } else { "fill" } })
            }
            "core/site-title" => {
                json!({ "type": "site-title", "level": a["level"].as_i64().unwrap_or(1).clamp(0, 6), "link": a["isLink"].as_bool().unwrap_or(true) })
            }
            "core/site-tagline" => json!({ "type": "site-tagline" }),
            "core/site-logo" => {
                self.notes.push(format!(
                    "{}: the site logo was left out (wordrust has no site logo setting yet)",
                    self.template
                ));
                return None;
            }
            "core/navigation" => {
                let location = self.nav.pop().unwrap_or("primary");
                let static_links: Vec<String> = b
                    .inner_blocks
                    .iter()
                    .filter(|c| c.name.as_deref() == Some("core/navigation-link"))
                    .filter_map(|c| c.attrs["label"].as_str().map(str::to_string))
                    .collect();
                if !static_links.is_empty() {
                    self.notes.push(format!(
                        "menu {location}: the theme's sample links ({}) weren't kept; assign a menu to “{location}”",
                        static_links.join(", ")
                    ));
                }
                let orientation = if a["layout"]["orientation"] == "vertical" {
                    "vertical"
                } else {
                    "horizontal"
                };
                let label = match location {
                    "primary" => "Main",
                    "secondary" => "Secondary",
                    "footer" => "Footer",
                    _ => "Footer, more",
                };
                json!({ "type": "navigation", "location": location, "orientation": orientation, "label": label })
            }
            "core/search" => json!({
                "type": "search",
                "label": a["label"].as_str().unwrap_or("Search"),
                "button": a["buttonText"].as_str().unwrap_or("Search"),
            }),
            "core/spacer" => {
                let h = a["height"]
                    .as_str()
                    .and_then(|h| h.strip_prefix("var:preset|spacing|"))
                    .map(str::to_string);
                json!({ "type": "spacer", "height": h })
            }
            "core/separator" => json!({ "type": "separator" }),
            "core/html" => json!({ "type": "html", "html": b.inner_html }),
            other => {
                self.notes
                    .push(format!("{}: {other} kept as sanitised HTML", self.template));
                json!({ "type": "html", "html": b.full_html() })
            }
        };
        style(a, &mut n, self.ctx.colors);
        Some(n)
    }

    fn children(&mut self, b: &Block) -> Vec<Json> {
        b.inner_blocks.iter().filter_map(|c| self.node(c)).collect()
    }
}

fn collect_names(b: &Block, out: &mut Vec<String>) {
    if let Some(n) = &b.name {
        out.push(n.clone());
    }
    for c in &b.inner_blocks {
        collect_names(c, out);
    }
}

fn group_has_style(b: &Block) -> bool {
    b.attrs.get("style").is_some_and(|s| !s.is_null()) || b.attrs.get("backgroundColor").is_some()
}

/// A part slug as a section id.
fn slug_id(slug: &str) -> String {
    let s: String = slug
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-');
    if s.is_empty() {
        "part".into()
    } else {
        s.chars().take(60).collect()
    }
}

fn text_align(a: &Json, n: &mut Json) {
    if let Some(al) = a["textAlign"].as_str().or_else(|| a["align"].as_str()) {
        let v = match al {
            "center" => "center",
            "right" => "right",
            "left" => "left",
            "wide" => "wide",
            "full" => "full",
            _ => return,
        };
        n["align"] = json!(v);
    }
}

/// `var:preset|spacing|50` → `50`.
fn space_token(v: &Json) -> Option<String> {
    v.as_str()?
        .strip_prefix("var:preset|spacing|")
        .map(str::to_string)
}

/// Spacing, colours and font size from a block's attributes.
fn style(a: &Json, n: &mut Json, colors: &std::collections::BTreeSet<String>) {
    let kind = n["type"].as_str().unwrap_or_default().to_string();
    let styled = !matches!(kind.as_str(), "html" | "spacer" | "column" | "button");
    if !styled {
        return;
    }
    if n.get("align").is_none()
        && let Some(al) = a["align"]
            .as_str()
            .filter(|al| ["wide", "full"].contains(al))
    {
        n["align"] = json!(al);
    }
    for key in ["padding", "margin"] {
        let sides = &a["style"]["spacing"][key];
        let mut out = Map::new();
        for side in ["top", "right", "bottom", "left"] {
            if let Some(t) = space_token(&sides[side]) {
                out.insert(side.to_string(), json!(t));
            }
        }
        if !out.is_empty() {
            n[key] = Json::Object(out);
        }
    }
    if let Some(g) = space_token(&a["style"]["spacing"]["blockGap"]) {
        n["gap"] = json!(g);
    }
    let color = |v: &Json| -> Option<String> {
        let s = v.as_str()?;
        let slug = s.strip_prefix("var:preset|color|").unwrap_or(s);
        colors.contains(slug).then(|| slug.to_string())
    };
    if let Some(c) =
        color(&a["backgroundColor"]).or_else(|| color(&a["style"]["color"]["background"]))
    {
        n["background"] = json!(c);
    }
    if let Some(c) = color(&a["textColor"]).or_else(|| color(&a["style"]["color"]["text"])) {
        n["color"] = json!(c);
    }
    if let Some(f) = a["fontSize"]
        .as_str()
        .filter(|f| f.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
    {
        n["font_size"] = json!(f);
    }
}

/// The inner HTML of the first `<tag …>…</tag>` in `html`.
fn inner_of(html: &str, tag: &str) -> String {
    let re = Regex::new(&format!(r"(?s)<{tag}\b[^>]*>(.*)</{tag}>")).expect("tag regex");
    re.captures(html)
        .map(|c| c[1].trim().to_string())
        .unwrap_or_default()
}

fn attr_of(html: &str, tag: &str, attr: &str) -> Option<String> {
    let re = Regex::new(&format!(r#"(?s)<{tag}\b[^>]*\s{attr}="([^"]*)""#)).expect("attr regex");
    re.captures(html).map(|c| c[1].replace("&amp;", "&"))
}

fn strip_tags(s: &str) -> String {
    Regex::new(r"<[^>]*>")
        .expect("static regex")
        .replace_all(s, "")
        .trim()
        .to_string()
}

fn safe_href(h: &str) -> bool {
    let l = h.to_ascii_lowercase();
    (h.starts_with('/') && !h.starts_with("//"))
        || h.starts_with('#')
        || l.starts_with("https://")
        || l.starts_with("http://")
        || l.starts_with("mailto:")
}

/// Converts a part (`parts/<slug>.html`) once: its tree and its notes.
pub fn convert_part(slug: &str, area: Area, markup: &str, ctx: &Ctx) -> PartOut {
    let mut notes = Vec::new();
    let markup = inline_patterns(markup, ctx.patterns, &mut notes);
    let mut b = Builder {
        template: slug,
        ctx,
        sections: Vec::new(),
        legacy: Vec::new(),
        notes,
        counts: BTreeMap::new(),
        nav: Vec::new(),
    };
    let mut tree = Vec::new();
    for c in parse_blocks(&markup) {
        if c.name.is_none() && c.inner_html.trim().is_empty() {
            continue;
        }
        if let Some(n) = b.node_area(&c, area) {
            tree.push(n);
        }
    }
    b.notes.sort();
    b.notes.dedup();
    PartOut {
        area,
        tree: Json::Array(tree),
        notes: b.notes,
    }
}

/// Converts template `name`'s markup.
pub fn convert(name: &str, markup: &str, ctx: &Ctx) -> TemplateOut {
    let mut notes = Vec::new();
    let markup = inline_patterns(markup, ctx.patterns, &mut notes);
    let mut b = Builder {
        template: name,
        ctx,
        sections: Vec::new(),
        legacy: Vec::new(),
        notes,
        counts: BTreeMap::new(),
        nav: Vec::new(),
    };
    for block in parse_blocks(&markup) {
        if block.name.is_none() && block.inner_html.trim().is_empty() {
            continue;
        }
        b.top(&block);
    }
    b.notes.sort();
    b.notes.dedup();
    TemplateOut {
        json: json!({ "sections": b.sections }),
        legacy: b.legacy,
        notes: b.notes,
    }
}

/// The wordrust template a WordPress template becomes, or `None` when it
/// isn't routed (§2.2's table). `custom` names the theme's custom templates
/// (`page-no-title` for pages → `page.no-title`).
pub fn target_name(wp: &str, custom: &BTreeMap<String, String>) -> Option<String> {
    if let Some(post_type) = custom.get(wp) {
        let base = if post_type == "post" {
            "article"
        } else {
            "page"
        };
        let variant = wp.strip_prefix(&format!("{post_type}-")).unwrap_or(wp);
        return Some(format!("{base}.{variant}"));
    }
    Some(match wp {
        "index" => "index".into(),
        "home" => "home".into(),
        "front-page" => "front-page".into(),
        "single" | "single-post" => "article".into(),
        "page" => "page".into(),
        "archive" => "archive".into(),
        "category" | "tag" | "taxonomy" => "archive.terms".into(),
        "search" => "search".into(),
        "404" => "404".into(),
        _ => return None,
    })
}
