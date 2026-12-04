//! Port of `wpautop()` from WordPress 7.1.3 `wp-includes/formatting.php`.
//!
//! PCRE features the `regex` crate lacks are done by hand: the
//! `(?<!<br />)` lookbehind, the `<(script|…).*?</\1>` back-reference, and
//! `wp_replace_in_html_tags()`. `\s` is ASCII whitespace, as in non-UTF PCRE.

use regex::{Captures, Regex};
use std::sync::LazyLock;

const ALLBLOCKS: &str = "(?:table|thead|tfoot|caption|col|colgroup|tbody|tr|td|th|div|dl|dd|dt|ul|ol|li|pre|form|map|area|blockquote|address|style|p|h[1-6]|hr|fieldset|legend|section|article|aside|hgroup|header|footer|nav|figure|figcaption|details|menu|summary)";
/// PCRE `\s` without the `u` flag.
const S: &str = r"[\t\n\x0B\x0C\r ]";

fn re(pattern: &str) -> Regex {
    let p = pattern.replace("{B}", ALLBLOCKS).replace("{S}", S);
    Regex::new(&p).unwrap_or_else(|e| panic!("bad wpautop regex {p}: {e}"))
}

struct Res {
    br_br: Regex,
    open_block: Regex,
    close_block: Regex,
    hr: Regex,
    option_open: Regex,
    option_close: Regex,
    object_open: Regex,
    object_close: Regex,
    param_embed: Regex,
    media_open: Regex,
    media_close: Regex,
    source_track: Regex,
    figcaption_open: Regex,
    figcaption_close: Regex,
    multi_nl: Regex,
    para_split: Regex,
    empty_p: Regex,
    p_unclosed_div: Regex,
    p_around_block: Regex,
    p_li: Regex,
    p_blockquote: Regex,
    p_before_block: Regex,
    p_after_block: Regex,
    block_br: Regex,
    br_before_block: Regex,
    nl_end_p: Regex,
}

static RES: LazyLock<Res> = LazyLock::new(|| Res {
    br_br: re(r"<br{S}*/?>{S}*<br{S}*/?>"),
    open_block: re(r"(<{B}[\t\n\x0B\x0C\r /> ])"),
    close_block: re(r"(</{B}>)"),
    hr: re(r"(<hr{S}*?/?>)"),
    option_open: re(r"{S}*<option"),
    option_close: re(r"</option>{S}*"),
    object_open: re(r"(<object[^>]*>){S}*"),
    object_close: re(r"{S}*</object>"),
    param_embed: re(r"{S}*(</?(?:param|embed)[^>]*>){S}*"),
    media_open: re(r"([<\[](?:audio|video)[^>\]]*[>\]]){S}*"),
    media_close: re(r"{S}*([<\[]/(?:audio|video)[>\]])"),
    source_track: re(r"{S}*(<(?:source|track)[^>]*>){S}*"),
    figcaption_open: re(r"{S}*(<figcaption[^>]*>)"),
    figcaption_close: re(r"</figcaption>{S}*"),
    multi_nl: re(r"\n\n+"),
    para_split: re(r"\n{S}*\n"),
    empty_p: re(r"<p>{S}*</p>"),
    p_unclosed_div: re(r"<p>([^<]+)</(div|address|form)>"),
    p_around_block: re(r"<p>{S}*(</?{B}[^>]*>){S}*</p>"),
    p_li: re(r"<p>(<li.+?)</p>"),
    p_blockquote: re(r#"(?i)<p><blockquote((?:[^>"']|"[^"]*"|'[^']*')*)>"#),
    p_before_block: re(r"<p>{S}*(</?{B}[^>]*>)"),
    p_after_block: re(r"(</?{B}[^>]*>){S}*</p>"),
    block_br: re(r"(</?{B}[^>]*>){S}*<br />"),
    br_before_block: re(r"<br />({S}*</?(?:p|li|div|dl|dd|dt|th|pre|td|ul|ol)[^>]*>)"),
    nl_end_p: re(r"\n</p>$"),
});

fn is_s(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0B' | '\x0C' | '\r' | ' ')
}

/// Splits HTML into alternating text and tag/comment/CDATA tokens, like
/// `wp_html_split()`. Returns (is_tag, slice) pairs.
pub(crate) fn html_split(input: &str) -> Vec<(bool, &str)> {
    let mut out = Vec::new();
    let mut text_start = 0;
    let mut i = 0;
    let b = input.as_bytes();
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let end = if input[i..].starts_with("<!--") {
            input[i + 4..]
                .find("-->")
                .map_or(b.len(), |e| i + 4 + e + 3)
        } else if input[i..].starts_with("<![CDATA[") {
            input[i + 9..]
                .find("]]>")
                .map_or(b.len(), |e| i + 9 + e + 3)
        } else {
            input[i + 1..].find('>').map_or(b.len(), |e| i + 1 + e + 1)
        };
        out.push((false, &input[text_start..i]));
        out.push((true, &input[i..end]));
        i = end;
        text_start = end;
    }
    out.push((false, &input[text_start..]));
    out
}

