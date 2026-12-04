//! Plain-text extraction.

use crate::render::MAX_DEPTH;
use crate::sanitize::strip_tags;
use serde_json::Value;

const BLOCKS: &[&str] = &[
    "paragraph",
    "heading",
    "blockquote",
    "listItem",
    "codeBlock",
    "image",
    "legacyHtml",
];

pub(crate) fn plain_text(doc: &Value) -> String {
    let mut out = String::new();
    walk(doc, &mut out, 0);
    // Nested blocks end in several newlines; keep one line per block.
    out.lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn walk(node: &Value, out: &mut String, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let kind = node.get("type").and_then(Value::as_str).unwrap_or("");
    let attrs = node.get("attrs");
    let attr = |name: &str| attrs.and_then(|a| a.get(name)).and_then(Value::as_str);
    match kind {
        "text" => out.push_str(node.get("text").and_then(Value::as_str).unwrap_or("")),
        "hardBreak" => out.push('\n'),
        "image" => {
            if let Some(c) = attr("caption") {
                out.push_str(c);
            }
        }
        "legacyHtml" => out.push_str(strip_tags(attr("html").unwrap_or("")).trim()),
        _ => {}
    }
    if let Some(children) = node.get("content").and_then(Value::as_array) {
        for c in children {
            walk(c, out, depth + 1);
        }
    }
    if BLOCKS.contains(&kind) {
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_text() {
        let doc = json!({"type":"doc","content":[
            {"type":"heading","attrs":{"level":2},"content":[{"type":"text","text":"Title"}]},
            {"type":"paragraph","content":[{"type":"text","text":"a "},{"type":"text","text":"b","marks":[{"type":"bold"}]},{"type":"hardBreak"},{"type":"text","text":"c"}]},
            {"type":"bulletList","content":[{"type":"listItem","content":[{"type":"paragraph","content":[{"type":"text","text":"item"}]}]}]},
            {"type":"image","attrs":{"src":"/x.jpg","caption":"Cap"}},
            {"type":"legacyHtml","attrs":{"html":"<table><tr><td>cell &amp; more</td></tr></table>"}}
        ]});
        assert_eq!(plain_text(&doc), "Title\na b\nc\nitem\nCap\ncell & more");
    }
}
