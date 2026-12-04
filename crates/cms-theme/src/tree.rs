//! `tree` settings (E16b-03): a validated block tree a section renders with
//! the `snippet:tree` recursion. Converted WordPress themes keep their nested
//! layout (headers, footers, static groups) as declared data this way,
//! instead of as `legacy-html`: the visual editor can still style the
//! section, the agent can still regenerate it, and nothing in it is markup
//! the theme didn't vet.
//!
//! The vocabulary is closed. Every node is `{"type": …}` plus its own keys;
//! anything else fails the load, naming the node by its path:
//!
//! | type | keys |
//! |---|---|
//! | `group` | `tag` (div, section, header, footer, aside), `layout` (flow, constrained, row, stack, grid), `justify`, `valign`, `wrap`, `columns` (grid, 1–6), plus the style keys; `children` |
//! | `columns` / `column` | style keys; `column` also `width` (`"40%"`) and `valign`; `children` |
//! | `heading` | `level` (1–6), `html`, `align`, style keys |
//! | `paragraph` | `html`, `align`, style keys |
//! | `list` | `ordered`, `items` (`html` each) |
//! | `quote` | `html`, `cite` |
//! | `image` | `src` (a site path or `/_theme/` asset), `alt`, `aspect` (auto, 1/1, 3/2, 4/3, 16/9) |
//! | `buttons` / `button` | `button`: `text`, `href`, `variant` (fill, outline) |
//! | `site-title` | `level` (0–6; 0 is a `<p>`), `link` |
//! | `site-tagline` | — |
//! | `navigation` | `location` (a menu location), `orientation` (horizontal, vertical), `label` |
//! | `search` | `label`, `button` |
//! | `spacer` | `height` (a `space` token) |
//! | `separator` | — |
//! | `html` | `html`: sanitised legacy markup (counted as unmapped by the converter) |
//!
//! Style keys: `align` (none, wide, full, left, center, right),
//! `padding`/`margin` (`{top, right, bottom, left}` of `space` tokens), `gap`
//! (a `space` token), `background` and `color` (colour tokens), `font_size`
//! (a `size` token). They render as classes (`t-pt-50`, `u-bg-base`,
//! `t-fs-large`) the loader generates from the tokens: the page CSP has no
//! `unsafe-inline`, so no node ever gets a `style` attribute.
//!
//! Text is inline HTML sanitised to a small policy (links, emphasis, code,
//! line breaks) when the theme loads.
//!
//! Sections render a tree with the `tree(content, menus)` template function
//! ([`render`]), not a recursive template: nested includes would run into
//! the engine's recursion limit long before a tree's depth limit. The site
//! title, tagline and current path come from the template's `site` and
//! `page`; `menus` maps a menu location to its `navigation.menu@1` result.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::sync::LazyLock;

use serde_json::{Map, Value as Json};

/// Deepest nesting a tree may have.
pub const MAX_DEPTH: usize = 12;
/// Most nodes in one tree.
pub const MAX_NODES: usize = 400;

const STYLE_KEYS: &[&str] = &[
    "align",
    "padding",
    "margin",
    "gap",
    "background",
    "color",
    "font_size",
];

fn keys_for(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "group" => &[
            "tag", "layout", "justify", "valign", "wrap", "columns", "children",
        ],
        "columns" => &["children"],
        "column" => &["width", "valign", "children"],
        "heading" => &["level", "html"],
        "paragraph" => &["html"],
        "list" => &["ordered", "items"],
        "quote" => &["html", "cite"],
        "image" => &["src", "alt", "aspect"],
        "buttons" => &["children"],
        "button" => &["text", "href", "variant"],
        "site-title" => &["level", "link"],
        "site-tagline" => &[],
        "navigation" => &["location", "orientation", "label"],
        "search" => &["label", "button"],
        "spacer" => &["height"],
        "separator" => &[],
        "html" => &["html"],
        _ => return None,
    })
}

static INLINE: LazyLock<ammonia::Builder<'static>> = LazyLock::new(|| {
    let mut b = ammonia::Builder::empty();
    b.add_tags([
        "a", "strong", "em", "b", "i", "br", "code", "span", "sub", "sup", "mark", "s",
    ])
    .add_tag_attributes("a", ["href"])
    .url_schemes(["http", "https", "mailto"].into())
    .url_relative(ammonia::UrlRelative::PassThrough)
    .link_rel(Some("noopener"));
    b
});

