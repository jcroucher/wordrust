//! The parity crawler (E14-12, PLAN §12.1): crawls the old WordPress site,
//! asks the new site for every URL it found, and compares them per URL
//! (status, redirects, title, canonical, meta description, h1, links, images,
//! forms). It also checks every internal link on the new pages. The result is
//! one JSON report: the evidence for "100% of URLs return 200 or 301" and
//! "0 broken internal links".
//!
//! Each side is a [`Fetcher`]: over HTTP ([`HttpFetcher`]) or a router called
//! in-process ([`RouterFetcher`], for a staging site that isn't served, and
//! for the self-test). Not built yet: the axe diff, the Lighthouse delta and
//! the visual diff (they need a browser, so they belong in the sandbox).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use serde::Serialize;
use url::Url;

/// One response, redirects not followed.
#[derive(Debug, Clone, Default)]
pub struct Fetched {
    pub status: u16,
    pub location: Option<String>,
    pub content_type: String,
    pub body: String,
}

pub type FetchFuture<'a> = Pin<Box<dyn Future<Output = Result<Fetched, String>> + Send + 'a>>;

/// Fetches a path (with query) from one site.
pub trait Fetcher: Send + Sync {
    fn get<'a>(&'a self, path_and_query: &'a str) -> FetchFuture<'a>;
}

/// A site over HTTP. Redirects are returned, not followed.
pub struct HttpFetcher {
    base: Url,
    client: reqwest::Client,
}

impl HttpFetcher {
    pub fn new(base: &str) -> Result<Self, String> {
        let base = Url::parse(base).map_err(|e| format!("{base}: {e}"))?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("wordrust-parity/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { base, client })
    }
}

/// Bodies larger than this aren't read (they aren't pages).
const MAX_BODY: usize = 5 * 1024 * 1024;

impl Fetcher for HttpFetcher {
    fn get<'a>(&'a self, path: &'a str) -> FetchFuture<'a> {
        Box::pin(async move {
            let url = self.base.join(path).map_err(|e| e.to_string())?;
            let res = self
                .client
                .get(url)
                .send()
                .await
                .map_err(|e| e.without_url().to_string())?;
            let status = res.status().as_u16();
            let header = |n: reqwest::header::HeaderName| {
                res.headers()
                    .get(n)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string)
            };
            let location = header(reqwest::header::LOCATION);
            let content_type = header(reqwest::header::CONTENT_TYPE).unwrap_or_default();
            let text = content_type.contains("html") || content_type.contains("xml");
            let body = if text && res.content_length().is_none_or(|n| n as usize <= MAX_BODY) {
                res.text().await.unwrap_or_default()
            } else {
                String::new()
            };
            Ok(Fetched {
                status,
                location,
                content_type,
                body,
            })
        })
    }
}

/// A site served by an axum router in this process.
pub struct RouterFetcher {
    router: axum::Router,
}

impl RouterFetcher {
    pub fn new(router: axum::Router) -> Self {
        Self { router }
    }
}

impl Fetcher for RouterFetcher {
    fn get<'a>(&'a self, path: &'a str) -> FetchFuture<'a> {
        Box::pin(async move {
            use http_body_util::BodyExt;
            use tower::ServiceExt;
            let req = axum::http::Request::builder()
                .uri(path)
                .body(axum::body::Body::empty())
                .map_err(|e| e.to_string())?;
            let res = self
                .router
                .clone()
                .oneshot(req)
                .await
                .map_err(|e| e.to_string())?;
            let (parts, body) = res.into_parts();
            let status = parts.status.as_u16();
            let header = |n: axum::http::header::HeaderName| {
                parts
                    .headers
                    .get(n)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string)
            };
            let location = header(axum::http::header::LOCATION);
            let content_type = header(axum::http::header::CONTENT_TYPE).unwrap_or_default();
            let bytes = body.collect().await.map_err(|e| e.to_string())?.to_bytes();
            let text = content_type.contains("html") || content_type.contains("xml");
            let body = if text {
                String::from_utf8_lossy(&bytes).into_owned()
            } else {
                String::new()
            };
            Ok(Fetched {
                status,
                location,
                content_type,
                body,
            })
        })
    }
}

