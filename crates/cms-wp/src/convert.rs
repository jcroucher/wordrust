//! Post content → Tiptap document (content-slice mapping, see
//! `docs/slices/content-slice.md#importer-cms-wp--cms-coreimport`).
//!
//! URLs are left as they were in WordPress; the caller rewrites them with
//! [`crate::rewrite_doc_urls`] once media has been imported. Image nodes
//! carry `wpId` (the WordPress attachment id) when it is known.

use crate::attachments::AttachmentIndex;
use crate::blocks::{Block, MAX_DEPTH, has_blocks, parse_blocks};
use crate::html::{PLACEHOLDER_TAG, first_image, html_text, html_to_blocks, legacy};
use crate::shortcodes::{Shortcode, find_shortcodes};
use crate::warnings::{Warning, Warnings};
use crate::wpautop::wpautop;
use serde_json::{Value, json};
use std::collections::HashMap;

/// What the converter may look up.
#[derive(Clone, Copy)]
pub struct ConvertContext<'a> {
    pub attachments: &'a AttachmentIndex,
    /// The item being converted (for `[gallery]` without ids).
    pub post_id: u64,
    /// Reusable blocks (`wp_block` items): id → saved content, for
    /// `<!-- wp:block {"ref":N} /-->`, which is inlined.
    pub reusable: Option<&'a HashMap<u64, String>>,
}

/// The node a dynamic block becomes: WordPress renders it at view time, so it
/// maps to a theme section with a live query (docs/migration/site.md §5.1
/// rule 4). The importer turns these into the item's `sections` when its type
/// has them, and into a reported placeholder when it doesn't.
pub const DYNAMIC_NODE: &str = "dynamicBlock";

#[derive(Debug, Clone, PartialEq)]
pub struct Converted {
    /// A Tiptap `doc` node.
    pub doc: Value,
    pub warnings: Warnings,
}

/// Converts `content:encoded` of a post or page.
pub fn convert_content(content: &str, ctx: &ConvertContext) -> Converted {
    let mut c = Conv {
        ctx,
        warnings: Warnings::default(),
        inlining: Vec::new(),
    };
    let nodes = if has_blocks(content) {
        let blocks = parse_blocks(content);
        let mut out = Vec::new();
        for b in &blocks {
            c.block(b, &mut out, 0);
        }
        out
    } else {
        c.classic(content, true)
    };
    let mut nodes = nodes;
    if nodes.is_empty() {
        nodes.push(json!({"type": "paragraph"}));
    }
    Converted {
        doc: json!({"type": "doc", "content": nodes}),
        warnings: c.warnings,
    }
}

/// Known oEmbed providers (host suffix → provider slug), for bare URL lines.
const OEMBED: &[(&str, &str)] = &[
    ("youtube.com", "youtube"),
    ("youtu.be", "youtube"),
    ("vimeo.com", "vimeo"),
    ("twitter.com", "twitter"),
    ("x.com", "twitter"),
    ("instagram.com", "instagram"),
    ("soundcloud.com", "soundcloud"),
    ("spotify.com", "spotify"),
    ("flickr.com", "flickr"),
    ("tiktok.com", "tiktok"),
    ("dailymotion.com", "dailymotion"),
    ("ted.com", "ted"),
    ("wordpress.tv", "wordpress-tv"),
    ("reddit.com", "reddit"),
    ("tumblr.com", "tumblr"),
    ("speakerdeck.com", "speaker-deck"),
    ("slideshare.net", "slideshare"),
    ("imgur.com", "imgur"),
    ("mixcloud.com", "mixcloud"),
    ("pinterest.com", "pinterest"),
];

/// Provider slug when `url` is an http(s) URL on a known oEmbed host.
pub fn oembed_provider(url: &str) -> Option<&'static str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest
        .split(['/', '?', '#', ':'])
        .next()?
        .to_ascii_lowercase();
    OEMBED
        .iter()
        .find(|(h, _)| host == *h || host.ends_with(&format!(".{h}")))
        .map(|(_, p)| *p)
}

fn embed(url: &str, provider: Option<&str>) -> Value {
    json!({"type": "embed", "attrs": {"url": url, "provider": provider}})
}

