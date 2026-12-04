//! HTML → Tiptap JSON, using html5ever's spec-compliant fragment parser.
//!
//! Inline content is collected into paragraphs (or the enclosing heading);
//! block elements met inside inline content split it, as browsers do for
//! `<p>` but generalised to images and placeholders. Elements with no
//! structured equivalent (tables, iframes, forms, …) become `legacyHtml`
//! nodes holding their sanitised HTML, and produce a warning.

use crate::warnings::{Warning, Warnings};
use html5ever::tendril::TendrilSink;
use html5ever::{QualName, local_name, ns, parse_fragment, serialize};
use markup5ever_rcdom::{Handle, NodeData, RcDom, SerializableHandle};
use serde_json::{Map, Value, json};

/// Name of the placeholder element the shortcode pass inserts.
pub(crate) const PLACEHOLDER_TAG: &str = "cms-sc";
const MAX_DEPTH: usize = 64;

/// Converts an HTML fragment into Tiptap block nodes. `placeholders[i]` is
/// substituted for `<cms-sc data-i="i">`.
pub(crate) fn html_to_blocks(
    html: &str,
    placeholders: &[Value],
    warnings: &mut Warnings,
) -> Vec<Value> {
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("body")),
        vec![],
        false,
    )
    .one(html);
    let root = dom.document.children.borrow().first().cloned();
    let Some(root) = root else {
        return Vec::new();
    };
    let mut c = Conv {
        placeholders,
        warnings,
    };
    let children = root.children.borrow().clone();
    let mut out = Vec::new();
    c.blocks(&children, &mut out, 0);
    out
}

struct Conv<'a> {
    placeholders: &'a [Value],
    warnings: &'a mut Warnings,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Collected inline content becomes paragraphs.
    Paragraph,
    /// … or headings of a level.
    Heading(u8),
}

/// Inline nodes waiting to be wrapped.
struct Sink {
    kind: Kind,
    inline: Vec<Value>,
}

fn tag(h: &Handle) -> Option<String> {
    match &h.data {
        NodeData::Element { name, .. } => Some(name.local.to_string()),
        _ => None,
    }
}

fn attr(h: &Handle, name: &str) -> Option<String> {
    match &h.data {
        NodeData::Element { attrs, .. } => attrs
            .borrow()
            .iter()
            .find(|a| &*a.name.local == name)
            .map(|a| a.value.to_string()),
        _ => None,
    }
}

fn children(h: &Handle) -> Vec<Handle> {
    h.children.borrow().clone()
}

/// Text content of a subtree.
pub(crate) fn text_of(h: &Handle) -> String {
    let mut s = String::new();
    fn walk(h: &Handle, s: &mut String, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        match &h.data {
            NodeData::Text { contents } => s.push_str(&contents.borrow()),
            _ => {
                for c in h.children.borrow().iter() {
                    walk(c, s, depth + 1);
                }
            }
        }
    }
    walk(h, &mut s, 0);
    s
}