/// `wp_replace_in_html_tags()` for a single needle.
fn replace_in_html_tags(text: &str, needle: &str, replacement: &str) -> String {
    html_split(text)
        .into_iter()
        .map(|(is_tag, s)| {
            if is_tag {
                s.replace(needle, replacement)
            } else {
                s.to_string()
            }
        })
        .collect()
}

/// `preg_replace_callback('/<(script|style|svg|math).*?<\/\1>/s', '_autop_newline_preservation_helper')`.
fn preserve_newlines_in_raw_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'outer: loop {
        // Leftmost `<name` among the four.
        let mut best: Option<(usize, &str)> = None;
        for name in ["script", "style", "svg", "math"] {
            if let Some(p) = rest.find(&format!("<{name}"))
                && best.is_none_or(|(bp, _)| p < bp)
            {
                best = Some((p, name));
            }
        }
        let Some((start, name)) = best else {
            out.push_str(rest);
            break;
        };
        let close = format!("</{name}>");
        match rest[start..].find(&close) {
            Some(rel) => {
                let end = start + rel + close.len();
                out.push_str(&rest[..start]);
                out.push_str(&rest[start..end].replace('\n', "<WPPreserveNewline />"));
                rest = &rest[end..];
            }
            None => {
                // No closer for the leftmost opener: PCRE would try later
                // positions; continue after this opener.
                out.push_str(&rest[..start + 1]);
                rest = &rest[start + 1..];
                continue 'outer;
            }
        }
    }
    out
}