struct Conv<'a> {
    ctx: &'a ConvertContext<'a>,
    warnings: Warnings,
    /// Reusable blocks being inlined (a block that includes itself stops here).
    inlining: Vec<u64>,
}

/// Wrappers whose inner blocks are converted one by one.
const WRAPPERS: &[&str] = &[
    "core/group",
    "core/columns",
    "core/column",
    "core/buttons",
    "core/row",
    "core/stack",
    "core/media-text",
    "core/cover",
    "core/details",
];
/// Blocks converted from their saved HTML.
const HTML_MAPPED: &[&str] = &[
    "core/paragraph",
    "core/heading",
    "core/list",
    "core/list-item",
    "core/quote",
    "core/pullquote",
    "core/verse",
    "core/code",
    "core/preformatted",
    "core/separator",
    "core/image",
    "core/button",
];

/// How the converter treats a block or shortcode; the inventory reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Support {
    /// Becomes native content (rich text nodes, images, galleries, embeds).
    Converted,
    /// Becomes a theme section with a live query (dynamic blocks).
    Section,
    /// Kept as sanitised HTML on purpose (`core/html`), not reported.
    KeptAsHtml,
    /// Has no equivalent and is left out (spacers, more/nextpage markers).
    Dropped,
    /// Kept as a `legacy-html` block and listed in the report.
    Unsupported,
}

/// What `convert_content` does with a block of this name.
pub fn block_support(name: &str) -> Support {
    match name {
        _ if WRAPPERS.contains(&name) || HTML_MAPPED.contains(&name) => Support::Converted,
        "core/gallery" | "core/embed" | "core/shortcode" | "core/freeform" => Support::Converted,
        _ if name.starts_with("core-embed/") => Support::Converted,
        "core/block" | "core/file" | "core/audio" | "core/video" => Support::Converted,
        "core/latest-posts" | "core/categories" | "core/tag-cloud" => Support::Section,
        "core/html" => Support::KeptAsHtml,
        "core/spacer" | "core/more" | "core/nextpage" => Support::Dropped,
        // Monthly archives, a calendar and recent comments have no counterpart
        // yet (comments aren't shown in the MVP): left out, and reported.
        "core/archives" | "core/calendar" | "core/latest-comments" => Support::Dropped,
        _ => Support::Unsupported,
    }
}

/// What `convert_content` does with a shortcode of this tag.
pub fn shortcode_support(tag: &str) -> Support {
    match tag {
        "caption" | "wp_caption" | "gallery" | "embed" | "audio" | "video" | "contact-form-7" => {
            Support::Converted
        }
        _ => Support::Unsupported,
    }
}