fn outer_html(h: &Handle) -> String {
    let mut bytes = Vec::new();
    let opts = serialize::SerializeOpts {
        traversal_scope: serialize::TraversalScope::IncludeNode,
        ..Default::default()
    };
    if serialize(&mut bytes, &SerializableHandle::from(h.clone()), opts).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

const CONTAINERS: &[&str] = &[
    "div",
    "section",
    "article",
    "aside",
    "header",
    "footer",
    "main",
    "nav",
    "center",
    "address",
    "details",
    "summary",
    "hgroup",
    "fieldset",
    "legend",
    "dl",
    "dt",
    "dd",
    "figcaption",
    "body",
    "html",
    "caption",
    "menu",
];
const UNSUPPORTED: &[&str] = &[
    "table", "iframe", "video", "audio", "object", "embed", "form", "input", "select", "textarea",
    "button", "svg", "math", "canvas", "map", "frameset", "frame", "dialog", "picture",
];
const DROPPED: &[&str] = &[
    "script", "style", "noscript", "template", "link", "meta", "head", "title", "base",
];

fn is_block_tag(t: &str) -> bool {
    matches!(
        t,
        "p" | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "li"
            | "blockquote"
            | "pre"
            | "hr"
            | "figure"
            | "img"
    ) || CONTAINERS.contains(&t)
        || UNSUPPORTED.contains(&t)
        || DROPPED.contains(&t)
        || t == PLACEHOLDER_TAG
}

fn mark_for(t: &str, h: &Handle) -> Option<Value> {
    Some(match t {
        "strong" | "b" => json!({"type": "bold"}),
        "em" | "i" | "cite" | "var" | "dfn" => json!({"type": "italic"}),
        "code" | "kbd" | "samp" | "tt" => json!({"type": "code"}),
        "s" | "strike" | "del" => json!({"type": "strike"}),
        "u" | "ins" => json!({"type": "underline"}),
        "a" => {
            let href = attr(h, "href")?;
            json!({"type": "link", "attrs": {
                "href": href,
                "target": attr(h, "target"),
                "rel": attr(h, "rel"),
            }})
        }
        _ => return None,
    })
}

impl Conv<'_> {
    fn warn(&mut self, w: Warning) {
        self.warnings.push(w);
    }

    /// Converts a list of sibling nodes in block context.
    fn blocks(&mut self, nodes: &[Handle], out: &mut Vec<Value>, depth: usize) {
        let mut sink = Sink {
            kind: Kind::Paragraph,
            inline: Vec::new(),
        };
        for n in nodes {
            self.node_in_flow(n, &mut sink, out, &[], depth);
        }
        flush(&mut sink, out);
    }

    /// Any node met in a flow where inline content accumulates in `sink`.
    fn node_in_flow(
        &mut self,
        n: &Handle,
        sink: &mut Sink,
        out: &mut Vec<Value>,
        marks: &[Value],
        depth: usize,
    ) {
        if depth > MAX_DEPTH {
            self.warn(Warning::dropped("content nested too deeply"));
            return;
        }
        match &n.data {
            NodeData::Text { contents } => push_text(sink, &contents.borrow(), marks),
            NodeData::Element { .. } => {
                let t = tag(n).unwrap_or_default();
                if is_block_tag(&t) {
                    flush(sink, out);
                    self.block_element(n, &t, out, depth + 1);
                } else if t == "br" {
                    let mut hb = json!({"type": "hardBreak"});
                    if !marks.is_empty() {
                        hb["marks"] = Value::Array(marks.to_vec());
                    }
                    sink.inline.push(hb);
                } else {
                    let mut m = marks.to_vec();
                    if let Some(mark) = mark_for(&t, n) {
                        add_mark(&mut m, mark);
                    }
                    for c in children(n) {
                        self.node_in_flow(&c, sink, out, &m, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }

    fn inline_into(&mut self, nodes: &[Handle], kind: Kind, out: &mut Vec<Value>, depth: usize) {
        let mut sink = Sink {
            kind,
            inline: Vec::new(),
        };
        for n in nodes {
            self.node_in_flow(n, &mut sink, out, &[], depth);
        }
        flush(&mut sink, out);
    }

    fn block_element(&mut self, n: &Handle, t: &str, out: &mut Vec<Value>, depth: usize) {
        let kids = children(n);
        match t {
            "p" => self.inline_into(&kids, Kind::Paragraph, out, depth),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = t[1..].parse().unwrap_or(2);
                self.inline_into(&kids, Kind::Heading(level), out, depth);
            }
            "ul" | "ol" => out.push(self.list(n, t == "ol", depth)),
            "li" => {
                // A list item outside a list: keep its content.
                self.blocks(&kids, out, depth);
            }
            "blockquote" => {
                let mut inner = Vec::new();
                self.blocks(&kids, &mut inner, depth);
                if inner.is_empty() {
                    inner.push(json!({"type": "paragraph"}));
                }
                out.push(json!({"type": "blockquote", "content": inner}));
            }
            "pre" => out.push(code_block(n)),
            "hr" => out.push(json!({"type": "horizontalRule"})),
            "img" => {
                if let Some(img) = image_node(n) {
                    out.push(img);
                }
            }
            "figure" => self.figure(n, out, depth),
            _ if t == PLACEHOLDER_TAG => {
                let idx = attr(n, "data-i").and_then(|i| i.parse::<usize>().ok());
                if let Some(v) = idx.and_then(|i| self.placeholders.get(i)) {
                    match v {
                        Value::Array(nodes) => out.extend(nodes.iter().cloned()),
                        other => out.push(other.clone()),
                    }
                }
            }
            _ if DROPPED.contains(&t) => {
                if t == "script" || t == "style" {
                    self.warn(Warning::dropped(&format!("<{t}> element removed")));
                }
            }
            _ if UNSUPPORTED.contains(&t) => {
                self.warn(Warning::unsupported_html(t));
                out.push(legacy(&outer_html(n), &format!("html:{t}")));
            }
            _ => self.blocks(&kids, out, depth),
        }
    }

    fn list(&mut self, n: &Handle, ordered: bool, depth: usize) -> Value {
        let mut items = Vec::new();
        for c in children(n) {
            match &c.data {
                NodeData::Element { .. } => {
                    let mut content = Vec::new();
                    self.blocks(&children(&c), &mut content, depth + 1);
                    let first_is_para = content.first().is_some_and(|b| b["type"] == "paragraph");
                    if !first_is_para {
                        content.insert(0, json!({"type": "paragraph"}));
                    }
                    items.push(json!({"type": "listItem", "content": content}));
                }
                NodeData::Text { contents } if !contents.borrow().trim().is_empty() => {
                    let text = contents.borrow().trim().to_string();
                    items.push(json!({"type": "listItem", "content": [
                        {"type": "paragraph", "content": [{"type": "text", "text": text}]}
                    ]}));
                }
                _ => {}
            }
        }
        if items.is_empty() {
            items.push(json!({"type": "listItem", "content": [{"type": "paragraph"}]}));
        }
        if ordered {
            let start = attr(n, "start").and_then(|s| s.trim().parse::<i64>().ok());
            let mut list = json!({"type": "orderedList", "content": items});
            if let Some(s) = start {
                list["attrs"] = json!({"start": s});
            }
            list
        } else {
            json!({"type": "bulletList", "content": items})
        }
    }

    /// `<figure>` with an image (optionally linked) and caption → captioned
    /// image; with a table/iframe/… → legacy HTML; otherwise its content.
    fn figure(&mut self, n: &Handle, out: &mut Vec<Value>, depth: usize) {
        let caption =
            find_first(n, "figcaption").map(|c| collapse_ws(&text_of(&c)).trim().to_string());
        let has_unsupported = UNSUPPORTED.iter().any(|t| find_first(n, t).is_some());
        if !has_unsupported && let Some(img) = find_first(n, "img").and_then(|i| image_node(&i)) {
            let mut img = img;
            if let Some(c) = caption.filter(|c| !c.is_empty()) {
                img["attrs"]["caption"] = Value::String(c);
            }
            out.push(img);
            return;
        }
        if has_unsupported {
            let t = UNSUPPORTED
                .iter()
                .find(|t| find_first(n, t).is_some())
                .copied()
                .unwrap_or("figure");
            self.warn(Warning::unsupported_html(t));
            out.push(legacy(&outer_html(n), &format!("html:{t}")));
            return;
        }
        self.blocks(&children(n), out, depth);
    }
}

fn find_first(h: &Handle, name: &str) -> Option<Handle> {
    fn walk(h: &Handle, name: &str, depth: usize) -> Option<Handle> {
        if depth > MAX_DEPTH {
            return None;
        }
        for c in h.children.borrow().iter() {
            if tag(c).as_deref() == Some(name) {
                return Some(c.clone());
            }
            if let Some(f) = walk(c, name, depth + 1) {
                return Some(f);
            }
        }
        None
    }
    walk(h, name, 0)
}

pub(crate) fn legacy(html: &str, source: &str) -> Value {
    json!({"type": "legacyHtml", "attrs": {
        "html": cms_richtext::sanitize_legacy_html(html),
        "source": source,
    }})
}

fn code_block(n: &Handle) -> Value {
    let language = find_first(n, "code")
        .and_then(|c| attr(&c, "class"))
        .and_then(|cls| {
            cls.split_whitespace()
                .find_map(|c| c.strip_prefix("language-").map(str::to_string))
        });
    let text = text_of(n);
    let mut node = json!({"type": "codeBlock", "attrs": {"language": language}});
    if !text.is_empty() {
        node["content"] = json!([{"type": "text", "text": text}]);
    }
    node
}

/// `wp-image-123` class → WordPress attachment id.
fn wp_image_id(class: &str) -> Option<u64> {
    class
        .split_whitespace()
        .find_map(|c| c.strip_prefix("wp-image-")?.parse().ok())
}

fn image_node(n: &Handle) -> Option<Value> {
    let src = attr(n, "src").filter(|s| !s.trim().is_empty())?;
    let mut attrs = Map::new();
    attrs.insert("src".into(), Value::String(src.trim().to_string()));
    attrs.insert(
        "alt".into(),
        Value::String(attr(n, "alt").unwrap_or_default()),
    );
    if let Some(t) = attr(n, "title").filter(|t| !t.is_empty()) {
        attrs.insert("title".into(), Value::String(t));
    }
    for dim in ["width", "height"] {
        if let Some(v) = attr(n, dim).and_then(|v| v.trim().parse::<u32>().ok()) {
            attrs.insert(dim.into(), json!(v));
        }
    }
    if let Some(id) = attr(n, "class").as_deref().and_then(wp_image_id) {
        attrs.insert("wpId".into(), json!(id));
    }
    Some(json!({"type": "image", "attrs": attrs}))
}

/// Parses one `<img>` (possibly inside other markup) into an image node.
pub(crate) fn first_image(html: &str) -> Option<Value> {
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("body")),
        vec![],
        false,
    )
    .one(html);
    let root = dom.document.children.borrow().first().cloned()?;
    find_first(&root, "img").and_then(|i| image_node(&i))
}

/// Plain text of an HTML fragment, whitespace collapsed.
pub(crate) fn html_text(html: &str) -> String {
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("body")),
        vec![],
        false,
    )
    .one(html);
    let root = dom.document.children.borrow().first().cloned();
    root.map(|r| collapse_ws(&text_of(&r)).trim().to_string())
        .unwrap_or_default()
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out
}

