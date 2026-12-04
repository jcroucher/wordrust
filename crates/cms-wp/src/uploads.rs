//! WordPress upload URLs and URL rewriting.

use lol_html::html_content::Element;
use lol_html::{RewriteStrSettings, element, rewrite_str};
use serde_json::Value;

/// A file under `wp-content/uploads/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadPath {
    /// Path after `wp-content/uploads/` exactly as in the URL (percent-decoded),
    /// e.g. `2024/03/harbour-300x46.jpg`.
    pub relative: String,
    /// The same path with WordPress's derived-file suffixes removed
    /// (`-300x46`, `-scaled`, `-rotated`, `-e1700000000`), e.g.
    /// `2024/03/harbour.jpg`. All sizes of one attachment share it.
    pub canonical: String,
    /// `(width, height)` for a generated size variant.
    pub size: Option<(u32, u32)>,
}

const MARKER: &str = "/wp-content/uploads/";

/// Recognises a WordPress uploads URL (absolute, protocol-relative or
/// root-relative). Query strings and fragments are ignored.
pub fn parse_upload_url(url: &str) -> Option<UploadPath> {
    let at = url.find(MARKER)?;
    let rest = &url[at + MARKER.len()..];
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let relative = percent_decode(rest);
    if relative.is_empty() || relative.ends_with('/') || relative.split('/').any(|s| s == "..") {
        return None;
    }
    let (dir, file) = match relative.rsplit_once('/') {
        Some((d, f)) => (Some(d), f),
        None => (None, relative.as_str()),
    };
    let (stem, ext) = file.rsplit_once('.')?;
    let (stem, size) = strip_size(stem);
    let stem = strip_suffix_variants(stem);
    let canonical_file = format!("{stem}.{}", ext.to_ascii_lowercase());
    let canonical = match dir {
        Some(d) => format!("{d}/{canonical_file}"),
        None => canonical_file,
    };
    Some(UploadPath {
        relative,
        canonical,
        size,
    })
}

/// Canonical key for an `_wp_attached_file` value such as `2024/03/harbour-scaled.jpg`.
pub fn canonical_upload_path(attached_file: &str) -> Option<String> {
    parse_upload_url(&format!("{MARKER}{attached_file}")).map(|p| p.canonical)
}

/// `name-300x200` → (`name`, Some((300, 200))).
fn strip_size(stem: &str) -> (&str, Option<(u32, u32)>) {
    if let Some((base, dims)) = stem.rsplit_once('-')
        && let Some((w, h)) = dims.split_once('x')
        && let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>())
        && !base.is_empty()
        && dims.bytes().all(|b| b.is_ascii_digit() || b == b'x')
    {
        return (base, Some((w, h)));
    }
    (stem, None)
}