impl Conv<'_> {
    fn block(&mut self, b: &Block, out: &mut Vec<Value>, depth: usize) {
        if depth > MAX_DEPTH {
            self.warnings
                .push(Warning::dropped("blocks nested too deeply"));
            return;
        }
        let Some(name) = b.name.as_deref() else {
            // Freeform HTML between blocks: shortcodes run, no autop (WordPress
            // removes wpautop when content has blocks).
            if !b.inner_html.trim().is_empty() {
                out.extend(self.classic(&b.inner_html, false));
            }
            return;
        };
        match name {
            _ if WRAPPERS.contains(&name) => {
                if name == "core/cover"
                    && let Some(url) = b.attr_str("url")
                {
                    out.push(json!({"type": "image", "attrs": {"src": url, "alt": b.attr_str("alt").unwrap_or(""), "wpId": b.attrs.get("id")}}));
                }
                if name == "core/media-text"
                    && let Some(url) = b.attr_str("mediaUrl")
                {
                    out.push(json!({"type": "image", "attrs": {"src": url, "alt": b.attr_str("mediaAlt").unwrap_or(""), "wpId": b.attrs.get("mediaId")}}));
                }
                for inner in &b.inner_blocks {
                    self.block(inner, out, depth + 1);
                }
            }
            _ if HTML_MAPPED.contains(&name) => {
                let mut nodes = self.classic(&b.full_html(), false);
                if name == "core/image"
                    && let (Some(first), Some(id)) =
                        (nodes.first_mut(), b.attrs.get("id").and_then(Value::as_u64))
                    && first["type"] == "image"
                    && first["attrs"].get("wpId").is_none()
                {
                    first["attrs"]["wpId"] = json!(id);
                }
                out.extend(nodes);
            }
            "core/gallery" => out.push(self.block_gallery(b)),
            "core/embed" => out.push(self.block_embed(b, None)),
            _ if name.starts_with("core-embed/") => {
                let provider = name.trim_start_matches("core-embed/");
                out.push(self.block_embed(b, Some(provider)))
            }
            "core/html" => out.push(legacy(&b.full_html(), "block:core/html")),
            "core/shortcode" => out.extend(self.classic(&b.full_html(), true)),
            "core/freeform" => out.extend(self.classic(&b.full_html(), true)),
            "core/spacer" => {}
            "core/more"
            | "core/nextpage"
            | "core/archives"
            | "core/calendar"
            | "core/latest-comments" => {
                self.warnings
                    .push(Warning::dropped(&format!("block:{name}")));
            }
            "core/block" => self.block_reusable(b, out, depth),
            "core/file" => out.extend(self.block_file(b)),
            "core/audio" | "core/video" => {
                let tag = &name[5..];
                match media_from_html(tag, &b.full_html()) {
                    Some(node) => out.push(node),
                    None => {
                        self.warnings.push(Warning::unsupported_block(name));
                        out.push(legacy(&b.full_html(), &format!("block:{name}")));
                    }
                }
            }
            "core/latest-posts" | "core/categories" | "core/tag-cloud" => {
                out.push(dynamic_section(name, &b.attrs))
            }
            _ => {
                self.warnings.push(Warning::unsupported_block(name));
                let html = b.full_html();
                let mut node = legacy(&html, &format!("block:{name}"));
                if html.trim().is_empty() {
                    node["attrs"]["note"] = json!(format!(
                        "The WordPress block {name} had no saved HTML (it was rendered by a plugin)."
                    ));
                }
                out.push(node);
            }
        }
    }

    /// A synced pattern: its content, inlined where it is used.
    fn block_reusable(&mut self, b: &Block, out: &mut Vec<Value>, depth: usize) {
        let id = b.attrs.get("ref").and_then(Value::as_u64);
        let content = id.and_then(|id| self.ctx.reusable?.get(&id));
        match (id, content) {
            (Some(id), Some(content)) if !self.inlining.contains(&id) => {
                self.inlining.push(id);
                for inner in parse_blocks(content) {
                    self.block(&inner, out, depth + 1);
                }
                self.inlining.pop();
            }
            (Some(id), Some(_)) => self.warnings.push(Warning::dropped(&format!(
                "reusable block {id} includes itself"
            ))),
            _ => {
                self.warnings.push(Warning::unsupported_block("core/block"));
                out.push(legacy("", "block:core/block"));
            }
        }
    }

    /// A file download: a paragraph linking the file by its name. The saved
    /// HTML has the file link and a "Download" button to the same file; one
    /// link is enough.
    fn block_file(&mut self, b: &Block) -> Vec<Value> {
        static ANCHOR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r#"(?s)<a\b[^>]*?href="([^"]*)"[^>]*>(.*?)</a>"#)
                .expect("static regex")
        });
        let html = b.full_html();
        let first = ANCHOR.captures(&html);
        let href = first
            .as_ref()
            .map(|c| html_text(&c[1]))
            .or_else(|| b.attr_str("href").map(str::to_string));
        let Some(href) = href.filter(|h| !h.is_empty()) else {
            self.warnings
                .push(Warning::dropped("block:core/file without a file"));
            return Vec::new();
        };
        let text = first
            .map(|c| html_text(&c[2]))
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| href.rsplit('/').next().unwrap_or(&href).to_string());
        vec![
            json!({"type": "paragraph", "content": [{"type": "text", "text": text.trim(),
            "marks": [{"type": "link", "attrs": {"href": href, "target": null, "rel": null}}]}]}),
        ]
    }

    fn block_gallery(&mut self, b: &Block) -> Value {
        let mut images: Vec<Value> = Vec::new();
        for inner in &b.inner_blocks {
            let nodes = self.classic(&inner.full_html(), false);
            for n in nodes.into_iter().filter(|n| n["type"] == "image") {
                let mut img = json!({"src": n["attrs"]["src"], "alt": n["attrs"]["alt"]});
                let wp_id = n["attrs"]
                    .get("wpId")
                    .cloned()
                    .or_else(|| inner.attrs.get("id").cloned());
                if let Some(id) = wp_id {
                    img["wpId"] = id;
                }
                images.push(img);
            }
        }
        // WordPress < 5.9 galleries: ids in attributes, no inner blocks.
        if images.is_empty()
            && let Some(ids) = b.attrs.get("ids").and_then(Value::as_array)
        {
            let ids: Vec<u64> = ids.iter().filter_map(Value::as_u64).collect();
            images = self.gallery_images(&ids);
        }
        let mut node = json!({"type": "gallery", "attrs": {"images": images}});
        if let Some(c) = b.attrs.get("columns").and_then(Value::as_u64) {
            node["attrs"]["columns"] = json!(c);
        }
        node
    }

    fn block_embed(&mut self, b: &Block, provider: Option<&str>) -> Value {
        let url = b
            .attr_str("url")
            .map(str::to_string)
            .unwrap_or_else(|| html_text(&b.full_html()));
        let provider = b
            .attr_str("providerNameSlug")
            .or(provider)
            .or_else(|| oembed_provider(&url));
        embed(&url, provider)
    }

    fn gallery_images(&mut self, ids: &[u64]) -> Vec<Value> {
        let mut out = Vec::new();
        for id in ids {
            match self.ctx.attachments.get(*id) {
                Some(a) => out.push(json!({"src": a.url, "alt": a.alt, "wpId": a.id})),
                None => self.warnings.push(Warning::note(&format!(
                    "gallery image {id} is not in the export"
                ))),
            }
        }
        out
    }

    /// HTML with shortcodes (and, for classic content, bare oEmbed URL lines
    /// and wpautop) → nodes.
    fn classic(&mut self, html: &str, autop: bool) -> Vec<Value> {
        let mut placeholders: Vec<Value> = Vec::new();
        let mut text = self.replace_shortcodes(html, &mut placeholders);
        if autop {
            text = self.replace_embed_lines(&text, &mut placeholders);
            text = wpautop(&text, true);
        }
        html_to_blocks(&text, &placeholders, &mut self.warnings)
    }

    fn placeholder(placeholders: &mut Vec<Value>, node: Value) -> String {
        placeholders.push(node);
        format!(
            "<{PLACEHOLDER_TAG} data-i=\"{}\"></{PLACEHOLDER_TAG}>",
            placeholders.len() - 1
        )
    }

    fn replace_shortcodes(&mut self, html: &str, placeholders: &mut Vec<Value>) -> String {
        let found = find_shortcodes(html);
        if found.is_empty() {
            return html.to_string();
        }
        let mut out = String::with_capacity(html.len());
        let mut last = 0;
        for sc in found {
            out.push_str(&html[last..sc.start]);
            last = sc.end;
            if sc.escaped {
                out.push_str(&sc.source[1..sc.source.len() - 1]);
                continue;
            }
            let node = self.shortcode(&sc);
            out.push_str(&Self::placeholder(placeholders, node));
        }
        out.push_str(&html[last..]);
        out
    }

    fn shortcode(&mut self, sc: &Shortcode) -> Value {
        match sc.tag.as_str() {
            "caption" | "wp_caption" => {
                let content = sc.content.as_deref().unwrap_or("");
                let Some(mut img) = first_image(content) else {
                    self.warnings
                        .push(Warning::note("[caption] without an image"));
                    return Value::Array(self.classic(content, false));
                };
                let caption = match sc.attrs.get("caption") {
                    Some(c) => html_text(c),
                    // Text after the (optionally linked) image.
                    None => html_text(&after_image(content)),
                };
                if !caption.is_empty() {
                    img["attrs"]["caption"] = json!(caption);
                }
                if img["attrs"].get("wpId").is_none()
                    && let Some(id) = sc
                        .attrs
                        .get("id")
                        .and_then(|i| i.strip_prefix("attachment_"))
                        .and_then(|i| i.parse::<u64>().ok())
                {
                    img["attrs"]["wpId"] = json!(id);
                }
                img
            }
            "gallery" => {
                let ids: Vec<u64> = match sc.attrs.get("ids").or_else(|| sc.attrs.get("include")) {
                    Some(list) => list
                        .split(',')
                        .filter_map(|s| s.trim().parse().ok())
                        .collect(),
                    None => self
                        .ctx
                        .attachments
                        .children_of(self.ctx.post_id)
                        .iter()
                        .map(|a| a.id)
                        .collect(),
                };
                let images = self.gallery_images(&ids);
                let mut node = json!({"type": "gallery", "attrs": {"images": images}});
                if let Some(c) = sc
                    .attrs
                    .get("columns")
                    .and_then(|c| c.trim().parse::<u64>().ok())
                {
                    node["attrs"]["columns"] = json!(c);
                }
                node
            }
            "embed" => {
                let url = sc.content.as_deref().unwrap_or("").trim().to_string();
                let provider = oembed_provider(&url);
                embed(&url, provider)
            }
            "audio" | "video" => match media_from_shortcode(sc) {
                Some(node) => node,
                None => self.unsupported_shortcode(sc),
            },
            // A Contact Form 7 form: the theme's form section, once the
            // import knows which form the id became (`cf7` names it).
            "contact-form-7" => match sc
                .attrs
                .get("id")
                .and_then(|i| i.trim().parse::<u64>().ok())
            {
                Some(id) => json!({"type": DYNAMIC_NODE, "attrs": {
                    "block": "contact-form-7", "section": "form", "cf7": id,
                    "settings": {"form": "", "heading": ""}}}),
                None => self.unsupported_shortcode(sc),
            },
            _ => self.unsupported_shortcode(sc),
        }
    }

    /// The shortcode kept as escaped text in a `legacy-html` block, and reported.
    fn unsupported_shortcode(&mut self, sc: &Shortcode) -> Value {
        self.warnings.push(Warning::unsupported_shortcode(&sc.tag));
        let escaped = sc
            .source
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let mut node = legacy(
            &format!("<p>{escaped}</p>"),
            &format!("shortcode:{}", sc.tag),
        );
        node["attrs"]["shortcode"] = json!(sc.source);
        node
    }

    /// WordPress autoembed: a line holding only an oEmbed URL.
    fn replace_embed_lines(&mut self, text: &str, placeholders: &mut Vec<Value>) -> String {
        let mut out = String::with_capacity(text.len());
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
            }
            let t = line.trim();
            let is_url = (t.starts_with("http://") || t.starts_with("https://"))
                && !t.contains(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"');
            match oembed_provider(t).filter(|_| is_url) {
                Some(p) => out.push_str(&Self::placeholder(placeholders, embed(t, Some(p)))),
                None => out.push_str(line),
            }
        }
        out
    }
}

