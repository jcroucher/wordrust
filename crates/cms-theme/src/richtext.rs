//! The rich-text HTML cache (PLAN §7 tier 3). Templates only ever see cached HTML,
//! never the Tiptap AST: S6 measured 1,385 µs per page for AST-in-context versus
//! 91 µs for cached HTML.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use moka::sync::Cache;
use serde_json::Value;

/// Rendered rich text: the HTML and a plain-text version for excerpts.
#[derive(Debug)]
pub struct Rendered {
    pub html: String,
    pub text: String,
}

/// Cache key: (type id, object id, version, field). A save bumps the version,
/// so stale entries are never read and age out by size.
type Key = (String, String, i64, String);

pub struct RichTextCache {
    cache: Cache<Key, Arc<Rendered>>,
    renders: AtomicU64,
}

/// Cache budget in bytes of HTML + text.
const CAPACITY_BYTES: u64 = 64 * 1024 * 1024;

impl Default for RichTextCache {
    fn default() -> Self {
        Self::new(CAPACITY_BYTES)
    }
}

impl RichTextCache {
    pub fn new(capacity_bytes: u64) -> Self {
        Self {
            cache: Cache::builder()
                .max_capacity(capacity_bytes)
                .weigher(|_k: &Key, v: &Arc<Rendered>| {
                    u32::try_from(v.html.len() + v.text.len()).unwrap_or(u32::MAX)
                })
                .build(),
            renders: AtomicU64::new(0),
        }
    }

    /// The rendered `field` of `object` (an API-shape object). Objects without an
    /// id or version (never the case for stored objects) are rendered uncached.
    pub fn get(&self, object: &Value, field: &str) -> Arc<Rendered> {
        let doc = object.get(field).unwrap_or(&Value::Null);
        let key = (
            object.get("type").and_then(Value::as_str),
            object.get("id").and_then(Value::as_str),
            object.get("version").and_then(Value::as_i64),
        );
        match key {
            (Some(ty), Some(id), Some(version)) => self.cache.get_with(
                (ty.to_string(), id.to_string(), version, field.to_string()),
                || self.render(doc),
            ),
            _ => self.render(doc),
        }
    }

    /// A rich-text document stored inside `object` at `field` (e.g. a page
    /// section's setting, `sections/intro/body`), cached like a field.
    pub fn get_nested(&self, object: &Value, field: &str, doc: &Value) -> Arc<Rendered> {
        let key = (
            object.get("type").and_then(Value::as_str),
            object.get("id").and_then(Value::as_str),
            object.get("version").and_then(Value::as_i64),
        );
        match key {
            (Some(ty), Some(id), Some(version)) => self.cache.get_with(
                (ty.to_string(), id.to_string(), version, field.to_string()),
                || self.render(doc),
            ),
            _ => self.render(doc),
        }
    }

    /// How many times rich text was actually rendered (cache misses).
    pub fn renders(&self) -> u64 {
        self.renders.load(Ordering::Relaxed)
    }

    fn render(&self, doc: &Value) -> Arc<Rendered> {
        self.renders.fetch_add(1, Ordering::Relaxed);
        if doc.is_null() {
            return Arc::new(Rendered {
                html: String::new(),
                text: String::new(),
            });
        }
        let out = cms_richtext::render_with_warnings(doc);
        for w in &out.warnings {
            tracing::warn!(warning = %w, "rich text");
        }
        Arc::new(Rendered {
            html: out.html,
            text: cms_richtext::plain_text(doc),
        })
    }
}

/// The first `words` words of `text`, with an ellipsis when cut.
pub fn excerpt(text: &str, words: usize) -> String {
    let mut parts = text.split_whitespace();
    let head: Vec<&str> = parts.by_ref().take(words).collect();
    let mut out = head.join(" ");
    if parts.next().is_some() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(version: i64, text: &str) -> Value {
        json!({"type": "core.page", "id": "a", "version": version, "body":
            {"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": text}]}]}})
    }

    #[test]
    fn caches_by_version() {
        let c = RichTextCache::default();
        assert_eq!(c.get(&obj(1, "one"), "body").html, "<p>one</p>");
        assert_eq!(c.get(&obj(1, "ignored"), "body").html, "<p>one</p>");
        assert_eq!(c.renders(), 1);
        assert_eq!(c.get(&obj(2, "two"), "body").text, "two");
        assert_eq!(c.renders(), 2);
    }

    #[test]
    fn excerpts_cut_on_words() {
        assert_eq!(excerpt("a b c", 5), "a b c");
        assert_eq!(excerpt("a  b\nc d", 2), "a b…");
    }
}
