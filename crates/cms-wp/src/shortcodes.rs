//! Shortcode matching and attribute parsing, following WordPress 7.1.3
//! `get_shortcode_regex()` and `shortcode_parse_atts()`.
//!
//! WordPress only matches *registered* tags. An importer can't know which
//! plugins were active, so [`find_shortcodes`] treats a bracketed tag as a
//! shortcode when it is a known core/plugin tag, or when it has attributes,
//! a closing tag, a self-closing slash, or a `_`/`-` in its name. A bare
//! `[word]` (footnote markers, "[sic]") stays text.

use regex::Regex;
use std::sync::LazyLock;

/// Tags recognised even without attributes or a closing tag.
const KNOWN_TAGS: &[&str] = &[
    "caption",
    "wp_caption",
    "gallery",
    "embed",
    "audio",
    "video",
    "playlist",
    "contact-form-7",
    "contact-form",
    "gravityform",
    "wpforms",
    "ninja_form",
    "formidable",
    "woocommerce_cart",
    "woocommerce_checkout",
    "woocommerce_my_account",
    "products",
    "product",
    "toc",
    "table",
    "su_button",
    "et_pb_section",
    "vc_row",
    "fusion_builder_container",
];

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShortcodeAttrs {
    /// `key=value` pairs, keys lower-cased, in source order.
    pub named: Vec<(String, String)>,
    /// Values without a key.
    pub positional: Vec<String>,
}

