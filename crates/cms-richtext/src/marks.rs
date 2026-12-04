//! Marks, ordered and serialised the way StarterKit 3 + DOMSerializer do it.

use crate::escape;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Mark {
    Link {
        href: String,
        /// `None` = absent (Tiptap default applies); `Some(None)` = explicit null.
        target: Option<Option<String>>,
        rel: Option<Option<String>>,
    },
    Bold,
    Code,
    Italic,
    Strike,
    Underline,
}

impl Mark {
    /// Parses one mark. Unknown mark types return `None` (ignored).
    pub(crate) fn parse(v: &Value) -> Option<Mark> {
        let attrs = v.get("attrs");
        Some(match v.get("type")?.as_str()? {
            "bold" => Mark::Bold,
            "italic" => Mark::Italic,
            "code" => Mark::Code,
            "strike" => Mark::Strike,
            "underline" => Mark::Underline,
            "link" => Mark::Link {
                href: attrs
                    .and_then(|a| a.get("href"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                target: optional_attr(attrs, "target"),
                rel: optional_attr(attrs, "rel"),
            },
            _ => return None,
        })
    }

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

    pub(crate) fn open(&self, out: &mut String) {
        match self {
            Mark::Bold => out.push_str("<strong>"),
            Mark::Italic => out.push_str("<em>"),
            Mark::Code => out.push_str("<code>"),
            Mark::Strike => out.push_str("<s>"),
            Mark::Underline => out.push_str("<u>"),
            Mark::Link { href, target, rel } => {
                out.push_str("<a");
                link_attr(out, "target", target, "_blank");
                link_attr(out, "rel", rel, "noopener noreferrer nofollow");
                escape::push_attr(out, "href", escape::safe_href(href));
                out.push('>');
            }
        }
    }

    pub(crate) fn close(&self, out: &mut String) {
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

fn optional_attr(attrs: Option<&Value>, name: &str) -> Option<Option<String>> {
    match attrs?.get(name)? {
        Value::Null => Some(None),
        Value::String(s) => Some(Some(s.clone())),
        other => Some(Some(other.to_string())),
    }
}

fn link_attr(out: &mut String, name: &str, v: &Option<Option<String>>, default: &str) {
    match v {
        None => escape::push_attr(out, name, default),
        Some(Some(s)) => escape::push_attr(out, name, s),
        Some(None) => {}
    }
}

/// Parses, sorts by schema rank and de-duplicates a node's marks.
pub(crate) fn of(node: &Value) -> Vec<Mark> {
    let mut marks: Vec<Mark> = node
        .get("marks")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Mark::parse).collect())
        .unwrap_or_default();
    marks.sort_by_key(Mark::rank);
    marks.dedup();
    marks
}
