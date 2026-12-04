//! Sanitising policy for `legacyHtml` nodes (imported WordPress HTML that has
//! no structured equivalent). Scripts, event handlers, inline styles and
//! unknown iframes are removed.

use std::collections::HashSet;
use std::sync::LazyLock;

/// Hosts whose iframes are kept (common oEmbed providers). Everything else is dropped.
pub const IFRAME_HOSTS: &[&str] = &[
    "www.youtube.com",
    "youtube.com",
    "www.youtube-nocookie.com",
    "player.vimeo.com",
    "w.soundcloud.com",
    "open.spotify.com",
    "www.google.com",
];

static POLICY: LazyLock<ammonia::Builder<'static>> = LazyLock::new(|| {
    let mut b = ammonia::Builder::default();
    // Drop script/style bodies, not just the tags.
    b.clean_content_tags(
        ["script", "style", "noscript", "template"]
            .into_iter()
            .collect(),
    );
    b.add_tags(&[
        "figure",
        "figcaption",
        "iframe",
        "video",
        "audio",
        "source",
        "picture",
        "cite",
        "details",
        "summary",
        "mark",
    ]);
    // `id` for in-page anchors (a table of contents' targets), only as a
    // plain identifier.
    b.add_generic_attributes(&["class", "title", "lang", "dir", "id"]);
    b.add_tag_attributes("img", &["srcset", "sizes", "loading", "decoding"]);
    b.add_tag_attributes(
        "iframe",
        &[
            "src",
            "width",
            "height",
            "title",
            "allow",
            "allowfullscreen",
            "loading",
        ],
    );
    b.add_tag_attributes(
        "video",
        &["src", "controls", "width", "height", "poster", "preload"],
    );
    b.add_tag_attributes("audio", &["src", "controls", "preload"]);
    b.add_tag_attributes("source", &["src", "srcset", "type", "media"]);
    b.add_tag_attributes("td", &["colspan", "rowspan"]);
    b.add_tag_attributes("th", &["colspan", "rowspan", "scope"]);
    b.set_tag_attribute_value(
        "iframe",
        "sandbox",
        "allow-scripts allow-same-origin allow-presentation allow-popups",
    );
    b.set_tag_attribute_value(
        "iframe",
        "referrerpolicy",
        "strict-origin-when-cross-origin",
    );
    b.attribute_filter(|tag, attr, value| {
        if tag == "iframe" && attr == "src" {
            return iframe_src_allowed(value).then(|| value.into());
        }
        if attr == "id" {
            return crate::anchor_id(value).then(|| value.into());
        }
        Some(value.into())
    });
    let schemes: HashSet<&str> = ["http", "https", "mailto", "tel"].into_iter().collect();
    b.url_schemes(schemes);
    b
});

fn iframe_src_allowed(src: &str) -> bool {
    let Some(rest) = src.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    IFRAME_HOSTS.contains(&host)
}

/// Sanitises HTML for a `legacyHtml` node. Safe to call on untrusted input.
pub fn sanitize_legacy_html(html: &str) -> String {
    POLICY.clean(html).to_string()
}

/// Strips all tags and decodes the basic entities, for plain-text extraction.
pub(crate) fn strip_tags(html: &str) -> String {
    static TEXT_ONLY: LazyLock<ammonia::Builder<'static>> = LazyLock::new(|| {
        let mut b = ammonia::Builder::empty();
        b.clean_content_tags(["script", "style"].into_iter().collect());
        b
    });
    TEXT_ONLY
        .clean(html)
        .to_string()
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_scripts_handlers_and_styles() {
        let out = sanitize_legacy_html(
            r#"<div class="callout" onclick="alert(1)" style="color:red"><script>alert('x')</script><style>p{}</style>Custom <b>HTML</b></div>"#,
        );
        assert_eq!(out, r#"<div class="callout">Custom <b>HTML</b></div>"#);
    }

    #[test]
    fn ids_only_as_plain_identifiers() {
        assert_eq!(
            sanitize_legacy_html(
                r##"<div id="toc_container"><a href="#getting-there">x</a></div><p id="bad id">y</p><p id="1x">z</p>"##
            ),
            r##"<div id="toc_container"><a href="#getting-there" rel="noopener noreferrer">x</a></div><p>y</p><p>z</p>"##
        );
    }

    #[test]
    fn iframes_only_from_allowed_hosts() {
        let ok = sanitize_legacy_html(
            r#"<iframe src="https://www.youtube.com/embed/x" width="560"></iframe>"#,
        );
        assert!(
            ok.contains(r#"src="https://www.youtube.com/embed/x""#),
            "{ok}"
        );
        assert!(ok.contains("sandbox="), "{ok}");
        let bad = sanitize_legacy_html(r#"<iframe src="https://evil.example/x"></iframe>"#);
        assert!(!bad.contains("evil"), "{bad}");
        let http =
            sanitize_legacy_html(r#"<iframe src="http://www.youtube.com/embed/x"></iframe>"#);
        assert!(!http.contains("youtube"), "{http}");
    }

    #[test]
    fn javascript_links_removed() {
        let out = sanitize_legacy_html(r#"<a href="javascript:alert(1)">x</a>"#);
        assert!(!out.contains("javascript"), "{out}");
    }

    #[test]
    fn strips_to_text() {
        assert_eq!(
            strip_tags("<p>a &amp; <b>b</b><script>x</script></p>"),
            "a & b"
        );
    }
}