/// `preg_replace('|(?<!<br />)\s*\n|', "<br />\n", $text)`.
fn newlines_to_br(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (pos, c) = chars[i];
        if !text[..pos].ends_with("<br />") && is_s(c) {
            // Greedy \s* then \n: the match ends at the last \n of the run.
            let mut j = i;
            let mut last_nl = None;
            while j < chars.len() && is_s(chars[j].1) {
                if chars[j].1 == '\n' {
                    last_nl = Some(j);
                }
                j += 1;
            }
            if let Some(nl) = last_nl {
                out.push_str("<br />\n");
                i = nl + 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Replaces double line breaks with paragraph elements, as WordPress does
/// for classic-editor content. `br` converts remaining single newlines.
pub fn wpautop(text: &str, br: bool) -> String {
    let r = &*RES;
    if text
        .trim_matches(|c: char| {
            c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\0' || c == '\x0B'
        })
        .is_empty()
    {
        return String::new();
    }
    let mut text = format!("{text}\n");

    // Pull <pre> blocks out so their whitespace is untouched.
    let mut pre_tags: Vec<(String, String)> = Vec::new();
    if text.contains("<pre") {
        let mut parts: Vec<&str> = text.split("</pre>").collect();
        let last = parts.pop().unwrap_or("");
        let mut rebuilt = String::new();
        for (i, part) in parts.iter().enumerate() {
            match part.find("<pre") {
                None => rebuilt.push_str(part),
                Some(start) => {
                    let name = format!("<pre wp-pre-tag-{i}></pre>");
                    pre_tags.push((name.clone(), format!("{}</pre>", &part[start..])));
                    rebuilt.push_str(&part[..start]);
                    rebuilt.push_str(&name);
                }
            }
        }
        rebuilt.push_str(last);
        text = rebuilt;
    }

    text = r.br_br.replace_all(&text, "\n\n").into_owned();
    text = r.open_block.replace_all(&text, "\n\n$1").into_owned();
    text = r.close_block.replace_all(&text, "$1\n\n").into_owned();
    text = r.hr.replace_all(&text, "$1\n\n").into_owned();
    text = text.replace("\r\n", "\n").replace('\r', "\n");
    text = replace_in_html_tags(&text, "\n", " <!-- wpnl --> ");

    if text.contains("<option") {
        text = r.option_open.replace_all(&text, "<option").into_owned();
        text = r.option_close.replace_all(&text, "</option>").into_owned();
    }
    if text.contains("</object>") {
        text = r.object_open.replace_all(&text, "$1").into_owned();
        text = r.object_close.replace_all(&text, "</object>").into_owned();
        text = r.param_embed.replace_all(&text, "$1").into_owned();
    }
    if text.contains("<source") || text.contains("<track") {
        text = r.media_open.replace_all(&text, "$1").into_owned();
        text = r.media_close.replace_all(&text, "$1").into_owned();
        text = r.source_track.replace_all(&text, "$1").into_owned();
    }
    if text.contains("<figcaption") {
        text = r.figcaption_open.replace_all(&text, "$1").into_owned();
        text = r
            .figcaption_close
            .replace_all(&text, "</figcaption>")
            .into_owned();
    }

    text = r.multi_nl.replace_all(&text, "\n\n").into_owned();
    let mut rebuilt = String::new();
    for para in r.para_split.split(&text).filter(|p| !p.is_empty()) {
        rebuilt.push_str("<p>");
        rebuilt.push_str(para.trim_matches('\n'));
        rebuilt.push_str("</p>\n");
    }
    text = rebuilt;

    text = r.empty_p.replace_all(&text, "").into_owned();
    text = r
        .p_unclosed_div
        .replace_all(&text, "<p>$1</p></$2>")
        .into_owned();
    text = r.p_around_block.replace_all(&text, "$1").into_owned();
    text = r.p_li.replace_all(&text, "$1").into_owned();
    text = r
        .p_blockquote
        .replace_all(&text, |c: &Captures| format!("<blockquote{}><p>", &c[1]))
        .into_owned();
    text = text.replace("</blockquote></p>", "</p></blockquote>");
    text = r.p_before_block.replace_all(&text, "$1").into_owned();
    text = r.p_after_block.replace_all(&text, "$1").into_owned();

    if br {
        text = preserve_newlines_in_raw_blocks(&text);
        text = text.replace("<br>", "<br />").replace("<br/>", "<br />");
        text = newlines_to_br(&text);
        text = text.replace("<WPPreserveNewline />", "\n");
    }

    text = r.block_br.replace_all(&text, "$1").into_owned();
    text = r.br_before_block.replace_all(&text, "$1").into_owned();
    text = r.nl_end_p.replace_all(&text, "</p>").into_owned();

    for (name, original) in &pre_tags {
        text = text.replace(name, original);
    }
    if text.contains("<!-- wpnl -->") {
        text = text
            .replace(" <!-- wpnl --> ", "\n")
            .replace("<!-- wpnl -->", "\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected outputs are WordPress 7.1.3's (fixtures/wp/wp-vectors.json, which
    // tests/wp_vectors.rs checks in full).
    #[test]
    fn basic_paragraphs_and_breaks() {
        assert_eq!(
            wpautop(
                "This post was written in the classic editor.\nIt has a line break and <strong>bold text</strong>.\n\nSecond para.",
                true
            ),
            "<p>This post was written in the classic editor.<br />\nIt has a line break and <strong>bold text</strong>.</p>\n<p>Second para.</p>\n"
        );
    }

    #[test]
    fn blocks_not_wrapped() {
        assert_eq!(
            wpautop("<ul>\n<li>One</li>\n<li>Two</li>\n</ul>\n\nAfter", true),
            "<ul>\n<li>One</li>\n<li>Two</li>\n</ul>\n<p>After</p>\n"
        );
    }

    #[test]
    fn pre_preserved() {
        assert_eq!(
            wpautop("a\n\n<pre>x\n\n  y</pre>\n\nb", true),
            "<p>a</p>\n<pre>x\n\n  y</pre>\n<p>b</p>\n"
        );
    }

    #[test]
    fn newlines_inside_tags_kept() {
        assert_eq!(
            wpautop("<a\nhref=\"/x\">link</a>", true),
            "<p><a\nhref=\"/x\">link</a></p>\n"
        );
    }

    #[test]
    fn empty() {
        assert_eq!(wpautop("  \n ", true), "");
    }

    #[test]
    fn split() {
        let s = html_split("a<b>c<!-- x > y -->d");
        assert_eq!(
            s,
            vec![
                (false, "a"),
                (true, "<b>"),
                (false, "c"),
                (true, "<!-- x > y -->"),
                (false, "d")
            ]
        );
    }
}
