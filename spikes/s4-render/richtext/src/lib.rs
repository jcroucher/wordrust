//! `cms-richtext` prototype (S4b / E00-12): Tiptap JSON → HTML, matching
//! `@tiptap/html` 3.31.4 with StarterKit + Image byte for byte.
//!
//! Semantics copied from Tiptap/ProseMirror, verified by the goldens:
//! - marks are ordered by schema rank (link first: priority 1000; then bold,
//!   code, italic, strike, underline), not by JSON order;
//! - adjacent text nodes keep shared leading marks open (DOMSerializer);
//! - text escapes `& < >`; attributes escape `& "`;
//! - link defaults `target="_blank" rel="noopener noreferrer nofollow"`;
//!   explicit `null` removes them; disallowed schemes render `href=""`.

use serde::Deserialize;
use serde_json::Value;
use std::fmt::Write;

#[derive(Deserialize, Debug, Clone)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Node {
    Doc {
        #[serde(default)]
        content: Vec<Node>,
    },
    Paragraph {
        #[serde(default)]
        content: Vec<Node>,
    },
    Heading {
        attrs: HeadingAttrs,
        #[serde(default)]
        content: Vec<Node>,
    },
    Blockquote {
        #[serde(default)]
        content: Vec<Node>,
    },
    BulletList {
        #[serde(default)]
        content: Vec<Node>,
    },
    OrderedList {
        #[serde(default)]
        attrs: OrderedListAttrs,
        #[serde(default)]
        content: Vec<Node>,
    },
    ListItem {
        #[serde(default)]
        content: Vec<Node>,
    },
    CodeBlock {
        #[serde(default)]
        attrs: CodeBlockAttrs,
        #[serde(default)]
        content: Vec<Node>,
    },
    HorizontalRule,
    HardBreak {
        #[serde(default)]
        marks: Vec<Mark>,
    },
    Image {
        attrs: ImageAttrs,
    },
    Text {
        text: String,
        #[serde(default)]
        marks: Vec<Mark>,
    },
}

#[derive(Deserialize, Debug, Clone)]
pub struct HeadingAttrs {
    pub level: u8,
}

#[derive(Deserialize, Debug, Clone, Default)]
pub struct OrderedListAttrs {
    pub start: Option<i64>,
}

#[derive(Deserialize, Debug, Clone, Default)]
pub struct CodeBlockAttrs {
    pub language: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct ImageAttrs {
    pub src: Option<String>,
    pub alt: Option<String>,
    pub title: Option<String>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Mark {
    Bold,
    Italic,
    Code,
    Strike,
    Underline,
    Link { attrs: LinkAttrs },
}

/// `None` = attribute absent in JSON (use Tiptap default); `Some(Null)` = explicitly removed.
#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct LinkAttrs {
    pub href: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub target: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub rel: Option<Value>,
}

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

impl Mark {
    /// Schema rank in StarterKit 3 (extension priority desc, then registration order).
    fn rank(&self) -> u8 {
        match self {
            Mark::Link { .. } => 0,
            Mark::Bold => 1,
            Mark::Code => 2,
            Mark::Italic => 3,
            Mark::Strike => 4,
            Mark::Underline => 5,
        }
    }

    fn open(&self, out: &mut String) {
        match self {
            Mark::Bold => out.push_str("<strong>"),
            Mark::Italic => out.push_str("<em>"),
            Mark::Code => out.push_str("<code>"),
            Mark::Strike => out.push_str("<s>"),
            Mark::Underline => out.push_str("<u>"),
            Mark::Link { attrs } => {
                out.push_str("<a");
                link_attr(out, "target", &attrs.target, "_blank");
                link_attr(out, "rel", &attrs.rel, "noopener noreferrer nofollow");
                out.push_str(" href=\"");
                escape_attr(out, &safe_href(attrs.href.as_deref().unwrap_or("")));
                out.push_str("\">");
            }
        }
    }