/// `[caption]` content after the leading `<img>` (or `<a><img></a>`).
/// The section a dynamic block becomes, with its settings from the block's attributes.
fn dynamic_section(name: &str, attrs: &Value) -> Value {
    let flag = |k: &str| attrs.get(k).and_then(Value::as_bool).unwrap_or(false);
    let (section, settings) = match name {
        "core/latest-posts" => (
            "latest-posts",
            json!({
                "count": attrs.get("postsToShow").and_then(Value::as_u64).unwrap_or(5).clamp(1, 20),
                "show_dates": flag("displayPostDate"),
            }),
        ),
        "core/categories" => (
            "term-list",
            json!({"taxonomy": "core.category", "style": "list", "show_counts": flag("showPostCounts")}),
        ),
        // The Tag Cloud block can show any taxonomy; categories and tags map.
        _ => {
            let taxonomy = match attrs.get("taxonomy").and_then(Value::as_str) {
                Some("category") => "core.category",
                _ => "core.tag",
            };
            (
                "term-list",
                json!({"taxonomy": taxonomy, "style": "cloud", "show_counts": flag("showTagCounts")}),
            )
        }
    };
    json!({"type": DYNAMIC_NODE, "attrs": {"block": name, "section": section, "settings": settings}})
}

/// `[audio]` / `[video]`: the first media URL among the attributes WordPress
/// reads (`src`, then a file per format), else the enclosed URL.
fn media_from_shortcode(sc: &Shortcode) -> Option<Value> {
    let tag = sc.tag.as_str();
    let keys: &[&str] = if tag == "audio" {
        &["src", "mp3", "m4a", "ogg", "wav", "wma", "flac"]
    } else {
        &["src", "mp4", "m4v", "webm", "ogv", "wmv", "flv", "mov"]
    };
    let src = keys
        .iter()
        .find_map(|k| sc.attrs.get(k).map(str::trim).filter(|v| !v.is_empty()))
        .map(str::to_string)
        .or_else(|| {
            sc.content
                .as_deref()
                .map(str::trim)
                .filter(|c| c.starts_with("http"))
                .map(str::to_string)
        })?;
    let mut attrs = json!({"src": src});
    if tag == "video" {
        for k in ["width", "height"] {
            if let Some(n) = sc.attrs.get(k).and_then(|v| v.trim().parse::<u32>().ok()) {
                attrs[k] = json!(n);
            }
        }
        if let Some(p) = sc.attrs.get("poster").filter(|p| !p.trim().is_empty()) {
            attrs["poster"] = json!(p.trim());
        }
    }
    Some(json!({"type": tag, "attrs": attrs}))
}