fn strip_suffix_variants(mut stem: &str) -> &str {
    loop {
        let before = stem;
        for suffix in ["-scaled", "-rotated"] {
            if let Some(s) = stem.strip_suffix(suffix)
                && !s.is_empty()
            {
                stem = s;
            }
        }
        // Image-editor copies: `name-e1700000000123`.
        if let Some((base, ts)) = stem.rsplit_once("-e")
            && !base.is_empty()
            && (10..=13).contains(&ts.len())
            && ts.bytes().all(|b| b.is_ascii_digit())
        {
            stem = base;
        }
        if stem == before {
            return stem;
        }
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(v) = hex {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Rewrites URLs in `src`, `href`, `srcset` and `poster` attributes.
/// `map` returns the replacement for a URL, or `None` to keep it. On a
/// rewriter error the input is returned unchanged.
pub fn rewrite_html_urls(html: &str, map: &dyn Fn(&str) -> Option<String>) -> String {
    let rewrite_attr = |el: &mut Element, name: &str| {
        if let Some(v) = el.get_attribute(name) {
            let new = if name == "srcset" {
                rewrite_srcset(&v, map)
            } else {
                map(v.trim())
            };
            if let Some(n) = new {
                let _ = el.set_attribute(name, &n);
            }
        }
    };
    let result = rewrite_str(
        html,
        RewriteStrSettings::new().append_element_content_handler(element!(
            "[src], [href], [srcset], [poster]",
            |el| {
                for name in ["src", "href", "srcset", "poster"] {
                    rewrite_attr(el, name);
                }
                Ok(())
            }
        )),
    );
    result.unwrap_or_else(|_| html.to_string())
}

fn rewrite_srcset(v: &str, map: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let mut changed = false;
    let parts: Vec<String> = v
        .split(',')
        .map(|part| {
            let part = part.trim();
            let (url, desc) = part.split_once(char::is_whitespace).unwrap_or((part, ""));
            match map(url) {
                Some(n) => {
                    changed = true;
                    if desc.is_empty() {
                        n
                    } else {
                        format!("{n} {}", desc.trim())
                    }
                }
                None => part.to_string(),
            }
        })
        .collect();
    changed.then(|| parts.join(", "))
}

/// Which kind of URL is being mapped in a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlKind {
    /// Image `src` (image nodes, gallery images).
    Media,
    /// Link mark `href`.
    Link,
    /// A URL inside `legacyHtml` markup.
    Html,
}

/// Rewrites URLs throughout a Tiptap document: image and gallery `src`, link
/// `href`, and `src`/`href`/`srcset` inside `legacyHtml`.
pub fn rewrite_doc_urls(doc: &mut Value, map: &dyn Fn(UrlKind, &str) -> Option<String>) {
    walk(doc, map, 0);
}

fn walk(node: &mut Value, map: &dyn Fn(UrlKind, &str) -> Option<String>, depth: usize) {
    if depth > 64 {
        return;
    }
    let kind = node
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    match kind.as_str() {
        "image" | "audio" => set_url(node.pointer_mut("/attrs/src"), UrlKind::Media, map),
        "video" => {
            set_url(node.pointer_mut("/attrs/src"), UrlKind::Media, map);
            set_url(node.pointer_mut("/attrs/poster"), UrlKind::Media, map);
        }
        "gallery" => {
            if let Some(images) = node
                .pointer_mut("/attrs/images")
                .and_then(Value::as_array_mut)
            {
                for img in images {
                    set_url(img.get_mut("src"), UrlKind::Media, map);
                }
            }
        }
        "legacyHtml" => {
            if let Some(Value::String(html)) = node.pointer_mut("/attrs/html") {
                *html = rewrite_html_urls(html, &|u| map(UrlKind::Html, u));
            }
        }
        _ => {}
    }
    if let Some(marks) = node.get_mut("marks").and_then(Value::as_array_mut) {
        for m in marks {
            if m.get("type").and_then(Value::as_str) == Some("link") {
                set_url(m.pointer_mut("/attrs/href"), UrlKind::Link, map);
            }
        }
    }
    if let Some(children) = node.get_mut("content").and_then(Value::as_array_mut) {
        for c in children {
            walk(c, map, depth + 1);
        }
    }
}

fn set_url(slot: Option<&mut Value>, kind: UrlKind, map: &dyn Fn(UrlKind, &str) -> Option<String>) {
    if let Some(Value::String(s)) = slot
        && let Some(n) = map(kind, s)
    {
        *s = n;
    }
}

/// Calls `f` with the attribute map of every image node and gallery image,
/// e.g. to replace `wpId` with the CMS media id.
pub fn for_each_image_mut(doc: &mut Value, f: &mut dyn FnMut(&mut serde_json::Map<String, Value>)) {
    fn go(node: &mut Value, f: &mut dyn FnMut(&mut serde_json::Map<String, Value>), depth: usize) {
        if depth > 64 {
            return;
        }
        match node.get("type").and_then(Value::as_str) {
            Some("image") => {
                if let Some(a) = node.get_mut("attrs").and_then(Value::as_object_mut) {
                    f(a);
                }
            }
            Some("gallery") => {
                if let Some(images) = node
                    .pointer_mut("/attrs/images")
                    .and_then(Value::as_array_mut)
                {
                    for img in images.iter_mut().filter_map(Value::as_object_mut) {
                        f(img);
                    }
                }
            }
            _ => {}
        }
        if let Some(children) = node.get_mut("content").and_then(Value::as_array_mut) {
            for c in children {
                go(c, f, depth + 1);
            }
        }
    }
    go(doc, f, 0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn upload_urls() {
        let p =
            parse_upload_url("https://ex.test/wp-content/uploads/2024/03/harbour-300x46.jpg?ver=1")
                .expect("p");
        assert_eq!(p.relative, "2024/03/harbour-300x46.jpg");
        assert_eq!(p.canonical, "2024/03/harbour.jpg");
        assert_eq!(p.size, Some((300, 46)));
        for u in [
            "/wp-content/uploads/2024/03/harbour-scaled.jpg",
            "//cdn.ex/wp-content/uploads/2024/03/harbour.JPG",
            "https://ex.test/wp-content/uploads/2024/03/harbour-e1700000000123-150x150.jpg",
            "https://ex.test/wp-content/uploads/2024/03/harbour-rotated.jpg",
        ] {
            assert_eq!(
                parse_upload_url(u).map(|p| p.canonical).as_deref(),
                Some("2024/03/harbour.jpg"),
                "{u}"
            );
        }
        assert_eq!(
            parse_upload_url(
                "https://ex.test/wp-content/uploads/sites/2/2024/01/my%20file-1x1.png"
            )
            .map(|p| p.canonical)
            .as_deref(),
            Some("sites/2/2024/01/my file.png")
        );
        assert_eq!(
            parse_upload_url("https://ex.test/wp-content/uploads/2024/03/").map(|p| p.canonical),
            None
        );
        assert_eq!(
            parse_upload_url("https://ex.test/wp-content/uploads/../x.jpg"),
            None
        );
        assert_eq!(parse_upload_url("https://ex.test/2024/03/hello/"), None);
        // A real file named like a size stays itself.
        assert_eq!(
            parse_upload_url("/wp-content/uploads/x-mas.jpg")
                .map(|p| p.canonical)
                .as_deref(),
            Some("x-mas.jpg")
        );
    }

    #[test]
    fn rewrites_html() {
        let html =
            r#"<img src="/old/a.jpg" srcset="/old/a.jpg 1x, /keep.jpg 2x"><a href="/old/p">x</a>"#;
        let out = rewrite_html_urls(html, &|u| {
            u.strip_prefix("/old/").map(|r| format!("/new/{r}"))
        });
        assert_eq!(
            out,
            r#"<img src="/new/a.jpg" srcset="/new/a.jpg 1x, /keep.jpg 2x"><a href="/new/p">x</a>"#
        );
    }

    #[test]
    fn rewrites_docs() {
        let mut doc = json!({"type":"doc","content":[
            {"type":"image","attrs":{"src":"/old/a.jpg","wpId":5}},
            {"type":"paragraph","content":[{"type":"text","text":"x","marks":[{"type":"link","attrs":{"href":"/old/p"}}]}]},
            {"type":"gallery","attrs":{"images":[{"src":"/old/b.jpg"}]}},
            {"type":"legacyHtml","attrs":{"html":"<img src=\"/old/c.jpg\">"}}
        ]});
        rewrite_doc_urls(&mut doc, &|_, u| {
            u.strip_prefix("/old/").map(|r| format!("/new/{r}"))
        });
        assert!(!doc.to_string().contains("/old/"), "{doc}");
        let mut n = 0;
        for_each_image_mut(&mut doc, &mut |a| {
            a.remove("wpId");
            a.insert("mediaId".into(), json!("m"));
            n += 1;
        });
        assert_eq!(n, 2);
        assert_eq!(doc["content"][0]["attrs"]["mediaId"], "m");
    }
}