    fn close(&self, out: &mut String) {
        out.push_str(match self {
            Mark::Bold => "</strong>",
            Mark::Italic => "</em>",
            Mark::Code => "</code>",
            Mark::Strike => "</s>",
            Mark::Underline => "</u>",
            Mark::Link { .. } => "</a>",
        });
    }
}

fn link_attr(out: &mut String, name: &str, v: &Option<Value>, default: &str) {
    let v = match v {
        None => Some(default.to_string()),
        Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => Some(other.to_string()),
    };
    if let Some(v) = v {
        let _ = write!(out, " {name}=\"");
        escape_attr(out, &v);
        out.push('"');
    }
}

/// Tiptap's `isAllowedUri`: relative URLs and an allow-list of schemes.
fn safe_href(href: &str) -> String {
    const ALLOWED: [&str; 10] = [
        "http", "https", "ftp", "ftps", "mailto", "tel", "callto", "sms", "cid", "xmpp",
    ];
    let cleaned: String = href
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    if let Some((scheme, _)) = cleaned.split_once(':') {
        let looks_like_scheme = !scheme.is_empty()
            && scheme.chars().next().unwrap().is_ascii_alphabetic()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
            && !scheme.contains(['/', '?', '#']);
        if looks_like_scheme && !ALLOWED.contains(&scheme.to_ascii_lowercase().as_str()) {
            return String::new();
        }
    }
    href.to_string()
}

fn escape_text(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

fn escape_attr(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

pub fn parse(json: &str) -> Result<Node, serde_json::Error> {
    serde_json::from_str(json)
}

pub fn render(node: &Node) -> String {
    let mut out = String::with_capacity(256);
    render_node(node, &mut out);
    out
}

fn render_node(node: &Node, out: &mut String) {
    match node {
        Node::Doc { content } => render_block_children(content, out),
        Node::Paragraph { content } => wrap(out, "p", |o| render_inline(content, o)),
        Node::Heading { attrs, content } => {
            let tag = format!("h{}", attrs.level.clamp(1, 6));
            wrap(out, &tag, |o| render_inline(content, o));
        }
        Node::Blockquote { content } => {
            wrap(out, "blockquote", |o| render_block_children(content, o))
        }
        Node::BulletList { content } => wrap(out, "ul", |o| render_block_children(content, o)),
        Node::OrderedList { attrs, content } => {
            match attrs.start {
                Some(s) if s != 1 => {
                    let _ = write!(out, "<ol start=\"{s}\">");
                }
                _ => out.push_str("<ol>"),
            }
            render_block_children(content, out);
            out.push_str("</ol>");
        }
        Node::ListItem { content } => wrap(out, "li", |o| render_block_children(content, o)),
        Node::CodeBlock { attrs, content } => {
            out.push_str("<pre><code");
            if let Some(lang) = &attrs.language {
                out.push_str(" class=\"language-");
                escape_attr(out, lang);
                out.push('"');
            }
            out.push('>');
            for n in content {
                if let Node::Text { text, .. } = n {
                    escape_text(out, text);
                }
            }
            out.push_str("</code></pre>");
        }
        Node::HorizontalRule => out.push_str("<hr>"),
        Node::Image { attrs } => {
            out.push_str("<img");
            for (name, v) in [
                ("src", &attrs.src),
                ("alt", &attrs.alt),
                ("title", &attrs.title),
            ] {
                if let Some(v) = v {
                    let _ = write!(out, " {name}=\"");
                    escape_attr(out, v);
                    out.push('"');
                }
            }
            out.push('>');
        }
        // Inline nodes outside an inline context: render without mark state.
        Node::Text { .. } | Node::HardBreak { .. } => {
            render_inline(std::slice::from_ref(node), out)
        }
    }
}

fn wrap(out: &mut String, tag: &str, inner: impl FnOnce(&mut String)) {
    let _ = write!(out, "<{tag}>");
    inner(out);
    let _ = write!(out, "</{tag}>");
}

fn render_block_children(content: &[Node], out: &mut String) {
    for n in content {
        render_node(n, out);
    }
}

/// ProseMirror DOMSerializer mark handling: keep the longest prefix of open marks
/// that the next inline node shares, close the rest, open the new ones.
fn render_inline(content: &[Node], out: &mut String) {
    let mut active: Vec<Mark> = Vec::new();
    for node in content {
        let mut marks: Vec<Mark> = match node {
            Node::Text { marks, .. } | Node::HardBreak { marks } => marks.clone(),
            _ => Vec::new(),
        };
        marks.sort_by_key(Mark::rank);
        marks.dedup();
        let keep = active
            .iter()
            .zip(&marks)
            .take_while(|(a, m)| a == m)
            .count();
        while active.len() > keep {
            active.pop().unwrap().close(out);
        }
        for m in &marks[keep..] {
            m.open(out);
            active.push(m.clone());
        }
        match node {
            Node::Text { text, .. } => escape_text(out, text),
            Node::HardBreak { .. } => out.push_str("<br>"),
            other => render_node(other, out),
        }
    }
    while let Some(m) = active.pop() {
        m.close(out);
    }
}