/// `core/audio` / `core/video` saved HTML → the same node.
fn media_from_html(tag: &str, html: &str) -> Option<Value> {
    static ATTR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?i)\b(src|poster)="([^"]*)""#).expect("static regex")
    });
    let open = html.find(&format!("<{tag}"))?;
    let end = html[open..].find('>')? + open;
    let mut attrs = json!({});
    for c in ATTR.captures_iter(&html[open..end]) {
        attrs[c[1].to_ascii_lowercase()] = json!(html_text(&c[2]));
    }
    attrs
        .get("src")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    Some(json!({"type": tag, "attrs": attrs}))
}

fn after_image(content: &str) -> String {
    let lower = content.to_ascii_lowercase();
    let Some(img_start) = lower.find("<img") else {
        return String::new();
    };
    let Some(img_end) = content[img_start..].find('>').map(|e| img_start + e + 1) else {
        return String::new();
    };
    let mut rest = &content[img_end..];
    let trimmed = rest.trim_start();
    if trimmed.to_ascii_lowercase().starts_with("</a>") {
        rest = &trimmed[4..];
    }
    rest.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(content: &str) -> Converted {
        let idx = AttachmentIndex::default();
        convert_content(
            content,
            &ConvertContext {
                attachments: &idx,
                post_id: 1,
                reusable: None,
            },
        )
    }

    #[test]
    fn media_shortcodes_without_a_file_are_reported() {
        let c = conv("[audio]not a url[/audio] [video width=\"640\"]");
        assert_eq!(c.warnings.unsupported().count(), 2);
        let c = conv("[audio mp3=\"https://ex.test/a.mp3\"]");
        assert_eq!(c.doc["content"][0]["type"], "audio");
        assert_eq!(c.doc["content"][0]["attrs"]["src"], "https://ex.test/a.mp3");
    }

    #[test]
    fn a_cf7_shortcode_becomes_a_form_section() {
        let c = conv("<p>Book a seat.</p>\n[contact-form-7 id=\"12\" title=\"Event booking\"]");
        let nodes = c.doc["content"].as_array().unwrap();
        let form = nodes
            .iter()
            .find(|n| n["type"] == DYNAMIC_NODE)
            .unwrap_or_else(|| panic!("{:#}", c.doc));
        assert_eq!(form["attrs"]["section"], "form");
        assert_eq!(form["attrs"]["cf7"], 12);
        assert_eq!(c.warnings.unsupported().count(), 0);
        // Without an id it's kept as text and reported.
        assert_eq!(
            conv("[contact-form-7 title=\"x\"]")
                .warnings
                .unsupported()
                .count(),
            1
        );
    }

    #[test]
    fn support_matches_what_conversion_reports() {
        let blocks = [
            "core/paragraph",
            "core/group",
            "core/image",
            "core/gallery",
            "core/embed",
            "core-embed/youtube",
            "core/html",
            "core/spacer",
            "core/more",
            "core/latest-posts",
            "core/archives",
            "acme/pricing-table",
        ];
        for name in blocks {
            let html = format!("<!-- wp:{name} -->\n<p>x</p>\n<!-- /wp:{name} -->");
            let reported = conv(&html).warnings.unsupported().count() > 0;
            assert_eq!(
                reported,
                block_support(name) == Support::Unsupported,
                "{name}"
            );
        }
        for tag in [
            "caption",
            "gallery",
            "embed",
            "audio",
            "video",
            "contact-form-7",
            "some-plugin-form",
        ] {
            // Media shortcodes need a file to point at, and a CF7 form its
            // id; without them they're reported.
            let reported = conv(&format!(
                "[{tag} src=\"https://ex.test/f\" id=\"7\"]x[/{tag}]"
            ))
            .warnings
            .unsupported()
            .count()
                > 0;
            assert_eq!(
                reported,
                shortcode_support(tag) == Support::Unsupported,
                "{tag}"
            );
        }
    }

    #[test]
    fn classic_with_shortcodes_and_embed_line() {
        let c = conv(
            "Intro line\nsecond.\n\n[caption id=\"attachment_9\" width=\"300\"]<a href=\"/x\"><img src=\"/i.jpg\" alt=\"\" /></a> The office[/caption]\n\nhttps://www.youtube.com/watch?v=x\n\n[unknown_widget color=\"red\"]Inner[/unknown_widget]",
        );
        let types: Vec<_> = c.doc["content"]
            .as_array()
            .map(|a| a.iter().map(|n| n["type"].as_str().unwrap_or("")).collect())
            .unwrap_or_default();
        assert_eq!(types, vec!["paragraph", "image", "embed", "legacyHtml"]);
        assert_eq!(c.doc["content"][1]["attrs"]["caption"], "The office");
        assert_eq!(c.doc["content"][1]["attrs"]["wpId"], 9);
        assert_eq!(c.doc["content"][2]["attrs"]["provider"], "youtube");
        assert_eq!(
            c.warnings
                .unsupported()
                .map(|w| w.name.as_str())
                .collect::<Vec<_>>(),
            vec!["unknown_widget"]
        );
        assert_eq!(
            cms_richtext::render(&json!({"type":"doc","content":[c.doc["content"][0].clone()]})),
            "<p>Intro line<br>second.</p>"
        );
    }

    #[test]
    fn blocks_mapping() {
        let c = conv(
            "<!-- wp:group --><div class=\"wp-block-group\"><!-- wp:heading {\"level\":3} --><h3>H</h3><!-- /wp:heading --><!-- wp:buttons --><div><!-- wp:button --><div class=\"wp-block-button\"><a href=\"/c\">Go</a></div><!-- /wp:button --></div><!-- /wp:buttons --></div><!-- /wp:group --><!-- wp:spacer --><div></div><!-- /wp:spacer --><!-- wp:acme/thing /--><!-- wp:html --><div onclick=\"x()\">raw</div><!-- /wp:html -->",
        );
        let html = cms_richtext::render(&c.doc);
        assert_eq!(
            html,
            "<h3>H</h3><p><a href=\"/c\">Go</a></p><div class=\"legacy-html\"></div><div class=\"legacy-html\"><div>raw</div></div>"
        );
        assert_eq!(
            c.warnings
                .unsupported()
                .map(|w| w.name.as_str())
                .collect::<Vec<_>>(),
            vec!["acme/thing"]
        );
    }

    #[test]
    fn empty_content_is_one_empty_paragraph() {
        assert_eq!(
            conv("").doc,
            json!({"type":"doc","content":[{"type":"paragraph"}]})
        );
    }

    #[test]
    fn providers() {
        assert_eq!(
            oembed_provider("https://www.youtube.com/watch?v=x"),
            Some("youtube")
        );
        assert_eq!(oembed_provider("https://notyoutube.com/x"), None);
        assert_eq!(oembed_provider("ftp://youtube.com/x"), None);
    }
}