/// One side of the comparison.
pub struct Site<'a> {
    pub fetcher: &'a dyn Fetcher,
    /// Hosts (no `www.`) whose absolute links count as this site.
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct CrawlOptions {
    /// Most old-site pages crawled.
    pub max_pages: usize,
    /// The site's name, left out when titles are compared ("Hello – Site").
    pub site_title: String,
    /// Paths to start from besides `/` and the sitemap.
    pub seeds: Vec<String>,
    /// Old URLs the import reported as not public here on purpose (a
    /// password-protected post is a draft): counted as excluded, with the
    /// reason, rather than missing.
    pub expected: BTreeMap<String, String>,
}

impl Default for CrawlOptions {
    fn default() -> Self {
        Self {
            max_pages: 5000,
            site_title: String::new(),
            seeds: Vec::new(),
            expected: BTreeMap::new(),
        }
    }
}

/// What a page says about itself.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PageFacts {
    pub title: String,
    pub description: Option<String>,
    pub canonical: Option<String>,
    pub h1: Vec<String>,
    pub links: usize,
    pub images: usize,
    pub forms: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Side {
    /// The final status after redirects.
    pub status: u16,
    /// Each hop: `301 /old → /new`.
    pub redirects: Vec<String>,
    #[serde(flatten)]
    pub facts: PageFacts,
}