impl ShortcodeAttrs {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.named
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shortcode {
    pub tag: String,
    pub attrs: ShortcodeAttrs,
    /// Content of an enclosing shortcode (`[x]content[/x]`).
    pub content: Option<String>,
    /// Byte range of the whole match in the input.
    pub start: usize,
    pub end: usize,
    /// `[[tag]]`: WordPress outputs the literal `[tag]`.
    pub escaped: bool,
    /// The matched source text.
    pub source: String,
}

fn is_tag_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Finds top-level shortcodes left to right, skipping any that start inside
/// an HTML tag (`<a href="[x]">`), as `do_shortcode()` handles those separately.
pub fn find_shortcodes(text: &str) -> Vec<Shortcode> {
    let in_tag = tag_mask(text);
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = text.get(pos..).and_then(|s| s.find('[')) {
        let start = pos + rel;
        if in_tag(start) {
            pos = start + 1;
            continue;
        }
        match match_at(text, start) {
            Some(sc) if is_probable(&sc) => {
                pos = sc.end;
                out.push(sc);
            }
            _ => pos = start + 1,
        }
    }
    out
}

/// Returns a predicate telling whether a byte offset lies inside an HTML tag.
fn tag_mask(text: &str) -> impl Fn(usize) -> bool {
    let mut ranges = Vec::new();
    let mut offset = 0;
    for (is_tag, s) in crate::wpautop::html_split(text) {
        if is_tag {
            ranges.push((offset, offset + s.len()));
        }
        offset += s.len();
    }
    move |p| ranges.iter().any(|&(a, b)| p > a && p < b)
}

fn is_probable(sc: &Shortcode) -> bool {
    KNOWN_TAGS.contains(&sc.tag.as_str())
        || !sc.attrs.named.is_empty()
        || !sc.attrs.positional.is_empty()
        || sc.content.is_some()
        || sc.source.contains("/]")
        || sc.tag.contains(['_', '-'])
}

/// One application of the shortcode regex at `start` (which holds `[`).
fn match_at(text: &str, start: usize) -> Option<Shortcode> {
    let b = text.as_bytes();
    let mut i = start + 1;
    let open_escape = b.get(i) == Some(&b'[');
    if open_escape {
        i += 1;
    }
    let tag_start = i;
    while i < b.len() && is_tag_char(b[i] as char) {
        i += 1;
    }
    if i == tag_start {
        return None;
    }
    let tag = &text[tag_start..i];
    // (?![\w-]) is implied by the greedy scan above.
    // Attribute text: no `]`, and `/` only when not followed by `]`.
    let attr_start = i;
    loop {
        match b.get(i) {
            None => return None,
            Some(b']') => break,
            Some(b'/') if b.get(i + 1) == Some(&b']') => break,
            Some(_) => i += 1,
        }
    }
    let attr_text = &text[attr_start..i];
    let mut content = None;
    let self_closing = b[i] == b'/';
    if self_closing {
        i += 2;
    } else {
        i += 1;
        let closer = format!("[/{tag}]");
        if let Some(rel) = text[i..].find(&closer) {
            content = Some(text[i..i + rel].to_string());
            i += rel + closer.len();
        }
    }
    let close_escape = b.get(i) == Some(&b']');
    if close_escape {
        i += 1;
    }
    let source = text[start..i].to_string();
    Some(Shortcode {
        tag: tag.to_string(),
        attrs: parse_atts(attr_text),
        content,
        start,
        end: i,
        escaped: open_escape && close_escape,
        source,
    })
}

static ATTS: LazyLock<Regex> = LazyLock::new(|| {
    let w = r"[A-Za-z0-9_-]";
    let s = r"[\t\n\x0B\x0C\r ]";
    let ns = r"[^\t\n\x0B\x0C\r ]";
    Regex::new(&format!(
        r#"({w}+){s}*={s}*"([^"]*)"(?:{s}|$)|({w}+){s}*={s}*'([^']*)'(?:{s}|$)|({w}+){s}*={s}*([^\t\n\x0B\x0C\r '"]+)(?:{s}|$)|"([^"]*)"(?:{s}|$)|'([^']*)'(?:{s}|$)|({ns}+)(?:{s}|$)"#
    ))
    .unwrap_or_else(|e| panic!("bad shortcode attribute regex: {e}"))
});

/// `shortcode_parse_atts()`.
pub fn parse_atts(text: &str) -> ShortcodeAttrs {
    let text: String = {
        let mut out = String::with_capacity(text.len());
        let mut prev_replaced = false;
        for c in text.chars() {
            if c == '\u{a0}' || c == '\u{200b}' {
                if !prev_replaced {
                    out.push(' ');
                }
                prev_replaced = true;
            } else {
                out.push(c);
                prev_replaced = false;
            }
        }
        out
    };
    let mut atts = ShortcodeAttrs::default();
    for m in ATTS.captures_iter(&text) {
        let g = |i: usize| m.get(i).map(|x| x.as_str());
        if let (Some(k), Some(v)) = (g(1).filter(|s| !s.is_empty()), g(2)) {
            atts.named.push((k.to_lowercase(), stripcslashes(v)));
        } else if let (Some(k), Some(v)) = (g(3).filter(|s| !s.is_empty()), g(4)) {
            atts.named.push((k.to_lowercase(), stripcslashes(v)));
        } else if let (Some(k), Some(v)) = (g(5).filter(|s| !s.is_empty()), g(6)) {
            atts.named.push((k.to_lowercase(), stripcslashes(v)));
        } else if let Some(v) = g(7).filter(|s| !s.is_empty()) {
            atts.positional.push(stripcslashes(v));
        } else if let Some(v) = g(8).filter(|s| !s.is_empty()) {
            atts.positional.push(stripcslashes(v));
        } else if let Some(v) = g(9) {
            atts.positional.push(stripcslashes(v));
        }
    }
    // Reject any unclosed HTML elements.
    // `/^[^<]*+(?:<[^>]*+>[^<]*+)*+$/`: every `<` must be closed by a later `>`.
    let balanced = |v: &str| {
        let mut open = false;
        for c in v.chars() {
            match c {
                '<' if !open => open = true,
                '>' if open => open = false,
                _ => {}
            }
        }
        !open
    };
    for (_, v) in atts.named.iter_mut() {
        if v.contains('<') && !balanced(v) {
            v.clear();
        }
    }
    for v in atts.positional.iter_mut() {
        if v.contains('<') && !balanced(v) {
            v.clear();
        }
    }
    atts
}

/// PHP `stripcslashes()`: C-style escapes.
fn stripcslashes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(n) = chars.next() else {
            break;
        };
        match n {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'a' => out.push('\x07'),
            'v' => out.push('\x0b'),
            'b' => out.push('\x08'),
            'f' => out.push('\x0c'),
            'x' => {
                let mut v = 0u32;
                let mut n_digits = 0;
                while n_digits < 2 {
                    match chars.peek().and_then(|c| c.to_digit(16)) {
                        Some(d) => {
                            v = v * 16 + d;
                            chars.next();
                            n_digits += 1;
                        }
                        None => break,
                    }
                }
                if n_digits == 0 {
                    out.push('x');
                } else if let Some(ch) = char::from_u32(v) {
                    out.push(ch);
                }
            }
            '0'..='7' => {
                let mut v = n.to_digit(8).unwrap_or(0);
                for _ in 0..2 {
                    match chars.peek().and_then(|c| c.to_digit(8)) {
                        Some(d) => {
                            v = v * 8 + d;
                            chars.next();
                        }
                        None => break,
                    }
                }
                if let Some(ch) = char::from_u32(v & 0xff) {
                    out.push(ch);
                }
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_enclosing_self_closing_and_escaped() {
        let t = r#"a [caption id="x" width="300"]<img src="a.jpg" /> Cap[/caption] b [gallery ids="1,2"] [contact-form-7 id="1" /] [[gallery]] [sic] [1]"#;
        let found = find_shortcodes(t);
        let tags: Vec<_> = found.iter().map(|s| (s.tag.as_str(), s.escaped)).collect();
        assert_eq!(
            tags,
            vec![
                ("caption", false),
                ("gallery", false),
                ("contact-form-7", false),
                ("gallery", true)
            ]
        );
        assert_eq!(
            found[0].content.as_deref(),
            Some(r#"<img src="a.jpg" /> Cap"#)
        );
        assert_eq!(found[0].attrs.get("width"), Some("300"));
        assert_eq!(found[1].attrs.get("ids"), Some("1,2"));
    }

    #[test]
    fn skips_shortcodes_inside_tags() {
        let found = find_shortcodes(r#"<a href="[gallery]">x</a> [gallery]"#);
        assert_eq!(found.len(), 1);
        assert!(found[0].start > 20);
    }

    #[test]
    fn unterminated_is_text() {
        assert!(find_shortcodes("[gallery ids=\"1\" never closed").is_empty());
    }
}
