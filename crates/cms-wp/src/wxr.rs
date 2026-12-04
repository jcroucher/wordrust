//! Streaming WXR (WordPress eXtended RSS 1.0–1.2) parser built on quick-xml.
//!
//! Element names are matched on their exported prefixes (`wp:`, `content:`,
//! `excerpt:`, `dc:`), which every WordPress exporter since 2.1 writes.
//! Entities: only the five XML predefined entities and character references
//! are resolved. A DOCTYPE is rejected, so no entity can ever be expanded.

use chrono::NaiveDateTime;
use quick_xml::Reader;
use quick_xml::events::Event;
use std::collections::HashSet;
use std::fmt;
use std::io::{self, BufRead, Read};

/// Largest text value accepted for one element (post content etc.).
pub const MAX_TEXT_BYTES: usize = 32 * 1024 * 1024;
/// Largest single XML event (a tag, or one run of text or CDATA). quick-xml
/// buffers a whole event before handing it over, so this cap sits in the
/// byte source underneath it.
pub const MAX_EVENT_BYTES: u64 = MAX_TEXT_BYTES as u64 + 64 * 1024;
/// Largest total text in one author, term or item, comments and meta included.
pub const MAX_ENTRY_BYTES: usize = 64 * 1024 * 1024;
/// Deepest element nesting accepted.
const MAX_DEPTH: usize = 64;
/// Recent input kept to turn an error offset into a line and column.
const TAIL_BYTES: usize = 64 * 1024;

/// Where in the file something went wrong. Line and column (1-based, column
/// in characters) are known when the offset is within the last 64 KiB read,
/// which covers every error the parser raises in practice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub offset: u64,
    pub line: Option<u64>,
    pub column: Option<u64>,
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.line, self.column) {
            (Some(l), Some(c)) => write!(f, "line {l}, column {c} (byte {})", self.offset),
            (Some(l), None) => write!(f, "line {l} (byte {})", self.offset),
            _ => write!(f, "byte {}", self.offset),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WxrError {
    #[error("XML error at {at}: {source}")]
    Xml {
        at: Position,
        #[source]
        source: quick_xml::Error,
    },
    #[error("the file ends inside <{element}> at {at}; it may be truncated")]
    Truncated { element: String, at: Position },
    #[error("not a WXR file: {0}")]
    NotWxr(&'static str),
    #[error("DOCTYPE declarations are not allowed in WXR")]
    Doctype,
    #[error("an element or entry is too large (over {MAX_TEXT_BYTES} bytes of text) at {at}")]
    TooLarge { at: Position },
    #[error("elements nested deeper than {MAX_DEPTH}")]
    TooDeep,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Channel {
    pub title: String,
    pub link: String,
    pub description: String,
    pub language: String,
    pub wxr_version: String,
    pub base_site_url: String,
    pub base_blog_url: String,
    /// `https://wordpress.org/?v=7.1.3`: the exporting WordPress version.
    pub generator: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Author {
    pub id: u64,
    pub login: String,
    pub email: String,
    pub display_name: String,
    pub first_name: String,
    pub last_name: String,
}

/// A term from `wp:category`, `wp:tag` or `wp:term`. Taxonomy is `category`,
/// `post_tag`, `nav_menu`, … `parent` is the parent's slug.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Term {
    pub id: u64,
    pub taxonomy: String,
    pub slug: String,
    pub parent: String,
    pub name: String,
    pub description: String,
    /// `wp:termmeta` (key, value) pairs.
    pub meta: Vec<(String, String)>,
}

/// An item's `<category domain=… nicename=…>` reference.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TermRef {
    /// Taxonomy: `category`, `post_tag`, or a custom taxonomy.
    pub domain: String,
    pub slug: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Comment {
    pub id: u64,
    pub author: String,
    pub author_email: String,
    pub author_url: String,
    pub date_gmt: Option<NaiveDateTime>,
    pub content: String,
    pub approved: String,
    pub comment_type: String,
    pub parent: u64,
    pub user_id: u64,
    /// `wp:commentmeta` (key, value) pairs.
    pub meta: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    pub title: String,
    pub link: String,
    pub guid: String,
    /// Author login (`dc:creator`).
    pub creator: String,
    pub content: String,
    pub excerpt: String,
    pub post_id: u64,
    pub post_date: Option<NaiveDateTime>,
    /// `None` when WordPress stored the zero date (drafts).
    pub post_date_gmt: Option<NaiveDateTime>,
    pub post_modified_gmt: Option<NaiveDateTime>,
    pub post_name: String,
    pub status: String,
    pub comment_status: String,
    pub ping_status: String,
    pub post_parent: u64,
    pub menu_order: i64,
    pub post_type: String,
    pub post_password: String,
    pub is_sticky: bool,
    pub attachment_url: Option<String>,
    pub terms: Vec<TermRef>,
    pub postmeta: Vec<(String, String)>,
    pub comments: Vec<Comment>,
}

impl Item {
    /// The first value of a postmeta key.
    pub fn meta(&self, key: &str) -> Option<&str> {
        self.postmeta
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Publication time in UTC: `post_date_gmt`, or `post_date` when the GMT
    /// date is zero (WordPress leaves drafts at 0000-00-00).
    pub fn date_utc(&self) -> Option<NaiveDateTime> {
        self.post_date_gmt.or(self.post_date)
    }

    /// Terms of one taxonomy (`category`, `post_tag`).
    pub fn terms_in<'a>(&'a self, taxonomy: &'a str) -> impl Iterator<Item = &'a TermRef> + 'a {
        self.terms.iter().filter(move |t| t.domain == taxonomy)
    }
}

/// One top-level record, in file order.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Author(Author),
    Term(Term),
    Item(Box<Item>),
}

/// A whole WXR file held in memory.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Wxr {
    pub channel: Channel,
    pub authors: Vec<Author>,
    pub terms: Vec<Term>,
    pub items: Vec<Item>,
}

impl Wxr {
    pub fn items_of_type<'a>(&'a self, post_type: &'a str) -> impl Iterator<Item = &'a Item> + 'a {
        self.items.iter().filter(move |i| i.post_type == post_type)
    }
}