static LEGACY: LazyLock<ammonia::Builder<'static>> = LazyLock::new(|| {
    let mut b = ammonia::Builder::default();
    b.url_schemes(["http", "https", "mailto"].into())
        .url_relative(ammonia::UrlRelative::PassThrough)
        .link_rel(Some("noopener"));
    b
});

/// Inline HTML as tree text keeps it.
pub fn sanitize_inline(html: &str) -> String {
    INLINE.clean(html).to_string()
}

/// Checks `tree` and returns it with its text sanitised. `colors` are the
/// theme's colour-token names. Errors name the node (`children[1].children[0]`).
pub fn normalize(tree: &Json, colors: &BTreeSet<String>) -> Result<Json, String> {
    let mut count = 0;
    match tree {
        Json::Null => Ok(Json::Null),
        Json::Array(nodes) => {
            let mut out = Vec::with_capacity(nodes.len());
            for (i, n) in nodes.iter().enumerate() {
                out.push(node(n, &format!("[{i}]"), 0, colors, &mut count)?);
            }
            Ok(Json::Array(out))
        }
        _ => Err("expected a list of nodes".into()),
    }
}

fn token_name(v: &Json) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 64
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

fn one_of(v: &Json, options: &[&str]) -> bool {
    v.as_str().is_some_and(|s| options.contains(&s))
}

fn site_url(v: &str) -> bool {
    crate::safe_url(v)
}

