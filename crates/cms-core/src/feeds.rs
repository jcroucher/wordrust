//! Machine-readable views of the site (E04-11): the sitemap and the post feeds.
//!
//! - `/sitemap.xml`: a sitemap index ([sitemaps.org 0.9]) pointing at
//!   `/sitemaps/site.xml` (the home page) and `/sitemaps/<type>-<n>.xml`, one
//!   or more pages of public items per editorial type with a public route.
//!   Items with `noindex` set are left out.
//! - `/feed`: RSS 2.0 of the latest posts (`core.article`), with the rendered
//!   body in `content:encoded`.
//! - `/feed/atom`: the same as Atom 1.0 (RFC 4287).
//!
//! Responses are cacheable for five minutes. Links inside feed HTML are made
//! absolute, since feed readers don't resolve site-relative URLs reliably.
//!
//! [sitemaps.org 0.9]: https://www.sitemaps.org/protocol.html

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, SecondsFormat, Utc};
use cms_schema::model::Class;
use serde_json::Value;

use crate::error::ApiResult;
use crate::objects::{self, PublicListQuery};
use crate::settings;
use crate::state::AppState;

/// URLs per sitemap file (the protocol allows 50,000).
pub const SITEMAP_PAGE: i64 = 10_000;
/// Items in each feed.
pub const FEED_ITEMS: i64 = 20;
/// The type the feeds list.
const FEED_TYPE: &str = "core.article";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sitemap.xml", get(sitemap_index))
        .route("/sitemaps/{file}", get(sitemap_file))
        .route("/feed", get(rss))
        .route("/feed/", get(rss))
        .route("/feed/atom", get(atom))
}

/// Escapes text for XML element content and attribute values.
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Characters XML 1.0 forbids are dropped.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn w3c(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn xml(content_type: &'static str, body: String) -> Response {
    let mut res = (StatusCode::OK, body).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    res
}

/// Editorial types with a public route: the ones the sitemap lists.
fn sitemap_types(state: &AppState) -> Vec<String> {
    state
        .types()
        .content_types()
        .filter(|t| t.class == Class::Editorial && t.routes.contains_key("public"))
        .map(|t| t.id.clone())
        .collect()
}

async fn sitemap_index(State(state): State<AppState>) -> Response {
    match build_index(&state).await {
        Ok(body) => xml("application/xml; charset=utf-8", body),
        Err(e) => e.into_response(),
    }
}

async fn build_index(state: &AppState) -> ApiResult<String> {
    let base = state.config.base();
    let mut newest: Option<DateTime<Utc>> = None;
    let mut files = Vec::new();
    for type_id in sitemap_types(state) {
        let (count, last) = objects::sitemap_summary(state, &type_id).await?;
        newest = newest.max(last);
        let pages = (count + SITEMAP_PAGE - 1) / SITEMAP_PAGE;
        for n in 1..=pages {
            files.push((format!("{type_id}-{n}"), last));
        }
    }
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<sitemapindex xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    for (name, last) in std::iter::once(("site".to_string(), newest)).chain(files) {
        out.push_str("  <sitemap>\n    <loc>");
        out.push_str(&xml_escape(&format!("{base}/sitemaps/{name}.xml")));
        out.push_str("</loc>\n");
        if let Some(t) = last {
            out.push_str(&format!("    <lastmod>{}</lastmod>\n", w3c(t)));
        }
        out.push_str("  </sitemap>\n");
    }
    out.push_str("</sitemapindex>\n");
    Ok(out)
}

async fn sitemap_file(State(state): State<AppState>, Path(file): Path<String>) -> Response {
    match build_file(&state, &file).await {
        Ok(Some(body)) => xml("application/xml; charset=utf-8", body),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => e.into_response(),
    }
}

/// `site.xml` (the home page) or `<type>-<n>.xml`; `None` for anything else.
async fn build_file(state: &AppState, file: &str) -> ApiResult<Option<String>> {
    let Some(name) = file.strip_suffix(".xml") else {
        return Ok(None);
    };
    let base = state.config.base();
    let mut urls: Vec<(String, Option<DateTime<Utc>>)> = Vec::new();
    if name == "site" {
        let mut newest = None;
        for type_id in sitemap_types(state) {
            newest = newest.max(objects::sitemap_summary(state, &type_id).await?.1);
        }
        urls.push((format!("{base}/"), newest));
    } else {
        let Some((type_id, n)) = name.rsplit_once('-') else {
            return Ok(None);
        };
        let Ok(n) = n.parse::<i64>() else {
            return Ok(None);
        };
        if n < 1 || !sitemap_types(state).iter().any(|t| t == type_id) {
            return Ok(None);
        }
        let entries =
            objects::sitemap_entries(state, type_id, (n - 1) * SITEMAP_PAGE, SITEMAP_PAGE).await?;
        if entries.is_empty() {
            return Ok(None);
        }
        urls.extend(
            entries
                .into_iter()
                .map(|e| (format!("{base}{}", e.path), Some(e.updated_at))),
        );
    }
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    for (loc, last) in urls {
        out.push_str("  <url>\n    <loc>");
        out.push_str(&xml_escape(&loc));
        out.push_str("</loc>\n");
        if let Some(t) = last {
            out.push_str(&format!("    <lastmod>{}</lastmod>\n", w3c(t)));
        }
        out.push_str("  </url>\n");
    }
    out.push_str("</urlset>\n");
    Ok(Some(out))
}

/// One feed entry.
struct Entry {
    id: String,
    title: String,
    link: String,
    published: DateTime<Utc>,
    updated: DateTime<Utc>,
    summary: String,
    html: String,
}

struct Channel {
    title: String,
    description: String,
    base: String,
    entries: Vec<Entry>,
}

fn parse_time(v: &Value) -> Option<DateTime<Utc>> {
    v.as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.to_utc())
}