/// Adds a mark, keeping Tiptap's rule that `code` excludes all marks but links.
fn add_mark(marks: &mut Vec<Value>, mark: Value) {
    if marks.iter().any(|m| m["type"] == mark["type"]) {
        return;
    }
    let is_code = |m: &Value| m["type"] == "code";
    let is_link = |m: &Value| m["type"] == "link";
    if marks.iter().any(is_code) && !is_link(&mark) {
        return;
    }
    if is_code(&mark) {
        marks.retain(is_link);
    }
    marks.push(mark);
}

fn push_text(sink: &mut Sink, text: &str, marks: &[Value]) {
    let collapsed = collapse_ws(text);
    if collapsed.is_empty() {
        return;
    }
    let mut node = json!({"type": "text", "text": collapsed});
    if !marks.is_empty() {
        node["marks"] = Value::Array(marks.to_vec());
    }
    sink.inline.push(node);
}

/// Wraps pending inline nodes into a paragraph/heading: merges adjacent text
/// with equal marks, collapses spaces across nodes, trims at the edges and
/// around hard breaks, and drops the block if nothing is left.
fn flush(sink: &mut Sink, out: &mut Vec<Value>) {
    let inline = std::mem::take(&mut sink.inline);
    let mut merged: Vec<Value> = Vec::new();
    for node in inline {
        if node["type"] == "text"
            && let Some(prev) = merged.last_mut()
            && prev["type"] == "text"
            && prev.get("marks") == node.get("marks")
        {
            let joined = format!(
                "{}{}",
                prev["text"].as_str().unwrap_or(""),
                node["text"].as_str().unwrap_or("")
            );
            prev["text"] = Value::String(joined);
            continue;
        }
        merged.push(node);
    }
    // Collapse a space that follows a node ending in a space; trim around breaks.
    let mut prev_space = true; // start of block
    let n = merged.len();
    for i in 0..n {
        if merged[i]["type"] == "hardBreak" {
            prev_space = true;
            if i > 0 {
                trim_end_text(&mut merged[i - 1]);
            }
            continue;
        }
        if merged[i]["type"] != "text" {
            prev_space = false;
            continue;
        }
        let mut t = merged[i]["text"].as_str().unwrap_or("").to_string();
        if prev_space {
            t = t.trim_start_matches(' ').to_string();
        }
        if !t.is_empty() {
            prev_space = t.ends_with(' ');
        }
        merged[i]["text"] = Value::String(t);
    }
    if let Some(last) = merged.last_mut() {
        trim_end_text(last);
    }
    merged.retain(|n| n["type"] != "text" || n["text"].as_str().is_some_and(|t| !t.is_empty()));
    while merged.last().is_some_and(|n| n["type"] == "hardBreak") {
        merged.pop();
    }
    if merged.is_empty() {
        return;
    }
    let mut block = match sink.kind {
        Kind::Paragraph => json!({"type": "paragraph"}),
        Kind::Heading(level) => json!({"type": "heading", "attrs": {"level": level}}),
    };
    block["content"] = Value::Array(merged);
    out.push(block);
}