fn node(
    n: &Json,
    at: &str,
    depth: usize,
    colors: &BTreeSet<String>,
    count: &mut usize,
) -> Result<Json, String> {
    let bad = |msg: String| format!("{at}: {msg}");
    if depth > MAX_DEPTH {
        return Err(bad(format!("nested deeper than {MAX_DEPTH}")));
    }
    *count += 1;
    if *count > MAX_NODES {
        return Err(bad(format!("more than {MAX_NODES} nodes")));
    }
    let obj = n
        .as_object()
        .ok_or_else(|| bad("expected an object".into()))?;
    let kind = obj
        .get("type")
        .and_then(Json::as_str)
        .ok_or_else(|| bad("missing \"type\"".into()))?;
    let allowed = keys_for(kind).ok_or_else(|| bad(format!("unknown node type {kind:?}")))?;
    let mut out = Map::new();
    out.insert("type".into(), Json::from(kind));
    for (key, value) in obj {
        if key == "type" {
            continue;
        }
        if !allowed.contains(&key.as_str()) && !STYLE_KEYS.contains(&key.as_str()) {
            return Err(bad(format!("{kind} has no key {key:?}")));
        }
        let checked = match key.as_str() {
            "children" => {
                let list = value
                    .as_array()
                    .ok_or_else(|| bad("children: expected a list".into()))?;
                let mut kids = Vec::with_capacity(list.len());
                for (i, child) in list.iter().enumerate() {
                    let kid = node(
                        child,
                        &format!("{at}.children[{i}]"),
                        depth + 1,
                        colors,
                        count,
                    )?;
                    let kid_kind = kid["type"].as_str().unwrap_or_default();
                    let fits = match kind {
                        "columns" => kid_kind == "column",
                        "buttons" => kid_kind == "button",
                        _ => kid_kind != "column" && kid_kind != "button",
                    };
                    if !fits {
                        return Err(bad(format!("a {kid_kind} can't be inside a {kind}")));
                    }
                    kids.push(kid);
                }
                Json::Array(kids)
            }
            "html" if kind == "html" => {
                let html = value
                    .as_str()
                    .ok_or_else(|| bad("html: expected text".into()))?;
                Json::from(LEGACY.clean(html).to_string())
            }
            "html" | "cite" => {
                let html = value
                    .as_str()
                    .ok_or_else(|| bad(format!("{key}: expected text")))?;
                Json::from(sanitize_inline(html))
            }
            "items" => {
                let list = value
                    .as_array()
                    .ok_or_else(|| bad("items: expected a list".into()))?;
                let mut items = Vec::new();
                for item in list {
                    let html = item
                        .as_str()
                        .ok_or_else(|| bad("items: expected text".into()))?;
                    items.push(Json::from(sanitize_inline(html)));
                }
                Json::Array(items)
            }
            "text" | "alt" | "label" | "button" => {
                let s = value
                    .as_str()
                    .ok_or_else(|| bad(format!("{key}: expected text")))?;
                if s.chars().count() > 500 {
                    return Err(bad(format!("{key}: too long")));
                }
                value.clone()
            }
            "href" | "src" => {
                let s = value
                    .as_str()
                    .ok_or_else(|| bad(format!("{key}: expected a URL")))?;
                if !site_url(s) || (key == "src" && !crate::site_path(s)) {
                    return Err(bad(format!(
                        "{key}: {s:?} isn't allowed (images come from the site itself)"
                    )));
                }
                value.clone()
            }
            "level" => {
                let l = value
                    .as_i64()
                    .ok_or_else(|| bad("level: expected a number".into()))?;
                let min = if kind == "site-title" { 0 } else { 1 };
                if !(min..=6).contains(&l) {
                    return Err(bad(format!("level {l} is out of range")));
                }
                value.clone()
            }
            "columns" => {
                let c = value.as_i64().unwrap_or(0);
                if !(1..=6).contains(&c) {
                    return Err(bad("columns: 1 to 6".into()));
                }
                value.clone()
            }
            "wrap" | "link" | "ordered" => {
                if !value.is_boolean() {
                    return Err(bad(format!("{key}: expected true or false")));
                }
                value.clone()
            }
            "tag" if one_of(value, &["div", "section", "header", "footer", "aside"]) => {
                value.clone()
            }
            "layout" if one_of(value, &["flow", "constrained", "row", "stack", "grid"]) => {
                value.clone()
            }
            "justify" if one_of(value, &["start", "center", "end", "space-between"]) => {
                value.clone()
            }
            "valign" if one_of(value, &["top", "center", "bottom", "stretch"]) => value.clone(),
            "align" if one_of(value, &["none", "wide", "full", "left", "center", "right"]) => {
                value.clone()
            }
            "aspect" if one_of(value, &["auto", "1/1", "3/2", "4/3", "16/9"]) => value.clone(),
            "variant" if one_of(value, &["fill", "outline"]) => value.clone(),
            "orientation" if one_of(value, &["horizontal", "vertical"]) => value.clone(),
            "width" => {
                let w = value.as_str().unwrap_or_default();
                let ok = w
                    .strip_suffix('%')
                    .and_then(|n| n.parse::<f64>().ok())
                    .is_some_and(|n| (0.0..=100.0).contains(&n));
                if !ok {
                    return Err(bad("width: a percentage, e.g. \"40%\"".into()));
                }
                value.clone()
            }
            "location" | "gap" | "font_size" | "height" => {
                token_name(value).ok_or_else(|| bad(format!("{key}: expected a name")))?;
                value.clone()
            }
            "background" | "color" => {
                let name = token_name(value)
                    .ok_or_else(|| bad(format!("{key}: expected a colour token")))?;
                if !colors.contains(name) {
                    return Err(bad(format!("{key}: unknown colour token {name:?}")));
                }
                value.clone()
            }
            "padding" | "margin" => {
                let sides = value
                    .as_object()
                    .ok_or_else(|| bad(format!("{key}: expected {{top, right, bottom, left}}")))?;
                for (side, v) in sides {
                    if !["top", "right", "bottom", "left"].contains(&side.as_str())
                        || token_name(v).is_none()
                    {
                        return Err(bad(format!("{key}.{side}: expected a space token name")));
                    }
                }
                value.clone()
            }
            _ => return Err(bad(format!("{key}: {value} isn't allowed"))),
        };
        out.insert(key.clone(), checked);
    }
    // Every key the node type has is present (templates run with strict
    // undefined): missing ones are null, lists empty, sides all named.
    for key in allowed.iter().chain(STYLE_KEYS) {
        let default = match *key {
            "children" | "items" => Json::Array(Vec::new()),
            _ => Json::Null,
        };
        out.entry(key.to_string()).or_insert(default);
    }
    for key in ["padding", "margin"] {
        if let Some(Json::Object(sides)) = out.get_mut(key) {
            for side in ["top", "right", "bottom", "left"] {
                sides.entry(side).or_insert(Json::Null);
            }
        }
    }
    if let Some(w) = out.get("width").and_then(Json::as_str) {
        out.insert("width".into(), Json::from(snap_width(w)));
    }
    Ok(Json::Object(out))
}