#[derive(Debug, Clone, Serialize)]
pub struct PageReport {
    /// Path and query, as the old site linked it.
    pub url: String,
    pub old: Side,
    pub new: Side,
    /// `missing`, `title`, `description`, `h1`, `canonical`; empty when the page matches.
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BrokenLink {
    /// The new-site page the link is on.
    pub on: String,
    pub href: String,
    pub status: u16,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Summary {
    /// Old-site URLs that answered 200.
    pub urls: usize,
    /// Of those, ending in a 200 on the new site (directly or by 301s).
    pub reachable: usize,
    pub missing: usize,
    pub title_mismatches: usize,
    pub description_mismatches: usize,
    pub h1_mismatches: usize,
    pub canonical_mismatches: usize,
    pub broken_links: usize,
    /// Not public here on purpose (see [`CrawlOptions::expected`]).
    pub excluded: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ParityReport {
    pub summary: Summary,
    pub pages: Vec<PageReport>,
    pub broken_links: Vec<BrokenLink>,
    /// Old-site URLs that didn't answer 200 there either (not compared).
    pub old_not_ok: BTreeMap<String, u16>,
}

/// Crawls `old`, compares with `new`, and checks the new pages' links.
pub async fn crawl(old: &Site<'_>, new: &Site<'_>, opts: &CrawlOptions) -> ParityReport {
    let mut report = ParityReport::default();
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let push = |queue: &mut VecDeque<String>, seen: &mut BTreeSet<String>, u: String| {
        if seen.insert(u.clone()) {
            queue.push_back(u);
        }
    };
    push(&mut queue, &mut seen, "/".into());
    for s in &opts.seeds {
        push(&mut queue, &mut seen, s.clone());
    }
    for u in sitemap_urls(old).await {
        push(&mut queue, &mut seen, u);
    }
    // Links found on new pages, for the broken-link check: href → first page.
    let mut new_links: BTreeMap<String, String> = BTreeMap::new();
    let mut new_status: BTreeMap<String, u16> = BTreeMap::new();
    let mut pages = 0;
    while let Some(url) = queue.pop_front() {
        if pages >= opts.max_pages {
            break;
        }
        let old_side = follow(old, &url).await;
        if old_side.0.status != 200 {
            report.old_not_ok.insert(url.clone(), old_side.0.status);
            continue;
        }
        pages += 1;
        for link in links_of(&old_side.1, &url, &old.hosts) {
            if crawlable(&link) {
                push(&mut queue, &mut seen, link);
            }
        }
        let (new_side, new_body, final_url) = {
            let (side, body) = follow(new, &url).await;
            let last = side
                .redirects
                .last()
                .and_then(|h| h.rsplit(" → ").next())
                .map(str::to_string)
                .unwrap_or(url.clone());
            (side, body, last)
        };
        new_status.insert(final_url.clone(), new_side.status);
        for link in links_of(&new_body, &final_url, &new.hosts) {
            new_links.entry(link).or_insert_with(|| final_url.clone());
        }
        let mut issues = compare(&url, &old_side.0, &new_side, opts, &old.hosts, &new.hosts);
        if issues == ["missing"] && opts.expected.keys().any(|k| same_url(k, &url)) {
            issues = vec!["expected".into()];
        }
        report.pages.push(PageReport {
            url,
            old: old_side.0,
            new: new_side,
            issues,
        });
    }
    // An old URL the new site folds into another old URL (page 2 of a split
    // post → the post): that page is compared under its own URL.
    let old_urls: Vec<String> = report.pages.iter().map(|p| p.url.clone()).collect();
    for p in &mut report.pages {
        let Some(target) = p.new.redirects.last().and_then(|h| h.rsplit(" → ").next()) else {
            continue;
        };
        if p.new.status == 200
            && old_urls
                .iter()
                .any(|u| !same_url(u, &p.url) && same_url(u, target))
        {
            p.issues.clear();
        }
    }
    // Every internal link on the new pages resolves.
    for (href, on) in new_links {
        let status = match new_status.get(&href) {
            Some(s) => *s,
            None => follow(new, &href).await.0.status,
        };
        if status >= 400 || status == 0 {
            report.broken_links.push(BrokenLink { on, href, status });
        }
    }
    let s = &mut report.summary;
    s.urls = report.pages.len();
    for p in &report.pages {
        let has = |k: &str| p.issues.iter().any(|i| i == k);
        if has("missing") {
            s.missing += 1;
        } else if has("expected") {
            s.excluded += 1;
        } else {
            s.reachable += 1;
        }
        s.title_mismatches += usize::from(has("title"));
        s.description_mismatches += usize::from(has("description"));
        s.h1_mismatches += usize::from(has("h1"));
        s.canonical_mismatches += usize::from(has("canonical"));
    }
    s.broken_links = report.broken_links.len();
    report
}

/// Requests `url`, following redirects within the site (at most 6).
pub async fn follow(site: &Site<'_>, url: &str) -> (Side, String) {
    let mut side = Side::default();
    let mut current = url.to_string();
    for _ in 0..7 {
        let f = match site.fetcher.get(&current).await {
            Ok(f) => f,
            Err(_) => return (side, String::new()),
        };
        side.status = f.status;
        if (300..400).contains(&f.status)
            && let Some(loc) = f.location.as_deref()
        {
            let next = match local(loc, &current, &site.hosts) {
                Some(n) => n,
                // Off-site: stop here with the redirect's status.
                None => {
                    side.redirects
                        .push(format!("{} {current} → {loc}", f.status));
                    return (side, String::new());
                }
            };
            side.redirects
                .push(format!("{} {current} → {next}", f.status));
            current = next;
            continue;
        }
        if f.content_type.contains("html") {
            side.facts = facts(&f.body);
        }
        return (side, f.body);
    }
    side.status = 0;
    (side, String::new())
}

/// The same address, give or take a trailing slash (`/a/` and `/a`).
fn same_url(a: &str, b: &str) -> bool {
    let trim = |u: &str| {
        let (path, query) = u.split_once('?').map_or((u, None), |(p, q)| (p, Some(q)));
        (
            path.trim_end_matches('/').to_string(),
            query.map(str::to_string),
        )
    };
    trim(a) == trim(b)
}

/// Issues between an old page and what the new site answered for it.
/// Content is compared for pages that stand for themselves: singular pages
/// (WordPress prints a canonical only for those), the home page and term
/// archives. Lists the new site sends elsewhere on purpose (date and author
/// archives, paged lists, search) only need to answer.
fn compare(
    url: &str,
    old: &Side,
    new: &Side,
    opts: &CrawlOptions,
    old_hosts: &[String],
    new_hosts: &[String],
) -> Vec<String> {
    if new.status != 200 {
        return vec!["missing".into()];
    }
    let path = url.split('?').next().unwrap_or(url);
    let term_archive = (path.starts_with("/category/") || path.starts_with("/tag/"))
        && !path.contains("/page/")
        && !url.contains('?');
    let home = url == "/";
    if old.facts.canonical.is_none() && !home && !term_archive {
        return Vec::new();
    }
    let mut issues = Vec::new();
    if core_title(&old.facts.title, &opts.site_title)
        != core_title(&new.facts.title, &opts.site_title)
    {
        issues.push("title".into());
    }
    // WordPress core prints no meta description; compare where it had one.
    if let Some(d) = &old.facts.description
        && Some(norm(d)) != new.facts.description.as_deref().map(norm)
    {
        issues.push("description".into());
    }
    if old.facts.h1.iter().map(|h| norm(h)).collect::<Vec<_>>()
        != new.facts.h1.iter().map(|h| norm(h)).collect::<Vec<_>>()
        && !old.facts.h1.is_empty()
    {
        issues.push("h1".into());
    }
    // The old canonical must lead where the new page is (same path, or the
    // page the new site redirected to).
    if let (Some(oc), Some(nc)) = (&old.facts.canonical, &new.facts.canonical) {
        let o = local(oc, "/", old_hosts).map(|p| crate::routes::normalize(&p));
        let n = local(nc, "/", new_hosts).map(|p| crate::routes::normalize(&p));
        let final_path = new
            .redirects
            .last()
            .and_then(|h| h.rsplit(" → ").next())
            .map(crate::routes::normalize);
        if o.is_some() && o != n && final_path.is_none_or(|f| Some(f) != n) {
            issues.push("canonical".into());
        }
    }
    issues
}

/// `Hello – Fixture Site` → `hello`: the title without the site name. A
/// spaced hyphen counts as a separator; a hyphen inside a word doesn't.
fn core_title(t: &str, site: &str) -> String {
    let t = norm(t).replace(" - ", " – ");
    let site = norm(site);
    t.split(['–', '—', '|', '·', '•'])
        .map(str::trim)
        .filter(|p| !p.is_empty() && (site.is_empty() || *p != site))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Lowercased, entities decoded, whitespace collapsed.
fn norm(s: &str) -> String {
    decode_entities(s)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.find(';').filter(|e| *e <= 10);
        let decoded = end.and_then(|e| {
            let name = &after[..e];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "ndash" => Some('–'),
                "mdash" => Some('—'),
                "hellip" => Some('…'),
                "rsquo" => Some('’'),
                "lsquo" => Some('‘'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16)
                    .ok()
                    .and_then(char::from_u32),
                n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            }?;
            Some((c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &after[e + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Title, description, canonical, h1s and counts, read with lol_html.
pub fn facts(html: &str) -> PageFacts {
    use lol_html::{RewriteStrSettings, element, rewrite_str, text};
    let f = RefCell::new(PageFacts::default());
    let in_title = RefCell::new(String::new());
    let h1s = RefCell::new(Vec::<String>::new());
    let _ = rewrite_str(
        html,
        RewriteStrSettings::new()
            .append_element_content_handler(text!("title", |t| {
                in_title.borrow_mut().push_str(t.as_str());
                Ok(())
            }))
            .append_element_content_handler(element!("h1", |_| {
                h1s.borrow_mut().push(String::new());
                Ok(())
            }))
            .append_element_content_handler(text!("h1, h1 *", |t| {
                if let Some(last) = h1s.borrow_mut().last_mut() {
                    last.push_str(t.as_str());
                }
                Ok(())
            }))
            .append_element_content_handler(element!("meta[name='description' i]", |e| {
                f.borrow_mut().description = e.get_attribute("content");
                Ok(())
            }))
            .append_element_content_handler(element!("link[rel='canonical' i]", |e| {
                f.borrow_mut().canonical = e.get_attribute("href");
                Ok(())
            }))
            .append_element_content_handler(element!("a[href]", |_| {
                f.borrow_mut().links += 1;
                Ok(())
            }))
            .append_element_content_handler(element!("img", |_| {
                f.borrow_mut().images += 1;
                Ok(())
            }))
            .append_element_content_handler(element!("form", |_| {
                f.borrow_mut().forms += 1;
                Ok(())
            })),
    );
    let mut out = f.into_inner();
    out.title = decode_entities(in_title.into_inner().trim());
    out.h1 = h1s
        .into_inner()
        .into_iter()
        .map(|h| decode_entities(h.trim()))
        .collect();
    out
}

/// The site's internal `<a href>` links on a page, as paths with queries.
fn links_of(html: &str, page: &str, hosts: &[String]) -> Vec<String> {
    use lol_html::{RewriteStrSettings, element, rewrite_str};
    let found = RefCell::new(Vec::new());
    let _ = rewrite_str(
        html,
        RewriteStrSettings::new().append_element_content_handler(element!("a[href]", |e| {
            if let Some(h) = e.get_attribute("href") {
                found.borrow_mut().push(h);
            }
            Ok(())
        })),
    );
    let mut out: Vec<String> = found
        .into_inner()
        .iter()
        .filter_map(|h| local(&decode_entities(h), page, hosts))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// `href` (absolute, protocol-relative or relative to `page`) as a path with
/// query on this site, or `None` for other sites, fragments and non-http links.
fn local(href: &str, page: &str, hosts: &[String]) -> Option<String> {
    let href = href.trim();
    if href.is_empty()
        || href.starts_with('#')
        || href.starts_with("mailto:")
        || href.starts_with("tel:")
        || href.starts_with("javascript:")
    {
        return None;
    }
    let base = Url::parse(&format!(
        "http://local.invalid{}",
        if page.starts_with('/') { page } else { "/" }
    ))
    .ok()?;
    let u = if href.starts_with("//") {
        Url::parse(&format!("http:{href}")).ok()?
    } else {
        base.join(href).ok()?
    };
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let host = u
        .host_str()?
        .trim_start_matches("www.")
        .to_ascii_lowercase();
    if host != "local.invalid" && !hosts.contains(&host) {
        return None;
    }
    Some(match u.query() {
        Some(q) => format!("{}?{q}", u.path()),
        None => u.path().to_string(),
    })
}

/// Whether the crawler follows a link: pages, not files, admin or API.
fn crawlable(path: &str) -> bool {
    const SKIP: [&str; 7] = [
        "/wp-admin",
        "/wp-login.php",
        "/wp-json",
        "/xmlrpc.php",
        "/wp-content/",
        "/wp-includes/",
        "/admin",
    ];
    let p = path.split('?').next().unwrap_or(path);
    let file = p.rsplit('/').next().unwrap_or_default();
    !SKIP.iter().any(|s| p.starts_with(s))
        && !path.contains("replytocom=")
        && !(file.contains('.') && !file.ends_with(".html") && !file.ends_with(".htm"))
}

/// Page URLs from the old site's sitemap (`/wp-sitemap.xml`, WordPress ≥ 5.5).
async fn sitemap_urls(old: &Site<'_>) -> Vec<String> {
    let mut out = Vec::new();
    let mut maps = vec!["/wp-sitemap.xml".to_string()];
    let mut fetched = 0;
    while let Some(map) = maps.pop() {
        fetched += 1;
        if fetched > 50 {
            break;
        }
        let Ok(f) = old.fetcher.get(&map).await else {
            continue;
        };
        if f.status != 200 {
            continue;
        }
        for loc in f
            .body
            .split("<loc>")
            .skip(1)
            .filter_map(|s| s.split("</loc>").next())
        {
            if let Some(p) = local(&decode_entities(loc), "/", &old.hosts) {
                if p.ends_with(".xml") {
                    maps.push(p);
                } else if crawlable(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facts_from_a_page() {
        let f = facts(
            r#"<html><head><title>Hello &amp; Rust &#8211; Fixture Site</title>
            <meta name="description" content="About &quot;Rust&quot;"><link rel="canonical" href="https://old.test/hello/"></head>
            <body><h1>Hello <em>Rust</em></h1><a href="/a">a</a><a href="https://old.test/b">b</a><img src="x"><form></form></body></html>"#,
        );
        assert_eq!(f.title, "Hello & Rust – Fixture Site");
        assert_eq!(f.description.as_deref(), Some("About &quot;Rust&quot;"));
        assert_eq!(f.canonical.as_deref(), Some("https://old.test/hello/"));
        assert_eq!(f.h1, ["Hello Rust"]);
        assert_eq!((f.links, f.images, f.forms), (2, 1, 1));
    }

    #[test]
    fn titles_compare_without_the_site_name() {
        assert_eq!(
            core_title("Hello Rust – Fixture Site", "Fixture Site"),
            "hello rust"
        );
        assert_eq!(
            core_title("Hello Rust · Fixture Site", "Fixture Site"),
            "hello rust"
        );
        assert_eq!(
            core_title("Fixture Site | Hello Rust", "Fixture Site"),
            "hello rust"
        );
        assert_eq!(
            core_title("Well-made - Fixture Site", "Fixture Site"),
            "well-made"
        );
        assert_ne!(
            core_title("Hello Ruby – Fixture Site", "Fixture Site"),
            core_title("Hello Rust – Fixture Site", "Fixture Site")
        );
    }

    #[test]
    fn local_links_only() {
        let hosts = vec!["old.test".to_string()];
        assert_eq!(
            local("https://www.old.test/a/?x=1#f", "/", &hosts).as_deref(),
            Some("/a/?x=1")
        );
        assert_eq!(local("b", "/a/", &hosts).as_deref(), Some("/a/b"));
        assert_eq!(local("//old.test/c", "/", &hosts).as_deref(), Some("/c"));
        assert_eq!(local("https://elsewhere.test/a", "/", &hosts), None);
        assert_eq!(local("#top", "/", &hosts), None);
        assert_eq!(local("mailto:a@b", "/", &hosts), None);
        assert!(
            crawlable("/2024/01/post/")
                && crawlable("/?p=4")
                && !crawlable("/wp-content/uploads/a.jpg")
                && !crawlable("/wp-admin/")
        );
    }
}