fn trim_end_text(v: &mut Value) {
    if v["type"] == "text" {
        let t = v["text"]
            .as_str()
            .unwrap_or("")
            .trim_end_matches(' ')
            .to_string();
        v["text"] = Value::String(t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(html: &str) -> (Value, Warnings) {
        let mut w = Warnings::default();
        let blocks = html_to_blocks(html, &[], &mut w);
        (json!({"type": "doc", "content": blocks}), w)
    }

    #[test]
    fn paragraphs_marks_links() {
        let (doc, w) = conv(
            "<p>We build <strong>fast</strong>  sites. <a href=\"/x\">first <em>post</em></a>.</p>",
        );
        assert!(w.is_empty());
        assert_eq!(
            cms_richtext::render(&doc),
            "<p>We build <strong>fast</strong> sites. <a href=\"/x\">first <em>post</em></a>.</p>"
        );
    }

    #[test]
    fn line_breaks_and_whitespace() {
        let (doc, _) = conv("<p>Line one<br />\nLine two </p>\n\n<p>  </p>");
        assert_eq!(cms_richtext::render(&doc), "<p>Line one<br>Line two</p>");
    }

    #[test]
    fn lists_nested_and_start() {
        let (doc, _) =
            conv("<ol start=\"3\"><li>Third</li><li>Fourth<ul><li>Nested</li></ul></li></ol>");
        assert_eq!(
            cms_richtext::render(&doc),
            "<ol start=\"3\"><li><p>Third</p></li><li><p>Fourth</p><ul><li><p>Nested</p></li></ul></li></ol>"
        );
    }

    #[test]
    fn figure_image_caption_and_inline_image_split() {
        let (doc, _) = conv(
            "<figure class=\"wp-block-image\"><img src=\"/a.jpg\" alt=\"A\" class=\"wp-image-5\" width=\"300\"/><figcaption>Cap <b>x</b></figcaption></figure><p>before <img src=\"/b.jpg\"> after</p>",
        );
        let c = &doc["content"];
        assert_eq!(c[0]["attrs"]["caption"], "Cap x");
        assert_eq!(c[0]["attrs"]["wpId"], 5);
        assert_eq!(c[0]["attrs"]["width"], 300);
        assert_eq!(c[1]["content"][0]["text"], "before");
        assert_eq!(c[2]["type"], "image");
        assert_eq!(c[3]["content"][0]["text"], "after");
    }

    #[test]
    fn code_and_pre() {
        let (doc, _) =
            conv("<pre class=\"wp-block-code\"><code>fn main() {\n  x &amp; y\n}</code></pre>");
        assert_eq!(
            doc["content"][0]["content"][0]["text"],
            "fn main() {\n  x & y\n}"
        );
    }

    #[test]
    fn unsupported_elements_become_legacy_html() {
        let (doc, w) = conv(
            "<table><tr><td>1</td></tr></table><script>alert(1)</script><iframe src=\"https://evil.test\"></iframe>",
        );
        let c = doc["content"].as_array().map(Vec::len);
        assert_eq!(c, Some(2));
        assert_eq!(doc["content"][0]["attrs"]["source"], "html:table");
        assert!(!doc.to_string().contains("evil.test"));
        assert_eq!(w.unsupported().count(), 2);
    }

    #[test]
    fn code_mark_excludes_others() {
        let (doc, _) = conv("<p><strong><code>x</code></strong></p>");
        assert_eq!(
            doc["content"][0]["content"][0]["marks"],
            json!([{"type":"code"}])
        );
    }
}