/// Column widths render as classes (`t-w-50`): the nearest of a fixed set.
fn snap_width(w: &str) -> String {
    const STEPS: [u32; 10] = [20, 25, 33, 40, 50, 60, 66, 75, 80, 100];
    let n: f64 = w.trim_end_matches('%').parse().unwrap_or(100.0);
    STEPS
        .iter()
        .min_by(|a, b| {
            (f64::from(**a) - n)
                .abs()
                .total_cmp(&(f64::from(**b) - n).abs())
        })
        .map(u32::to_string)
        .unwrap_or_else(|| "100".into())
}

/// What a tree renders with, from the section's context.
pub struct RenderCtx<'a> {
    pub site_title: &'a str,
    pub tagline: &'a str,
    pub page_path: &'a str,
    /// Location → `{items: [{title, path, children}]}`.
    pub menus: &'a Json,
    /// The section's id, for element ids (`search-<id>`).
    pub section_id: &'a str,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// A URL for an attribute: checked again (it was at load), then escaped.
fn href(v: &str) -> String {
    if site_url(v) { esc(v) } else { "#".into() }
}

fn s<'a>(n: &'a Json, key: &str) -> Option<&'a str> {
    n.get(key).and_then(Json::as_str).filter(|v| !v.is_empty())
}

/// The classes of a node's style keys.
fn style_classes(n: &Json) -> String {
    let mut c = String::new();
    if let Some(a) = s(n, "align").filter(|a| *a != "none") {
        let _ = write!(c, " t-align-{a}");
    }
    for (key, prefix) in [("padding", "p"), ("margin", "m")] {
        for (side, letter) in [("top", "t"), ("right", "r"), ("bottom", "b"), ("left", "l")] {
            if let Some(v) = n.get(key).and_then(|p| s(p, side)) {
                let _ = write!(c, " t-{prefix}{letter}-{v}");
            }
        }
    }
    if let Some(g) = s(n, "gap") {
        let _ = write!(c, " t-gap-{g}");
    }
    if let Some(b) = s(n, "background") {
        let _ = write!(c, " u-bg-{b}");
    }
    if let Some(t) = s(n, "color") {
        let _ = write!(c, " u-text-{t}");
    }
    if let Some(f) = s(n, "font_size") {
        let _ = write!(c, " t-fs-{f}");
    }
    c
}

/// Renders a normalised tree (see [`normalize`]) to HTML.
pub fn render(tree: &Json, cx: &RenderCtx) -> String {
    let mut out = String::new();
    for n in tree.as_array().into_iter().flatten() {
        node_html(n, cx, &mut out, 0);
    }
    out
}

fn children(n: &Json, cx: &RenderCtx, out: &mut String, depth: usize) {
    for c in n
        .get("children")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        node_html(c, cx, out, depth + 1);
    }
}

fn nav_items(items: &Json, cx: &RenderCtx, out: &mut String, depth: usize) {
    for item in items.as_array().into_iter().flatten() {
        let Some(path) = s(item, "path") else {
            continue;
        };
        let current = if path == cx.page_path {
            " aria-current=\"page\""
        } else {
            ""
        };
        let _ = write!(
            out,
            "<li><a href=\"{}\"{current}>{}</a>",
            href(path),
            esc(s(item, "title").unwrap_or_default())
        );
        if depth < 2
            && let Some(kids) = item
                .get("children")
                .filter(|k| k.as_array().is_some_and(|a| !a.is_empty()))
        {
            out.push_str("<ul>");
            nav_items(kids, cx, out, depth + 1);
            out.push_str("</ul>");
        }
        out.push_str("</li>");
    }
}

