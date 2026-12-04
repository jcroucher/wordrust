//! HTML escaping as ProseMirror's DOMSerializer + `@tiptap/html` emit it:
//! text escapes `& < >`, attribute values escape `& "`.

pub(crate) fn text(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

pub(crate) fn attr(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

/// Writes ` name="value"` with the value escaped.
pub(crate) fn push_attr(out: &mut String, name: &str, value: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    attr(out, value);
    out.push('"');
}

/// Tiptap's `isAllowedUri`: relative URLs and an allow-list of schemes.
/// Anything else becomes an empty string.
pub(crate) fn safe_href(href: &str) -> &str {
    const ALLOWED: [&str; 10] = [
        "http", "https", "ftp", "ftps", "mailto", "tel", "callto", "sms", "cid", "xmpp",
    ];
    let cleaned: String = href
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    if let Some((scheme, _)) = cleaned.split_once(':') {
        let looks_like_scheme = scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
        if looks_like_scheme && !ALLOWED.contains(&scheme.to_ascii_lowercase().as_str()) {
            return "";
        }
    }
    href
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hrefs() {
        assert_eq!(safe_href("javascript:alert(1)"), "");
        assert_eq!(safe_href(" JaVa\tScript:x"), "");
        assert_eq!(safe_href("data:text/html,x"), "");
        assert_eq!(safe_href("/a?b=c:d"), "/a?b=c:d");
        assert_eq!(safe_href("https://e.com"), "https://e.com");
        assert_eq!(safe_href("mailto:a@b.c"), "mailto:a@b.c");
        assert_eq!(safe_href("#x"), "#x");
    }
}
