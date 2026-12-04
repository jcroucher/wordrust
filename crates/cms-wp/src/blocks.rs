//! WordPress block grammar: a port of `WP_Block_Parser` (WordPress 7.1.3,
//! `wp-includes/class-wp-block-parser.php`), including its error recovery
//! (implicit closers, stray closers, freeform HTML between blocks).

use serde_json::Value;

/// A parsed block. `name` is `None` for freeform (classic) HTML.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub name: Option<String>,
    /// Block attributes; `Null` when the delimiter's JSON was invalid.
    pub attrs: Value,
    pub inner_blocks: Vec<Block>,
    pub inner_html: String,
    /// HTML chunks with `None` where an inner block sits.
    pub inner_content: Vec<Option<String>>,
}

impl Block {
    fn new(name: Option<String>, attrs: Value) -> Block {
        Block {
            name,
            attrs,
            inner_blocks: Vec::new(),
            inner_html: String::new(),
            inner_content: Vec::new(),
        }
    }

    fn freeform(html: &str) -> Block {
        Block {
            name: None,
            attrs: Value::Object(Default::default()),
            inner_blocks: Vec::new(),
            inner_html: html.to_string(),
            inner_content: vec![Some(html.to_string())],
        }
    }

    /// The block's saved HTML with inner blocks' HTML put back in place
    /// (what `serialize_block` minus the delimiters would give).
    pub fn full_html(&self) -> String {
        let mut out = String::new();
        self.write_html(&mut out, 0);
        out
    }

    fn write_html(&self, out: &mut String, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let mut inner = self.inner_blocks.iter();
        for chunk in &self.inner_content {
            match chunk {
                Some(html) => out.push_str(html),
                None => {
                    if let Some(b) = inner.next() {
                        b.write_html(out, depth + 1);
                    }
                }
            }
        }
    }

    /// A string attribute.
    pub fn attr_str(&self, key: &str) -> Option<&str> {
        self.attrs.get(key).and_then(Value::as_str)
    }
}

/// Nesting beyond this is flattened into the parent's HTML by the converter.
pub(crate) const MAX_DEPTH: usize = 64;

enum Token {
    NoMore,
    Void {
        name: String,
        attrs: Value,
        start: usize,
        len: usize,
    },
    Opener {
        name: String,
        attrs: Value,
        start: usize,
        len: usize,
    },
    Closer {
        start: usize,
        len: usize,
    },
}

struct Frame {
    block: Block,
    token_start: usize,
    token_length: usize,
    prev_offset: usize,
    leading_html_start: Option<usize>,
}

/// Parses post content into top-level blocks, exactly as `parse_blocks()` does.
pub fn parse_blocks(document: &str) -> Vec<Block> {
    let mut p = Parser {
        doc: document,
        offset: 0,
        output: Vec::new(),
        stack: Vec::new(),
    };
    while p.proceed() {}
    p.output
}

/// True when the content contains block delimiters (`has_blocks()`).
pub fn has_blocks(content: &str) -> bool {
    content.contains("<!-- wp:")
}

struct Parser<'a> {
    doc: &'a str,
    offset: usize,
    output: Vec<Block>,
    stack: Vec<Frame>,
}

/// PHP's `empty()` on a string: "" and "0" are empty.
fn php_empty(s: &str) -> bool {
    s.is_empty() || s == "0"
}