fn node_html(n: &Json, cx: &RenderCtx, out: &mut String, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let sty = style_classes(n);
    match s(n, "type").unwrap_or_default() {
        "group" => {
            let tag = s(n, "tag")
                .filter(|t| matches!(*t, "section" | "header" | "footer" | "aside"))
                .unwrap_or("div");
            let mut c = format!("t-group t-layout-{}", s(n, "layout").unwrap_or("flow"));
            if let Some(j) = s(n, "justify") {
                let _ = write!(c, " t-justify-{j}");
            }
            if let Some(v) = s(n, "valign") {
                let _ = write!(c, " t-valign-{v}");
            }
            if n.get("wrap") == Some(&Json::Bool(false)) {
                c.push_str(" t-nowrap");
            }
            if let Some(cols) = n.get("columns").and_then(Json::as_i64) {
                let _ = write!(c, " t-cols-{cols}");
            }
            let _ = write!(out, "<{tag} class=\"{c}{sty}\">");
            children(n, cx, out, depth);
            let _ = write!(out, "</{tag}>");
        }
        "columns" => {
            let _ = write!(out, "<div class=\"t-columns{sty}\">");
            children(n, cx, out, depth);
            out.push_str("</div>");
        }
        "column" => {
            let mut c = String::from("t-column");
            if let Some(w) = s(n, "width") {
                let _ = write!(c, " t-w-{w}");
            }
            if let Some(v) = s(n, "valign") {
                let _ = write!(c, " t-valign-{v}");
            }
            let _ = write!(out, "<div class=\"{c}{sty}\">");
            children(n, cx, out, depth);
            out.push_str("</div>");
        }
        "heading" => {
            let l = n
                .get("level")
                .and_then(Json::as_i64)
                .unwrap_or(2)
                .clamp(1, 6);
            let _ = write!(
                out,
                "<h{l} class=\"t-heading{sty}\">{}</h{l}>",
                s(n, "html").unwrap_or_default()
            );
        }
        "paragraph" => {
            let _ = write!(
                out,
                "<p class=\"t-p{sty}\">{}</p>",
                s(n, "html").unwrap_or_default()
            );
        }
        "list" => {
            let tag = if n.get("ordered") == Some(&Json::Bool(true)) {
                "ol"
            } else {
                "ul"
            };
            let _ = write!(out, "<{tag} class=\"t-list{sty}\">");
            for item in n
                .get("items")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
            {
                let _ = write!(out, "<li>{}</li>", item.as_str().unwrap_or_default());
            }
            let _ = write!(out, "</{tag}>");
        }
        "quote" => {
            let _ = write!(
                out,
                "<blockquote class=\"t-quote{sty}\"><p>{}</p>",
                s(n, "html").unwrap_or_default()
            );
            if let Some(c) = s(n, "cite") {
                let _ = write!(out, "<cite>{c}</cite>");
            }
            out.push_str("</blockquote>");
        }
        "image" => {
            let Some(src) = s(n, "src").filter(|v| v.starts_with('/') && !v.starts_with("//"))
            else {
                return;
            };
            let aspect = s(n, "aspect")
                .filter(|a| *a != "auto")
                .map(|a| format!(" t-aspect-{}", a.replace('/', "-")))
                .unwrap_or_default();
            let _ = write!(
                out,
                "<figure class=\"t-image{aspect}{sty}\"><img src=\"{}\" alt=\"{}\" loading=\"lazy\"></figure>",
                href(src),
                esc(s(n, "alt").unwrap_or_default())
            );
        }
        "buttons" => {
            let _ = write!(out, "<div class=\"t-buttons{sty}\">");
            for b in n
                .get("children")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
            {
                let outline = if s(b, "variant") == Some("outline") {
                    " button--outline"
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "<a class=\"button{outline}{}\" href=\"{}\">{}</a>",
                    style_classes(b),
                    href(s(b, "href").unwrap_or("#")),
                    esc(s(b, "text").unwrap_or_default())
                );
            }
            out.push_str("</div>");
        }
        "site-title" => {
            let level = n
                .get("level")
                .and_then(Json::as_i64)
                .unwrap_or(1)
                .clamp(0, 6);
            let tag = if level == 0 {
                "p".to_string()
            } else {
                format!("h{level}")
            };
            let title = esc(cx.site_title);
            let inner = if n.get("link") == Some(&Json::Bool(false)) {
                title
            } else {
                let current = if cx.page_path == "/" {
                    " aria-current=\"page\""
                } else {
                    ""
                };
                format!("<a href=\"/\" rel=\"home\"{current}>{title}</a>")
            };
            let _ = write!(out, "<{tag} class=\"site-title{sty}\">{inner}</{tag}>");
        }
        "site-tagline" => {
            if !cx.tagline.is_empty() {
                let _ = write!(
                    out,
                    "<p class=\"site-tagline{sty}\">{}</p>",
                    esc(cx.tagline)
                );
            }
        }
        "navigation" => {
            let loc = s(n, "location").unwrap_or("primary");
            let Some(items) = cx
                .menus
                .get(loc)
                .and_then(|m| m.get("items"))
                .filter(|i| i.as_array().is_some_and(|a| !a.is_empty()))
            else {
                return;
            };
            let _ = write!(
                out,
                "<nav class=\"t-nav t-nav--{}{sty}\" aria-label=\"{}\"><ul>",
                if s(n, "orientation") == Some("vertical") {
                    "vertical"
                } else {
                    "horizontal"
                },
                esc(s(n, "label").unwrap_or("Menu"))
            );
            nav_items(items, cx, out, 0);
            out.push_str("</ul></nav>");
        }
        "search" => {
            let id = format!("search-{}", esc(cx.section_id));
            let _ = write!(
                out,
                "<form class=\"t-search{sty}\" role=\"search\" action=\"/search\" method=\"get\"><label for=\"{id}\">{}</label><input id=\"{id}\" type=\"search\" name=\"q\" maxlength=\"200\"><button type=\"submit\">{}</button></form>",
                esc(s(n, "label").unwrap_or("Search")),
                esc(s(n, "button").unwrap_or("Search"))
            );
        }
        "spacer" => {
            let h = s(n, "height")
                .map(|h| format!(" t-h-{h}"))
                .unwrap_or_default();
            let _ = write!(
                out,
                "<div class=\"t-spacer{h}\" aria-hidden=\"true\"></div>"
            );
        }
        "separator" => {
            let _ = write!(out, "<hr class=\"t-separator{sty}\">");
        }
        "html" => {
            let _ = write!(
                out,
                "<div class=\"t-html{sty}\">{}</div>",
                s(n, "html").unwrap_or_default()
            );
        }
        _ => {}
    }
}