async fn channel(state: &AppState) -> ApiResult<Channel> {
    let title = settings::get_str(&state.pool, "site.title", "My Site").await?;
    let tagline = settings::get_str(&state.pool, "site.tagline", "").await?;
    let base = state.config.base().to_string();
    let items = if state.types().content(FEED_TYPE).is_some() {
        objects::list_public_brief(
            state,
            FEED_TYPE,
            &PublicListQuery {
                limit: FEED_ITEMS,
                ..Default::default()
            },
        )
        .await?
    } else {
        Vec::new()
    };
    let entries = items
        .iter()
        .filter_map(|i| {
            let path = i.get("path")?.as_str()?;
            let published = parse_time(&i["published_at"])?;
            let body = i.get("body").unwrap_or(&Value::Null);
            let html = if body.is_null() {
                String::new()
            } else {
                absolutize(&cms_richtext::render(body), &base)
            };
            let summary = match i.get("excerpt").and_then(Value::as_str).map(str::trim) {
                Some(e) if !e.is_empty() => e.to_string(),
                _ => summarize(&cms_richtext::plain_text(body), 60),
            };
            Some(Entry {
                id: format!("urn:uuid:{}", i.get("id")?.as_str()?),
                title: i
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                link: format!("{base}{path}"),
                published,
                updated: parse_time(&i["updated_at"]).unwrap_or(published),
                summary,
                html,
            })
        })
        .collect();
    Ok(Channel {
        description: if tagline.is_empty() {
            title.clone()
        } else {
            tagline
        },
        title,
        base,
        entries,
    })
}

/// The first `words` words of `text`, with an ellipsis when cut.
fn summarize(text: &str, words: usize) -> String {
    let all: Vec<&str> = text.split_whitespace().collect();
    if all.len() <= words {
        all.join(" ")
    } else {
        format!("{}…", all[..words].join(" "))
    }
}

/// Makes site-relative `href`/`src` URLs in `html` absolute.
fn absolutize(html: &str, base: &str) -> String {
    use lol_html::{RewriteStrSettings, element, rewrite_str};
    rewrite_str(
        html,
        RewriteStrSettings::new().append_element_content_handler(element!("[href], [src]", |el| {
            for attr in ["href", "src"] {
                if let Some(v) = el.get_attribute(attr)
                    && v.starts_with('/')
                    && !v.starts_with("//")
                {
                    el.set_attribute(attr, &format!("{base}{v}"))?;
                }
            }
            Ok(())
        })),
    )
    .unwrap_or_else(|_| html.to_string())
}

async fn rss(State(state): State<AppState>) -> Response {
    match channel(&state).await {
        Ok(c) => xml("application/rss+xml; charset=utf-8", render_rss(&c)),
        Err(e) => e.into_response(),
    }
}

async fn atom(State(state): State<AppState>) -> Response {
    match channel(&state).await {
        Ok(c) => xml("application/atom+xml; charset=utf-8", render_atom(&c)),
        Err(e) => e.into_response(),
    }
}