impl Parser<'_> {
    fn proceed(&mut self) -> bool {
        let token = next_token(self.doc, self.offset);
        let depth = self.stack.len();
        let start_of = |start: usize| (start > self.offset).then_some(self.offset);
        match token {
            Token::NoMore => {
                if depth == 0 {
                    self.add_freeform();
                } else if depth == 1 {
                    self.add_block_from_stack(None);
                } else {
                    while !self.stack.is_empty() {
                        self.add_block_from_stack(None);
                    }
                }
                false
            }
            Token::Void {
                name,
                attrs,
                start,
                len,
            } => {
                let leading = start_of(start);
                if depth == 0 {
                    if let Some(l) = leading {
                        self.output.push(Block::freeform(&self.doc[l..start]));
                    }
                    self.output.push(Block::new(Some(name), attrs));
                } else {
                    self.add_inner_block(Block::new(Some(name), attrs), start, len, None);
                }
                self.offset = start + len;
                true
            }
            Token::Opener {
                name,
                attrs,
                start,
                len,
            } => {
                let leading = start_of(start);
                self.stack.push(Frame {
                    block: Block::new(Some(name), attrs),
                    token_start: start,
                    token_length: len,
                    prev_offset: start + len,
                    leading_html_start: leading,
                });
                self.offset = start + len;
                true
            }
            Token::Closer { start, len } => {
                if depth == 0 {
                    self.add_freeform();
                    return false;
                }
                if depth == 1 {
                    self.add_block_from_stack(Some(start));
                    self.offset = start + len;
                    return true;
                }
                let Some(mut top) = self.stack.pop() else {
                    return false;
                };
                let html = &self.doc[top.prev_offset..start];
                top.block.inner_html.push_str(html);
                top.block.inner_content.push(Some(html.to_string()));
                top.prev_offset = start + len;
                self.add_inner_block(
                    top.block,
                    top.token_start,
                    top.token_length,
                    Some(start + len),
                );
                self.offset = start + len;
                true
            }
        }
    }

    fn add_freeform(&mut self) {
        if self.offset < self.doc.len() {
            self.output.push(Block::freeform(&self.doc[self.offset..]));
        }
    }

    fn add_inner_block(
        &mut self,
        block: Block,
        token_start: usize,
        token_length: usize,
        last_offset: Option<usize>,
    ) {
        let doc = self.doc;
        let Some(parent) = self.stack.last_mut() else {
            return;
        };
        parent.block.inner_blocks.push(block);
        let html = &doc[parent.prev_offset..token_start];
        if !php_empty(html) {
            parent.block.inner_html.push_str(html);
            parent.block.inner_content.push(Some(html.to_string()));
        }
        parent.block.inner_content.push(None);
        parent.prev_offset = last_offset.unwrap_or(token_start + token_length);
    }

    fn add_block_from_stack(&mut self, end_offset: Option<usize>) {
        let Some(mut top) = self.stack.pop() else {
            return;
        };
        let html = match end_offset {
            Some(end) => &self.doc[top.prev_offset..end],
            None => &self.doc[top.prev_offset..],
        };
        if !php_empty(html) {
            top.block.inner_html.push_str(html);
            top.block.inner_content.push(Some(html.to_string()));
        }
        if let Some(l) = top.leading_html_start {
            self.output
                .push(Block::freeform(&self.doc[l..top.token_start]));
        }
        self.output.push(top.block);
    }
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0b' | b'\x0c')
}

/// Finds the next block delimiter at or after `from`. Equivalent to the PCRE
/// pattern in `WP_Block_Parser::next_token()`:
/// `<!--\s+(/)?wp:(ns/)?name\s+({…}\s+)?(/)?-->`.
fn next_token(doc: &str, from: usize) -> Token {
    let bytes = doc.as_bytes();
    let mut search = from;
    while let Some(rel) = doc.get(search..).and_then(|s| s.find("<!--")) {
        let start = search + rel;
        if let Some(tok) = match_delimiter(doc, bytes, start) {
            return tok;
        }
        search = start + 4;
    }
    Token::NoMore
}