/// Utility classes tree rendering uses, for a theme's tokens: spacing
/// (`t-pt-50`, `t-mb-30`, `t-gap-20`, `t-h-40`) from `space-*`, sizes
/// (`t-fs-large`) from `size-*`. Colour classes come from
/// [`crate::tokens::utilities`].
pub fn utilities(tokens: &BTreeSet<String>) -> String {
    let mut css = String::new();
    for name in tokens {
        if let Some(n) = name.strip_prefix("space-") {
            for (class, prop) in [
                ("pt", "padding-top"),
                ("pr", "padding-right"),
                ("pb", "padding-bottom"),
                ("pl", "padding-left"),
                ("mt", "margin-top"),
                ("mr", "margin-right"),
                ("mb", "margin-bottom"),
                ("ml", "margin-left"),
                ("gap", "gap"),
                ("h", "height"),
            ] {
                let _ = writeln!(css, ".t-{class}-{n} {{ {prop}: var(--{name}); }}");
            }
        } else if let Some(n) = name.strip_prefix("size-") {
            let _ = writeln!(css, ".t-fs-{n} {{ font-size: var(--{name}); }}");
        }
    }
    css
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn colors() -> BTreeSet<String> {
        ["base".to_string(), "contrast".to_string()].into()
    }

    #[test]
    fn a_header_tree_validates_and_text_is_sanitised() {
        let tree = json!([{
            "type": "group", "tag": "div", "layout": "row", "justify": "space-between", "align": "wide",
            "padding": {"top": "30", "bottom": "30"}, "background": "base",
            "children": [
                {"type": "site-title", "level": 0, "link": true},
                {"type": "navigation", "location": "primary", "orientation": "horizontal"},
                {"type": "paragraph", "html": "Made <script>x()</script>with <a href=\"https://wordpress.org\" onclick=\"y()\">WordPress</a>"}
            ]
        }]);
        let out = normalize(&tree, &colors()).unwrap();
        // Absent keys are null, so templates can test them.
        assert!(out[0]["valign"].is_null());
        assert!(out[0]["padding"]["left"].is_null());
        assert_eq!(out[0]["children"][0]["html"], Json::Null);
        let html = out[0]["children"][2]["html"].as_str().unwrap();
        assert!(
            !html.contains("script") && !html.contains("onclick"),
            "{html}"
        );
        assert!(
            html.contains("<a href=\"https://wordpress.org\" rel=\"noopener\">WordPress</a>"),
            "{html}"
        );
    }

    #[test]
    fn bad_trees_fail_naming_the_node() {
        for (tree, needle) in [
            (json!([{"type": "marquee"}]), "[0]: unknown node type"),
            (
                json!([{"type": "group", "children": [{"type": "button", "text": "x", "href": "/"}]}]),
                "a button can't be inside a group",
            ),
            (
                json!([{"type": "group", "background": "nope"}]),
                "unknown colour token",
            ),
            (
                json!([{"type": "image", "src": "https://cdn.example/x.png"}]),
                "images come from the site itself",
            ),
            (
                json!([{"type": "buttons", "children": [{"type": "button", "href": "javascript:alert(1)"}]}]),
                "[0].children[0]: href",
            ),
            (
                json!([{"type": "group", "style": "color:red"}]),
                "group has no key \"style\"",
            ),
            (
                json!([{"type": "group", "padding": {"top": "1rem; x"}}]),
                "padding.top",
            ),
            (
                json!([{"type": "heading", "level": 9}]),
                "level 9 is out of range",
            ),
            (json!({"type": "group"}), "expected a list"),
        ] {
            let err = normalize(&tree, &colors()).unwrap_err();
            assert!(err.contains(needle), "{tree}: {err}");
        }
        let mut deep = json!({"type": "paragraph", "html": "x"});
        for _ in 0..=MAX_DEPTH {
            deep = json!({"type": "group", "children": [deep]});
        }
        assert!(
            normalize(&json!([deep]), &colors())
                .unwrap_err()
                .contains("deeper")
        );
    }

    #[test]
    fn renders_escaped_with_menus_and_the_current_page() {
        let tree = normalize(
            &json!([{"type": "group", "layout": "row", "padding": {"top": "30"}, "children": [
                {"type": "site-title", "level": 0},
                {"type": "navigation", "location": "primary", "label": "Main <nav>"},
                {"type": "buttons", "children": [{"type": "button", "text": "Go <now>", "href": "/go?a=1&b=2"}]}
            ]}]),
            &colors(),
        )
        .unwrap();
        let menus = json!({"primary": {"items": [
            {"title": "About & us", "path": "/about", "children": [{"title": "Team", "path": "/about/team", "children": []}]}
        ]}});
        let html = render(
            &tree,
            &RenderCtx {
                site_title: "Tom & Jerry's",
                tagline: "",
                page_path: "/about",
                menus: &menus,
                section_id: "header",
            },
        );
        assert_eq!(
            html,
            "<div class=\"t-group t-layout-row t-pt-30\"><p class=\"site-title\"><a href=\"/\" rel=\"home\">Tom &amp; Jerry&#39;s</a></p><nav class=\"t-nav t-nav--horizontal\" aria-label=\"Main &lt;nav&gt;\"><ul><li><a href=\"/about\" aria-current=\"page\">About &amp; us</a><ul><li><a href=\"/about/team\">Team</a></li></ul></li></ul></nav><div class=\"t-buttons\"><a class=\"button\" href=\"/go?a=1&amp;b=2\">Go &lt;now&gt;</a></div></div>"
        );
        // No menu assigned: no empty nav.
        let none = render(
            &tree,
            &RenderCtx {
                site_title: "S",
                tagline: "",
                page_path: "/",
                menus: &json!({}),
                section_id: "h",
            },
        );
        assert!(!none.contains("<nav"));
    }

    #[test]
    fn column_widths_snap() {
        let out = normalize(
            &json!([{"type": "columns", "children": [{"type": "column", "width": "38%"}, {"type": "column", "width": "100%"}]}]),
            &colors(),
        )
        .unwrap();
        assert_eq!(out[0]["children"][0]["width"], "40");
        assert_eq!(out[0]["children"][1]["width"], "100");
    }

    #[test]
    fn utilities_come_from_space_and_size_tokens() {
        let css = utilities(
            &[
                "space-50".to_string(),
                "size-large".to_string(),
                "color-base".to_string(),
            ]
            .into(),
        );
        assert!(css.contains(".t-pt-50 { padding-top: var(--space-50); }"));
        assert!(css.contains(".t-gap-50 { gap: var(--space-50); }"));
        assert!(css.contains(".t-fs-large { font-size: var(--size-large); }"));
        assert!(!css.contains("color-base"));
    }
}