/// Parses a whole WXR document into memory. For large files use
/// [`WxrReader`], which holds one entry at a time.
pub fn parse<R: BufRead>(reader: R) -> Result<Wxr, WxrError> {
    let mut r = WxrReader::new(reader);
    let mut wxr = Wxr::default();
    let mut seen = HashSet::new();
    while let Some(entry) = r.next_entry()? {
        match entry {
            Entry::Author(a) => wxr.authors.push(a),
            Entry::Term(t) => {
                // WordPress repeats terms: wp:category / wp:tag again as
                // wp:term, and nav_menu terms twice. Keep the first copy.
                if seen.insert((t.taxonomy.clone(), t.slug.clone())) {
                    wxr.terms.push(t)
                }
            }
            Entry::Item(i) => wxr.items.push(*i),
        }
    }
    wxr.channel = r.channel().clone();
    if wxr.channel.wxr_version.is_empty() && wxr.channel.base_site_url.is_empty() {
        return Err(WxrError::NotWxr("no wp:wxr_version or wp:base_site_url"));
    }
    Ok(wxr)
}

/// The byte source under quick-xml: counts lines, keeps a tail of recent
/// input for error positions, and refuses an oversized event.
struct Source<R> {
    inner: R,
    consumed: u64,
    event_start: u64,
    event_line: u64,
    /// 1-based line number at `consumed`.
    line: u64,
    /// The most recently consumed bytes, ending at `consumed`.
    tail: Vec<u8>,
    too_large: bool,
}

impl<R: BufRead> Source<R> {
    fn position(&self, offset: u64) -> Position {
        let start = self.consumed - self.tail.len() as u64;
        if offset < start || offset > self.consumed {
            return Position {
                offset,
                line: None,
                column: None,
            };
        }
        let (before, after) = self.tail.split_at((offset - start) as usize);
        let line = self.line - newlines(after);
        let column = match before.iter().rposition(|&c| c == b'\n') {
            Some(nl) => Some(chars(&before[nl + 1..]) + 1),
            None if start == 0 => Some(chars(before) + 1),
            None => None,
        };
        Position {
            offset,
            line: Some(line),
            column,
        }
    }
}

fn newlines(b: &[u8]) -> u64 {
    b.iter().filter(|&&c| c == b'\n').count() as u64
}

/// UTF-8 characters in `b` (bytes that aren't continuation bytes).
fn chars(b: &[u8]) -> u64 {
    b.iter().filter(|&&c| c & 0xC0 != 0x80).count() as u64
}