fn match_delimiter(doc: &str, b: &[u8], start: usize) -> Option<Token> {
    let mut i = start + 4;
    let ws_start = i;
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    if i == ws_start {
        return None;
    }
    let closer = b.get(i) == Some(&b'/');
    if closer {
        i += 1;
    }
    if !doc[i..].starts_with("wp:") {
        return None;
    }
    i += 3;
    let ident = |mut j: usize| -> Option<usize> {
        if !b.get(j)?.is_ascii_lowercase() {
            return None;
        }
        j += 1;
        while j < b.len()
            && (b[j].is_ascii_lowercase() || b[j].is_ascii_digit() || b[j] == b'_' || b[j] == b'-')
        {
            j += 1;
        }
        Some(j)
    };
    let first_end = ident(i)?;
    let (namespace, name_start) = if b.get(first_end) == Some(&b'/') {
        // `ns/name`; if no name follows the slash, the namespace group fails and
        // `name` is just the first identifier (which then must be followed by \s).
        match ident(first_end + 1) {
            Some(_) => (&doc[i..=first_end], first_end + 1),
            None => ("core/", i),
        }
    } else {
        ("core/", i)
    };
    let name_end = ident(name_start)?;
    let name = format!("{namespace}{}", &doc[name_start..name_end]);
    i = name_end;
    let ws_start = i;
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    if i == ws_start {
        return None;
    }
    // Optional attributes: `{` … up to the first `}` followed by `\s+/?-->`.
    let mut attrs: Option<&str> = None;
    if b.get(i) == Some(&b'{') {
        let mut j = i + 1;
        let mut found = None;
        while j < b.len() {
            if b[j] == b'}' {
                let mut k = j + 1;
                let ws = k;
                while k < b.len() && is_ws(b[k]) {
                    k += 1;
                }
                if k > ws {
                    let after_slash = if b.get(k) == Some(&b'/') { k + 1 } else { k };
                    if doc[after_slash..].starts_with("-->") {
                        found = Some((j, k));
                        break;
                    }
                }
            }
            j += 1;
        }
        let (close, after_ws) = found?;
        attrs = Some(&doc[i..=close]);
        i = after_ws;
    }
    let void = b.get(i) == Some(&b'/');
    if void {
        i += 1;
    }
    if !doc[i..].starts_with("-->") {
        return None;
    }
    let len = i + 3 - start;
    let attrs_value = match attrs {
        Some(json) => serde_json::from_str::<Value>(json).unwrap_or(Value::Null),
        None => Value::Object(Default::default()),
    };
    Some(if void {
        Token::Void {
            name,
            attrs: attrs_value,
            start,
            len,
        }
    } else if closer {
        Token::Closer { start, len }
    } else {
        Token::Opener {
            name,
            attrs: attrs_value,
            start,
            len,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names(blocks: &[Block]) -> Vec<Option<&str>> {
        blocks.iter().map(|b| b.name.as_deref()).collect()
    }

    #[test]
    fn simple_and_freeform() {
        let doc = "intro<!-- wp:paragraph -->\n<p>a</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:acme/thing {\"x\":1} /-->tail";
        let b = parse_blocks(doc);
        assert_eq!(
            names(&b),
            vec![None, Some("core/paragraph"), None, Some("acme/thing"), None]
        );
        assert_eq!(b[0].inner_html, "intro");
        assert_eq!(b[1].inner_html, "\n<p>a</p>\n");
        assert_eq!(b[2].inner_html, "\n\n");
        assert_eq!(b[3].attrs, json!({"x":1}));
        assert_eq!(b[4].inner_html, "tail");
    }

    #[test]
    fn nested_inner_content() {
        let doc = "<!-- wp:list --><ul><!-- wp:list-item --><li>A</li><!-- /wp:list-item --><!-- wp:list-item --><li>B</li><!-- /wp:list-item --></ul><!-- /wp:list -->";
        let b = parse_blocks(doc);
        assert_eq!(b.len(), 1);
        let list = &b[0];
        assert_eq!(list.inner_blocks.len(), 2);
        assert_eq!(
            list.inner_content,
            vec![Some("<ul>".into()), None, None, Some("</ul>".into())]
        );
        assert_eq!(list.inner_html, "<ul></ul>");
        assert_eq!(list.full_html(), "<ul><li>A</li><li>B</li></ul>");
    }

    #[test]
    fn attrs_with_braces_and_invalid_json() {
        let doc = r#"<!-- wp:x {"a":{"b":"}"}} --><p>x</p><!-- /wp:x --><!-- wp:y {not json} /-->"#;
        let b = parse_blocks(doc);
        assert_eq!(b[0].attrs, json!({"a":{"b":"}"}}));
        assert_eq!(b[1].attrs, Value::Null);
    }

    #[test]
    fn unclosed_and_stray_closers() {
        let b = parse_blocks("<!-- wp:paragraph --><p>never closed</p>");
        assert_eq!(names(&b), vec![Some("core/paragraph")]);
        assert_eq!(b[0].inner_html, "<p>never closed</p>");
        let b = parse_blocks("text<!-- /wp:paragraph -->more");
        assert_eq!(names(&b), vec![None]);
        assert_eq!(b[0].inner_html, "text<!-- /wp:paragraph -->more");
        // Nested unclosed blocks are flattened to the top level, inner first,
        // with the inner block's leading HTML as freeform (WordPress does this).
        let b = parse_blocks("<!-- wp:group --><div><!-- wp:paragraph --><p>x</p>");
        assert_eq!(
            names(&b),
            vec![None, Some("core/paragraph"), Some("core/group")]
        );
        assert_eq!(b[2].inner_html, "<div><!-- wp:paragraph --><p>x</p>");
    }

    #[test]
    fn not_delimiters() {
        for doc in [
            "<!--wp:paragraph -->x",
            "<!-- wp:Paragraph -->",
            "<!-- wp:paragraph-->",
            "<!-- more -->",
        ] {
            let b = parse_blocks(doc);
            assert_eq!(names(&b), vec![None], "{doc}");
        }
    }

    #[test]
    fn php_empty_zero() {
        // innerHTML "0" is dropped, as PHP's empty("0") is true.
        let b = parse_blocks("<!-- wp:x -->0<!-- /wp:x -->");
        assert_eq!(b[0].inner_html, "");
    }
}
