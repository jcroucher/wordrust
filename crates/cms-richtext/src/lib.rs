//! Tiptap JSON → HTML.
//!
//! The core node set (StarterKit + Image) matches `@tiptap/html` 3.31 byte for
//! byte; see `tests/goldens.rs`. Semantics copied from Tiptap/ProseMirror:
//! - marks are ordered by schema rank (link first, then bold, code, italic,
//!   strike, underline), not by JSON order;
//! - adjacent text nodes keep shared leading marks open (DOMSerializer);
//! - text escapes `& < >`; attributes escape `& "`;
//! - link defaults `target="_blank" rel="noopener noreferrer nofollow"`;
//!   an explicit `null` removes them; disallowed schemes render `href=""`.
//!
//! Content-slice nodes (`legacyHtml`, `embed`, `gallery`, captioned `image`)
//! are described in `docs/slices/content-slice.md`.

mod escape;
mod marks;
mod render;
mod sanitize;
mod text;

pub use sanitize::{IFRAME_HOSTS, sanitize_legacy_html};
use serde_json::Value;

/// Rendered HTML plus any warnings (unknown nodes, over-deep documents).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rendered {
    pub html: String,
    pub warnings: Vec<String>,
}

/// Renders a Tiptap document (or any node) to HTML. Never panics.
pub fn render(doc: &Value) -> String {
    render_with_warnings(doc).html
}

/// Like [`render`], also returning warnings.
pub fn render_with_warnings(doc: &Value) -> Rendered {
    let mut r = render::Renderer::new();
    r.node(doc, 0);
    Rendered {
        html: r.out,
        warnings: r.warnings,
    }
}

/// Parses JSON text and renders it.
pub fn render_json(json: &str) -> Result<String, serde_json::Error> {
    Ok(render(&serde_json::from_str(json)?))
}

/// Plain text of a document for excerpts and search: block boundaries become
/// newlines, image captions and legacy HTML text are included.
pub fn plain_text(doc: &Value) -> String {
    text::plain_text(doc)
}

/// Whether `id` may be an element id in rendered rich text: a letter, then
/// up to 63 letters, digits, `-` and `_`. Anything else (spaces, quotes,
/// markup) is dropped.
pub fn anchor_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod anchor_tests {
    use serde_json::json;

    #[test]
    fn headings_carry_plain_anchor_ids() {
        let doc = |id: &str| json!({"type": "doc", "content": [{"type": "heading", "attrs": {"level": 2, "id": id}, "content": [{"type": "text", "text": "Getting there"}]}]});
        assert_eq!(
            super::render(&doc("getting-there")),
            r#"<h2 id="getting-there">Getting there</h2>"#
        );
        assert_eq!(super::render(&doc("\"><script>")), "<h2>Getting there</h2>");
        assert!(
            super::anchor_id("toc_container")
                && !super::anchor_id("")
                && !super::anchor_id("a b")
                && !super::anchor_id(&"a".repeat(65))
        );
    }
}
