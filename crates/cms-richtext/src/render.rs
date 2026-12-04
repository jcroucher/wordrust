//! The renderer: walks Tiptap JSON (`serde_json::Value`) and writes HTML.

use crate::escape;
use crate::marks::{self, Mark};
use crate::sanitize::sanitize_legacy_html;
use serde_json::Value;
use std::fmt::Write;

/// Deeper documents are cut off (with a warning) rather than risking the stack.
pub(crate) const MAX_DEPTH: usize = 64;

pub(crate) struct Renderer {
    pub out: String,
    pub warnings: Vec<String>,
}

fn content(node: &Value) -> &[Value] {
    node.get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn attr<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    node.get("attrs")?.get(name).filter(|v| !v.is_null())
}

fn attr_str<'a>(node: &'a Value, name: &str) -> Option<&'a str> {
    attr(node, name).and_then(Value::as_str)
}

/// Attribute rendered as a string whether it is stored as a string or a number.
fn attr_display(node: &Value, name: &str) -> Option<String> {
    match attr(node, name)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

impl Renderer {
    pub(crate) fn new() -> Self {
        Renderer {
            out: String::with_capacity(256),
            warnings: Vec::new(),
        }
    }

    fn warn(&mut self, msg: String) {
        tracing::warn!(target: "cms_richtext", "{msg}");
        self.warnings.push(msg);
    }

    pub(crate) fn node(&mut self, node: &Value, depth: usize) {
        if depth > MAX_DEPTH {
            self.warn(format!(
                "document deeper than {MAX_DEPTH} levels; rest skipped"
            ));
            return;
        }
        let Some(kind) = node.get("type").and_then(Value::as_str) else {
            self.warn("node without a type; skipped".into());
            return;
        };
        let d = depth + 1;
        match kind {
            "doc" => self.blocks(content(node), d),
            "paragraph" => self.wrap("p", |r| r.inline(content(node), d)),
            "heading" => {
                let level = attr(node, "level")
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .clamp(1, 6);
                let tag = format!("h{level}");
                // An anchor (`attrs.id`), when it's a plain identifier.
                match attr_str(node, "id").filter(|id| crate::anchor_id(id)) {
                    Some(id) => {
                        let _ = write!(self.out, "<{tag} id=\"{id}\">");
                        self.inline(content(node), d);
                        let _ = write!(self.out, "</{tag}>");
                    }
                    None => self.wrap(&tag, |r| r.inline(content(node), d)),
                }
            }
            "blockquote" => self.wrap("blockquote", |r| r.blocks(content(node), d)),
            "bulletList" => self.wrap("ul", |r| r.blocks(content(node), d)),
            "orderedList" => {
                match attr(node, "start").and_then(Value::as_i64) {
                    Some(s) if s != 1 => {
                        let _ = write!(self.out, "<ol start=\"{s}\">");
                    }
                    _ => self.out.push_str("<ol>"),
                }
                self.blocks(content(node), d);
                self.out.push_str("</ol>");
            }
            "listItem" => self.wrap("li", |r| r.blocks(content(node), d)),
            "codeBlock" => {
                self.out.push_str("<pre><code");
                if let Some(lang) = attr_str(node, "language") {
                    self.out.push_str(" class=\"language-");
                    escape::attr(&mut self.out, lang);
                    self.out.push('"');
                }
                self.out.push('>');
                for n in content(node) {
                    if let Some(t) = n.get("text").and_then(Value::as_str) {
                        escape::text(&mut self.out, t);
                    }
                }
                self.out.push_str("</code></pre>");
            }
            "horizontalRule" => self.out.push_str("<hr>"),
            "image" => self.image(node),
            "legacyHtml" => {
                self.out.push_str("<div class=\"legacy-html\">");
                let html = attr_str(node, "html").unwrap_or("");
                self.out.push_str(&sanitize_legacy_html(html));
                self.out.push_str("</div>");
            }
            "embed" => self.embed(node),
            "audio" => self.media(node, "audio"),
            "video" => self.media(node, "video"),
            "gallery" => self.gallery(node),
            "text" | "hardBreak" => self.inline(std::slice::from_ref(node), d),
            other => {
                self.warn(format!(
                    "unknown node type `{other}`; rendered its children"
                ));
                self.blocks(content(node), d);
            }
        }
    }

    fn wrap(&mut self, tag: &str, inner: impl FnOnce(&mut Self)) {
        let _ = write!(self.out, "<{tag}>");
        inner(self);
        let _ = write!(self.out, "</{tag}>");
    }

    fn blocks(&mut self, nodes: &[Value], depth: usize) {
        for n in nodes {
            self.node(n, depth);
        }
    }

    /// ProseMirror DOMSerializer mark handling: keep the longest prefix of open
    /// marks that the next inline node shares, close the rest, open the new ones.
    fn inline(&mut self, nodes: &[Value], depth: usize) {
        let mut active: Vec<Mark> = Vec::new();
        for node in nodes {
            let kind = node.get("type").and_then(Value::as_str).unwrap_or("");
            let node_marks = match kind {
                "text" | "hardBreak" => marks::of(node),
                _ => Vec::new(),
            };
            let keep = active
                .iter()
                .zip(&node_marks)
                .take_while(|(a, m)| a == m)
                .count();
            while active.len() > keep {
                if let Some(m) = active.pop() {
                    m.close(&mut self.out);
                }
            }
            for m in &node_marks[keep..] {
                m.open(&mut self.out);
                active.push(m.clone());
            }
            match kind {
                "text" => {
                    let t = node.get("text").and_then(Value::as_str).unwrap_or("");
                    escape::text(&mut self.out, t);
                }
                "hardBreak" => self.out.push_str("<br>"),
                _ => self.node(node, depth),
            }
        }
        while let Some(m) = active.pop() {
            m.close(&mut self.out);
        }
    }

    /// `<img>` with Tiptap's attribute order (src, alt, title), then width and
    /// height; wrapped in `<figure>` with a `<figcaption>` when a caption is set.
    fn image(&mut self, node: &Value) {
        let caption = attr_str(node, "caption").filter(|c| !c.is_empty());
        if caption.is_some() {
            self.out.push_str("<figure>");
        }
        self.out.push_str("<img");
        for name in ["src", "alt", "title", "width", "height"] {
            if let Some(v) = attr_display(node, name) {
                escape::push_attr(&mut self.out, name, &v);
            }
        }
        self.out.push('>');
        if let Some(c) = caption {
            self.out.push_str("<figcaption>");
            escape::text(&mut self.out, c);
            self.out.push_str("</figcaption></figure>");
        }
    }

    fn embed(&mut self, node: &Value) {
        let url = escape::safe_href(attr_str(node, "url").unwrap_or(""));
        self.out.push_str("<figure class=\"embed\"");
        if let Some(p) = attr_str(node, "provider") {
            escape::push_attr(&mut self.out, "data-provider", p);
        }
        self.out.push_str("><a");
        escape::push_attr(&mut self.out, "href", url);
        self.out.push('>');
        escape::text(&mut self.out, url);
        self.out.push_str("</a></figure>");
    }

    /// `audio` / `video` (WordPress's `[audio]`, `[video]` and their blocks):
    /// native players. The editor renders the same HTML.
    fn media(&mut self, node: &Value, tag: &str) {
        let _ = write!(self.out, "<figure class=\"{tag}\"><{tag} controls=\"\"");
        let preload = if tag == "video" { "metadata" } else { "none" };
        escape::push_attr(&mut self.out, "preload", preload);
        escape::push_attr(
            &mut self.out,
            "src",
            escape::safe_href(attr_str(node, "src").unwrap_or("")),
        );
        if tag == "video" {
            for name in ["width", "height"] {
                if let Some(v) = attr_display(node, name)
                    .filter(|v| v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty())
                {
                    escape::push_attr(&mut self.out, name, &v);
                }
            }
            if let Some(p) = attr_str(node, "poster")
                .map(escape::safe_href)
                .filter(|p| !p.is_empty())
            {
                escape::push_attr(&mut self.out, "poster", p);
            }
        }
        let _ = write!(self.out, "></{tag}></figure>");
    }

    fn gallery(&mut self, node: &Value) {
        self.out.push_str("<figure class=\"gallery");
        if let Some(c) = attr(node, "columns").and_then(Value::as_u64) {
            let _ = write!(self.out, " columns-{}", c.clamp(1, 9));
        }
        self.out.push_str("\">");
        let images = attr(node, "images")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for img in images {
            self.out.push_str("<img");
            for name in ["src", "alt"] {
                if let Some(v) = img.get(name).and_then(Value::as_str) {
                    escape::push_attr(&mut self.out, name, v);
                }
            }
            self.out.push('>');
        }
        self.out.push_str("</figure>");
    }
}