impl<R: BufRead> Read for Source<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let b = self.fill_buf()?;
        let n = b.len().min(out.len());
        out[..n].copy_from_slice(&b[..n]);
        self.consume(n);
        Ok(n)
    }
}

impl<R: BufRead> BufRead for Source<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.consumed - self.event_start > MAX_EVENT_BYTES {
            self.too_large = true;
            return Err(io::Error::other("XML event too large"));
        }
        self.inner.fill_buf()
    }

    fn consume(&mut self, amt: usize) {
        // The bytes are still in the inner buffer: fill_buf does no I/O here.
        if let Ok(b) = self.inner.fill_buf() {
            let b = &b[..amt.min(b.len())];
            self.line += newlines(b);
            self.tail.extend_from_slice(b);
            if self.tail.len() > 2 * TAIL_BYTES {
                self.tail.drain(..self.tail.len() - TAIL_BYTES);
            }
        }
        self.consumed += amt as u64;
        self.inner.consume(amt);
    }
}

/// Pull parser yielding authors, terms and items one at a time, in bounded
/// memory: one entry plus at most [`MAX_EVENT_BYTES`] of buffered input.
/// Channel fields become complete once the first item has been read
/// (WordPress writes them first). Terms are yielded as written, duplicates
/// included; [`parse`] removes them.
pub struct WxrReader<R: BufRead> {
    xml: Reader<Source<R>>,
    buf: Vec<u8>,
    channel: Channel,
    saw_rss: bool,
    rss_closed: bool,
    /// Text bytes read for the current top-level entry.
    entry_bytes: usize,
}

impl<R: BufRead> WxrReader<R> {
    pub fn new(reader: R) -> Self {
        let source = Source {
            inner: reader,
            consumed: 0,
            event_start: 0,
            event_line: 1,
            line: 1,
            tail: Vec::with_capacity(2 * TAIL_BYTES),
            too_large: false,
        };
        WxrReader {
            xml: Reader::from_reader(source),
            buf: Vec::with_capacity(8 * 1024),
            channel: Channel::default(),
            saw_rss: false,
            rss_closed: false,
            entry_bytes: 0,
        }
    }

    pub fn channel(&self) -> &Channel {
        &self.channel
    }

    /// Bytes of input read so far.
    pub fn bytes_read(&self) -> u64 {
        self.xml.get_ref().consumed
    }

    fn here(&self) -> Position {
        let src = self.xml.get_ref();
        src.position(src.consumed)
    }

    fn truncated(&self, element: &str) -> WxrError {
        WxrError::Truncated {
            element: element.to_string(),
            at: self.here(),
        }
    }

