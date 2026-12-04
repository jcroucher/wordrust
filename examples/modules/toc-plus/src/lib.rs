//! Table of Contents Plus, converted (its defaults): on a page with four
//! headings or more, a numbered table of contents before the first heading,
//! linking to anchors the headings get. Nested headings are listed at one
//! level here [I].

use cms_sdk::prelude::*;
use serde_json::{Value, json};

/// Headings a page needs before it gets a table (the plugin's default).
const MIN_HEADINGS: usize = 4;

fn text_of(node: &Value) -> String {
    match node.get("text").and_then(Value::as_str) {
        Some(t) => t.to_string(),
        None => node["content"]
            .as_array()
            .into_iter()
            .flatten()
            .map(text_of)
            .collect(),
    }
}

/// The anchor for a heading: lowercase words joined by `-`, as the plugin's.
fn anchor(text: &str) -> String {
    let mut out = String::new();
    for c in text.to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if (c.is_whitespace() || c == '-') && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.starts_with(|c: char| c.is_ascii_alphabetic()) {
        out
    } else {
        format!("h-{out}")
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cms::filter("render.content.transform@1")]
pub fn toc(mut c: ContentDoc, _ctx: &Ctx) -> Result<ContentDoc> {
    if c.type_id != "core.page" {
        return Ok(c);
    }
    let Some(nodes) = c.doc.get_mut("content").and_then(Value::as_array_mut) else {
        return Ok(c);
    };
    let headings: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n["type"] == "heading")
        .map(|(i, _)| i)
        .collect();
    if headings.len() < MIN_HEADINGS {
        return Ok(c);
    }
    let mut seen: Vec<String> = Vec::new();
    let mut items = String::new();
    for (n, &i) in headings.iter().enumerate() {
        let text = text_of(&nodes[i]);
        let mut id = anchor(&text);
        if seen.contains(&id) {
            id = format!("{id}-{}", n + 1);
        }
        seen.push(id.clone());
        nodes[i]["attrs"]["id"] = json!(id);
        items.push_str(&format!(
            "<li><a href=\"#{id}\"><span class=\"toc_number toc_depth_1\">{}.</span> {}</a></li>",
            n + 1,
            escape(&text)
        ));
    }
    let table = format!(
        "<div id=\"toc_container\" class=\"no_bullets toc_numbered\"><p class=\"toc_title\">Contents</p><ul class=\"toc_list\">{items}</ul></div>"
    );
    nodes.insert(
        headings[0],
        json!({ "type": "legacyHtml", "attrs": { "html": table } }),
    );
    Ok(c)
}

cms::export! { filters: [toc] }

#[cfg(test)]
mod tests {
    #[test]
    fn anchors() {
        assert_eq!(super::anchor("Getting there"), "getting-there");
        assert_eq!(super::anchor("What's on — today!"), "whats-on-today");
        assert_eq!(super::anchor("2026 plans"), "h-2026-plans");
    }
}