fn render_rss(c: &Channel) -> String {
    let e = xml_escape;
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" xmlns:content=\"http://purl.org/rss/1.0/modules/content/\">\n<channel>\n",
    );
    out.push_str(&format!("  <title>{}</title>\n", e(&c.title)));
    out.push_str(&format!("  <link>{}/</link>\n", e(&c.base)));
    out.push_str(&format!(
        "  <description>{}</description>\n",
        e(&c.description)
    ));
    out.push_str(&format!(
        "  <atom:link href=\"{}/feed\" rel=\"self\" type=\"application/rss+xml\"/>\n",
        e(&c.base)
    ));
    out.push_str("  <language>en</language>\n");
    if let Some(first) = c.entries.first() {
        out.push_str(&format!(
            "  <lastBuildDate>{}</lastBuildDate>\n",
            first.updated.max(first.published).to_rfc2822()
        ));
    }
    for item in &c.entries {
        out.push_str("  <item>\n");
        out.push_str(&format!("    <title>{}</title>\n", e(&item.title)));
        out.push_str(&format!("    <link>{}</link>\n", e(&item.link)));
        out.push_str(&format!(
            "    <guid isPermaLink=\"false\">{}</guid>\n",
            e(&item.id)
        ));
        out.push_str(&format!(
            "    <pubDate>{}</pubDate>\n",
            item.published.to_rfc2822()
        ));
        out.push_str(&format!(
            "    <description>{}</description>\n",
            e(&item.summary)
        ));
        if !item.html.is_empty() {
            out.push_str(&format!(
                "    <content:encoded>{}</content:encoded>\n",
                e(&item.html)
            ));
        }
        out.push_str("  </item>\n");
    }
    out.push_str("</channel>\n</rss>\n");
    out
}

fn render_atom(c: &Channel) -> String {
    let e = xml_escape;
    let updated = c
        .entries
        .iter()
        .map(|i| i.updated.max(i.published))
        .max()
        .unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\" xml:lang=\"en\">\n",
    );
    out.push_str(&format!("  <title>{}</title>\n", e(&c.title)));
    out.push_str(&format!("  <subtitle>{}</subtitle>\n", e(&c.description)));
    out.push_str(&format!(
        "  <link rel=\"alternate\" type=\"text/html\" href=\"{}/\"/>\n",
        e(&c.base)
    ));
    out.push_str(&format!(
        "  <link rel=\"self\" type=\"application/atom+xml\" href=\"{}/feed/atom\"/>\n",
        e(&c.base)
    ));
    out.push_str(&format!("  <id>{}/</id>\n", e(&c.base)));
    out.push_str(&format!("  <updated>{}</updated>\n", w3c(updated)));
    out.push_str(&format!(
        "  <author>\n    <name>{}</name>\n  </author>\n",
        e(&c.title)
    ));
    for item in &c.entries {
        out.push_str("  <entry>\n");
        out.push_str(&format!("    <title>{}</title>\n", e(&item.title)));
        out.push_str(&format!(
            "    <link rel=\"alternate\" type=\"text/html\" href=\"{}\"/>\n",
            e(&item.link)
        ));
        out.push_str(&format!("    <id>{}</id>\n", e(&item.id)));
        out.push_str(&format!(
            "    <published>{}</published>\n",
            w3c(item.published)
        ));
        out.push_str(&format!(
            "    <updated>{}</updated>\n",
            w3c(item.updated.max(item.published))
        ));
        if !item.summary.is_empty() {
            out.push_str(&format!(
                "    <summary type=\"text\">{}</summary>\n",
                e(&item.summary)
            ));
        }
        if !item.html.is_empty() {
            out.push_str(&format!(
                "    <content type=\"html\">{}</content>\n",
                e(&item.html)
            ));
        }
        out.push_str("  </entry>\n");
    }
    out.push_str("</feed>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_drops_forbidden_characters() {
        assert_eq!(xml_escape("a&b<c>\"'\u{1}"), "a&amp;b&lt;c&gt;&quot;&apos;");
    }

    #[test]
    fn links_become_absolute() {
        let html = absolutize(
            r#"<a href="/about">A</a><img src="/media/x.png"><a href="https://x.org/">X</a><a href="//cdn">C</a>"#,
            "https://site.example",
        );
        assert!(
            html.contains(r#"href="https://site.example/about""#),
            "{html}"
        );
        assert!(html.contains(r#"src="https://site.example/media/x.png""#));
        assert!(html.contains(r#"href="https://x.org/""#));
        assert!(html.contains(r#"href="//cdn""#));
    }

    #[test]
    fn summaries_cut_on_words() {
        assert_eq!(summarize("one two three", 2), "one two…");
        assert_eq!(summarize(" one  two ", 5), "one two");
    }
}