    fn next_event(&mut self) -> Result<Event<'_>, WxrError> {
        // Don't keep a huge buffer around after one large event.
        if self.buf.capacity() > 1024 * 1024 {
            self.buf = Vec::with_capacity(8 * 1024);
        }
        self.buf.clear();
        let src = self.xml.get_mut();
        src.event_start = src.consumed;
        src.event_line = src.line;
        match self.xml.read_event_into(&mut self.buf) {
            Ok(ev) => Ok(ev),
            Err(source) => {
                use quick_xml::errors::SyntaxError as S;
                let src = self.xml.get_ref();
                let at = src.position(self.xml.error_position());
                Err(match source {
                    // Reported where the oversized event starts, usually beyond the tail.
                    _ if src.too_large => WxrError::TooLarge {
                        at: Position {
                            offset: src.event_start,
                            line: Some(src.event_line),
                            column: None,
                        },
                    },
                    // The input ended inside markup.
                    quick_xml::Error::Syntax(e) if e != S::InvalidBangMarkup => {
                        let element = match e {
                            S::UnclosedCData => "CDATA section",
                            S::UnclosedComment => "comment",
                            _ => "tag",
                        };
                        WxrError::Truncated {
                            element: element.into(),
                            at,
                        }
                    }
                    source => WxrError::Xml { at, source },
                })
            }
        }
    }

    /// Next author, term or item; `None` at the end of the document.
    pub fn next_entry(&mut self) -> Result<Option<Entry>, WxrError> {
        loop {
            self.entry_bytes = 0;
            match self.next_event()? {
                Event::DocType(_) => return Err(WxrError::Doctype),
                Event::Eof => {
                    if !self.saw_rss {
                        return Err(WxrError::NotWxr("no <rss> element"));
                    }
                    if !self.rss_closed {
                        return Err(self.truncated("rss"));
                    }
                    return Ok(None);
                }
                Event::End(e) if e.name().as_ref() == "rss" => self.rss_closed = true,
                Event::Start(e) => {
                    let name = e.name().as_ref().to_string();
                    match name.as_str() {
                        "rss" => self.saw_rss = true,
                        "channel" => {}
                        "item" => return Ok(Some(Entry::Item(Box::new(self.item()?)))),
                        "wp:author" => {
                            let (f, _) = self.fields("wp:author")?;
                            return Ok(Some(Entry::Author(author(&f))));
                        }
                        "wp:category" | "wp:tag" | "wp:term" => {
                            let (f, meta) = self.fields(&name)?;
                            return Ok(Some(Entry::Term(term(&name, &f, meta))));
                        }
                        _ => {
                            let text = self.text_until_end(1, &name)?;
                            self.channel_field(&name, text);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn channel_field(&mut self, name: &str, text: String) {
        let c = &mut self.channel;
        match name {
            "title" => c.title = text,
            "link" => c.link = text,
            "description" => c.description = text,
            "language" => c.language = text,
            "wp:wxr_version" => c.wxr_version = text,
            "wp:base_site_url" => c.base_site_url = text,
            "wp:base_blog_url" => c.base_blog_url = text,
            "generator" => c.generator = text.trim().to_string(),
            _ => {}
        }
    }

    /// Reads the children of a flat record (author, term, comment, meta) as
    /// (name, text) pairs. Nested `wp:termmeta` / `wp:commentmeta` records
    /// come back separately as (key, value) pairs.
    #[allow(clippy::type_complexity)]
    fn fields(
        &mut self,
        end: &str,
    ) -> Result<(Vec<(String, String)>, Vec<(String, String)>), WxrError> {
        let mut out = Vec::new();
        let mut meta = Vec::new();
        loop {
            match self.next_event()? {
                Event::Start(e) => {
                    let name = e.name().as_ref().to_string();
                    if name.ends_with("meta") && !end.ends_with("meta") {
                        let (f, _) = self.fields(&name)?;
                        meta.push((field(&f, "wp:meta_key"), field(&f, "wp:meta_value")));
                    } else {
                        let text = self.text_until_end(2, &name)?;
                        out.push((name, text));
                    }
                }
                Event::End(e) if e.name().as_ref() == end => return Ok((out, meta)),
                Event::Eof => return Err(self.truncated(end)),
                _ => {}
            }
        }
    }

    /// Concatenated text/CDATA content up to the matching end tag. Nested
    /// elements are skipped (their text is ignored).
    fn text_until_end(&mut self, depth: usize, element: &str) -> Result<String, WxrError> {
        let mut text = String::new();
        let mut nested = 0usize;
        loop {
            match self.next_event()? {
                Event::Text(t) if nested == 0 => text.push_str(&t.xml10_content()),
                Event::CData(t) if nested == 0 => text.push_str(&t.into_inner()),
                Event::GeneralRef(r) if nested == 0 => {
                    let raw = r.into_inner();
                    if let Some(s) = quick_xml::escape::resolve_predefined_entity(&raw) {
                        text.push_str(s);
                    } else if let Some(c) = char_ref(&raw) {
                        text.push(c);
                    } else {
                        // Unknown entity: keep it literally, never expand it.
                        text.push('&');
                        text.push_str(&raw);
                        text.push(';');
                    }
                }
                Event::Start(_) => {
                    nested += 1;
                    if depth + nested > MAX_DEPTH {
                        return Err(WxrError::TooDeep);
                    }
                }
                Event::End(_) => {
                    // End names are checked, so this closes our element.
                    if nested == 0 {
                        break;
                    }
                    nested -= 1;
                }
                Event::DocType(_) => return Err(WxrError::Doctype),
                Event::Eof => return Err(self.truncated(element)),
                _ => {}
            }
            if text.len() > MAX_TEXT_BYTES {
                return Err(WxrError::TooLarge { at: self.here() });
            }
        }
        self.entry_bytes += text.len();
        if self.entry_bytes > MAX_ENTRY_BYTES {
            return Err(WxrError::TooLarge { at: self.here() });
        }
        Ok(text)
    }

    fn item(&mut self) -> Result<Item, WxrError> {
        let mut item = Item::default();
        loop {
            match self.next_event()? {
                Event::Start(e) => {
                    let name = e.name().as_ref().to_string();
                    match name.as_str() {
                        "category" => {
                            let mut tr = TermRef::default();
                            for a in e.attributes().flatten() {
                                let v = a
                                    .normalized_value(quick_xml::XmlVersion::Explicit1_0)
                                    .map(|v| v.into_owned())
                                    .unwrap_or_default();
                                match a.key.as_ref() {
                                    "domain" => tr.domain = v,
                                    "nicename" => tr.slug = v,
                                    _ => {}
                                }
                            }
                            tr.name = self.text_until_end(3, "category")?;
                            item.terms.push(tr);
                        }
                        "wp:postmeta" => {
                            let (f, _) = self.fields("wp:postmeta")?;
                            let key = field(&f, "wp:meta_key");
                            let value = field(&f, "wp:meta_value");
                            item.postmeta.push((key, value));
                        }
                        "wp:comment" => {
                            let (f, meta) = self.fields("wp:comment")?;
                            item.comments.push(comment(&f, meta));
                        }
                        _ => {
                            let text = self.text_until_end(3, &name)?;
                            item_field(&mut item, &name, text);
                        }
                    }
                }
                Event::End(e) if e.name().as_ref() == "item" => return Ok(item),
                Event::Eof => return Err(self.truncated("item")),
                _ => {}
            }
        }
    }
}

fn char_ref(raw: &str) -> Option<char> {
    let num = raw.strip_prefix('#')?;
    let code = match num.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => num.parse().ok()?,
    };
    char::from_u32(code).filter(|c| *c != '\0')
}

fn field(f: &[(String, String)], name: &str) -> String {
    f.iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

fn num(s: &str) -> u64 {
    s.trim().parse().unwrap_or(0)
}

/// WordPress `Y-m-d H:i:s`; the zero date becomes `None`.
pub fn parse_wp_date(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    if s.is_empty() || s.starts_with("0000-00-00") {
        return None;
    }
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok()
}

fn author(f: &[(String, String)]) -> Author {
    Author {
        id: num(&field(f, "wp:author_id")),
        login: field(f, "wp:author_login"),
        email: field(f, "wp:author_email"),
        display_name: field(f, "wp:author_display_name"),
        first_name: field(f, "wp:author_first_name"),
        last_name: field(f, "wp:author_last_name"),
    }
}

fn term(kind: &str, f: &[(String, String)], meta: Vec<(String, String)>) -> Term {
    let t = match kind {
        "wp:category" => Term {
            id: num(&field(f, "wp:term_id")),
            taxonomy: "category".into(),
            slug: field(f, "wp:category_nicename"),
            parent: field(f, "wp:category_parent"),
            name: field(f, "wp:cat_name"),
            description: field(f, "wp:category_description"),
            meta: Vec::new(),
        },
        "wp:tag" => Term {
            id: num(&field(f, "wp:term_id")),
            taxonomy: "post_tag".into(),
            slug: field(f, "wp:tag_slug"),
            parent: String::new(),
            name: field(f, "wp:tag_name"),
            description: field(f, "wp:tag_description"),
            meta: Vec::new(),
        },
        _ => Term {
            id: num(&field(f, "wp:term_id")),
            taxonomy: field(f, "wp:term_taxonomy"),
            slug: field(f, "wp:term_slug"),
            parent: field(f, "wp:term_parent"),
            name: field(f, "wp:term_name"),
            description: field(f, "wp:term_description"),
            meta: Vec::new(),
        },
    };
    Term { meta, ..t }
}

fn comment(f: &[(String, String)], meta: Vec<(String, String)>) -> Comment {
    Comment {
        id: num(&field(f, "wp:comment_id")),
        author: field(f, "wp:comment_author"),
        author_email: field(f, "wp:comment_author_email"),
        author_url: field(f, "wp:comment_author_url"),
        date_gmt: parse_wp_date(&field(f, "wp:comment_date_gmt"))
            .or_else(|| parse_wp_date(&field(f, "wp:comment_date"))),
        content: field(f, "wp:comment_content"),
        approved: field(f, "wp:comment_approved"),
        comment_type: field(f, "wp:comment_type"),
        parent: num(&field(f, "wp:comment_parent")),
        user_id: num(&field(f, "wp:comment_user_id")),
        meta,
    }
}

fn item_field(item: &mut Item, name: &str, text: String) {
    match name {
        "title" => item.title = text,
        "link" => item.link = text.trim().to_string(),
        "guid" => item.guid = text.trim().to_string(),
        "dc:creator" => item.creator = text,
        "content:encoded" => item.content = text,
        "excerpt:encoded" => item.excerpt = text,
        "wp:post_id" => item.post_id = num(&text),
        "wp:post_date" => item.post_date = parse_wp_date(&text),
        "wp:post_date_gmt" => item.post_date_gmt = parse_wp_date(&text),
        "wp:post_modified_gmt" => item.post_modified_gmt = parse_wp_date(&text),
        "wp:post_name" => item.post_name = text,
        "wp:status" => item.status = text,
        "wp:comment_status" => item.comment_status = text,
        "wp:ping_status" => item.ping_status = text,
        "wp:post_parent" => item.post_parent = num(&text),
        "wp:menu_order" => item.menu_order = text.trim().parse().unwrap_or(0),
        "wp:post_type" => item.post_type = text,
        "wp:post_password" => item.post_password = text,
        "wp:is_sticky" => item.is_sticky = text.trim() == "1",
        "wp:attachment_url" => item.attachment_url = Some(text.trim().to_string()),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINI: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<rss version="2.0" xmlns:wp="http://wordpress.org/export/1.2/" xmlns:content="http://purl.org/rss/1.0/modules/content/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:excerpt="http://wordpress.org/export/1.2/excerpt/">
<channel>
  <title>A &amp; B</title>
  <wp:wxr_version>1.2</wp:wxr_version>
  <wp:base_site_url>https://ex.test</wp:base_site_url>
  <wp:author><wp:author_id>1</wp:author_id><wp:author_login><![CDATA[admin]]></wp:author_login></wp:author>
  <wp:category><wp:term_id>2</wp:term_id><wp:category_nicename><![CDATA[news]]></wp:category_nicename><wp:cat_name><![CDATA[News]]></wp:cat_name></wp:category>
  <item>
    <title>T &#8217; &#x41; &unknown;</title>
    <content:encoded><![CDATA[<p>Hi]]]]><![CDATA[></p>]]></content:encoded>
    <wp:post_id>7</wp:post_id>
    <wp:post_date><![CDATA[2024-01-02 03:04:05]]></wp:post_date>
    <wp:post_date_gmt><![CDATA[0000-00-00 00:00:00]]></wp:post_date_gmt>
    <wp:post_type><![CDATA[post]]></wp:post_type>
    <category domain="category" nicename="news"><![CDATA[News]]></category>
    <wp:postmeta><wp:meta_key><![CDATA[k]]></wp:meta_key><wp:meta_value><![CDATA[v]]></wp:meta_value></wp:postmeta>
  </item>
</channel></rss>"#;

    #[test]
    fn parses_minimal_document() {
        let w = parse(MINI.as_bytes()).expect("parse");
        assert_eq!(w.channel.title, "A & B");
        assert_eq!(w.channel.base_site_url, "https://ex.test");
        assert_eq!(w.authors[0].login, "admin");
        assert_eq!(w.terms[0].slug, "news");
        let i = &w.items[0];
        assert_eq!(i.title, "T \u{2019} A &unknown;");
        assert_eq!(i.content, "<p>Hi]]></p>");
        assert_eq!(i.post_id, 7);
        assert!(i.post_date_gmt.is_none());
        assert_eq!(
            i.date_utc().map(|d| d.to_string()).as_deref(),
            Some("2024-01-02 03:04:05")
        );
        assert_eq!(i.meta("k"), Some("v"));
        assert_eq!(i.terms_in("category").count(), 1);
    }

    #[test]
    fn rejects_doctype_and_entities() {
        let evil = r#"<?xml version="1.0"?><!DOCTYPE r [<!ENTITY x SYSTEM "file:///etc/passwd">]><rss><channel><title>&x;</title></channel></rss>"#;
        assert!(matches!(parse(evil.as_bytes()), Err(WxrError::Doctype)));
    }

    fn err(xml: &str) -> WxrError {
        parse(xml.as_bytes()).expect_err("should fail")
    }

    #[test]
    fn mismatched_end_tag_is_positioned() {
        let xml = MINI.replace("<wp:post_id>7</wp:post_id>", "<wp:post_id>7</wp:post_type>");
        let line = MINI
            .lines()
            .position(|l| l.contains("<wp:post_id>"))
            .unwrap() as u64
            + 1;
        match err(&xml) {
            WxrError::Xml { at, .. } => {
                assert_eq!(at.line, Some(line));
                // The error points at the "<" of the bad end tag, after "    <wp:post_id>7".
                assert_eq!(at.column, Some(18));
                assert!(
                    at.to_string()
                        .starts_with(&format!("line {line}, column 18 (byte "))
                );
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn truncated_files_are_errors_not_short_reads() {
        let cut = &MINI[..MINI.find("<wp:post_type>").unwrap()];
        match err(cut) {
            WxrError::Truncated { element, at } => {
                assert_eq!(element, "item");
                assert_eq!(at.line, Some(cut.lines().count() as u64));
            }
            e => panic!("{e:?}"),
        }
        // Inside a CDATA section, and inside a tag.
        let cut = &MINI[..MINI.find("<wp:postmeta><wp:meta_key>").unwrap() + 30];
        assert!(
            matches!(err(cut), WxrError::Truncated { element, .. } if element == "CDATA section")
        );
        let cut = &MINI[..MINI.find("<wp:postmeta>").unwrap() + 5];
        assert!(matches!(err(cut), WxrError::Truncated { element, .. } if element == "tag"));
        // Every element closed except the document: still truncated.
        let cut = MINI.strip_suffix("</channel></rss>").unwrap();
        assert!(matches!(err(cut), WxrError::Truncated { element, .. } if element == "rss"));
    }

    #[test]
    fn reads_term_and_comment_meta_and_statuses() {
        let xml = MINI
            .replace(
                "<wp:cat_name><![CDATA[News]]></wp:cat_name>",
                "<wp:cat_name><![CDATA[News]]></wp:cat_name><wp:termmeta><wp:meta_key>colour</wp:meta_key><wp:meta_value>red</wp:meta_value></wp:termmeta>",
            )
            .replace(
                "<wp:post_type>",
                "<wp:comment_status>open</wp:comment_status><wp:ping_status>closed</wp:ping_status>\
                 <wp:comment><wp:comment_id>3</wp:comment_id><wp:comment_approved>1</wp:comment_approved>\
                 <wp:commentmeta><wp:meta_key>akismet_result</wp:meta_key><wp:meta_value>false</wp:meta_value></wp:commentmeta>\
                 <wp:comment_parent>0</wp:comment_parent></wp:comment><wp:post_type>",
            );
        let w = parse(xml.as_bytes()).expect("parse");
        assert_eq!(w.terms[0].meta, vec![("colour".into(), "red".into())]);
        let i = &w.items[0];
        assert_eq!(
            (i.comment_status.as_str(), i.ping_status.as_str()),
            ("open", "closed")
        );
        let c = &i.comments[0];
        assert_eq!((c.id, c.approved.as_str()), (3, "1"));
        assert_eq!(c.meta, vec![("akismet_result".into(), "false".into())]);
    }

    /// An endless CDATA section: the reader must give up at the event cap
    /// instead of buffering forever.
    struct EndlessCdata(usize);
    impl Read for EndlessCdata {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            const HEAD: &[u8] = b"<rss><channel><item><content:encoded><![CDATA[";
            let mut n = 0;
            while n < out.len() {
                out[n] = HEAD.get(self.0).copied().unwrap_or(b'x');
                self.0 += 1;
                n += 1;
            }
            Ok(n)
        }
    }

    #[test]
    fn an_oversized_event_is_refused_before_it_is_buffered() {
        let mut r = WxrReader::new(io::BufReader::new(EndlessCdata(0)));
        match r.next_entry() {
            // At the start of the CDATA event, after "<rss><channel><item><content:encoded>".
            Err(WxrError::TooLarge { at }) => assert_eq!((at.offset, at.line), (37, Some(1))),
            other => panic!("{other:?}"),
        }
        assert!(r.bytes_read() <= MAX_EVENT_BYTES + 64 * 1024);
    }

    #[test]
    fn positions_outside_the_tail_have_no_line() {
        let p = Position {
            offset: 9,
            line: None,
            column: None,
        };
        assert_eq!(p.to_string(), "byte 9");
    }

    #[test]
    fn rejects_non_wxr() {
        assert!(parse("<html></html>".as_bytes()).is_err());
        assert!(parse("<rss><channel></channel></rss>".as_bytes()).is_err());
    }
}
