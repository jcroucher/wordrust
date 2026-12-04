//! Recognising links to the old WordPress site, so they can be pointed at the
//! imported items.

use url::Url;

use crate::routes;

/// The old site's address(es), from the WXR channel.
#[derive(Debug, Clone, Default)]
pub struct OldSite {
    /// Lowercased hosts without a leading `www.`.
    hosts: Vec<String>,
}

/// A link into the old site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Internal {
    /// Normalised path (see [`routes::normalize`]).
    pub path: String,
    /// `?p=ID` / `?page_id=ID` / `?attachment_id=ID`.
    pub wp_id: Option<u64>,
    /// `?query#fragment` to keep, already prefixed (`#team`), or empty.
    pub suffix: String,
}

impl OldSite {
    pub fn new<'a>(urls: impl IntoIterator<Item = &'a str>) -> Self {
        let mut hosts = Vec::new();
        for u in urls {
            if let Some(h) = Url::parse(u).ok().and_then(|u| u.host_str().map(bare_host))
                && !hosts.contains(&h)
            {
                hosts.push(h);
            }
        }
        Self { hosts }
    }

    /// Whether `url` points at the old site: absolute with one of its hosts, or
    /// root-relative (`/about/`). Protocol-relative URLs count as absolute.
    pub fn internal(&self, url: &str) -> Option<Internal> {
        let url = url.trim();
        let parsed = if url.starts_with("//") {
            Url::parse(&format!("https:{url}")).ok()?
        } else if url.starts_with('/') {
            Url::parse(&format!("https://old.invalid{url}")).ok()?
        } else {
            let u = Url::parse(url).ok()?;
            let host = u.host_str().map(bare_host)?;
            if !matches!(u.scheme(), "http" | "https") || !self.hosts.contains(&host) {
                return None;
            }
            u
        };
        if url.starts_with("//") {
            let host = parsed.host_str().map(bare_host)?;
            if !self.hosts.contains(&host) {
                return None;
            }
        }
        let wp_id = parsed.query_pairs().find_map(|(k, v)| {
            matches!(k.as_ref(), "p" | "page_id" | "attachment_id")
                .then(|| v.parse::<u64>().ok())
                .flatten()
        });
        let mut suffix = String::new();
        if wp_id.is_none()
            && let Some(q) = parsed.query()
        {
            suffix.push('?');
            suffix.push_str(q);
        }
        if let Some(f) = parsed.fragment() {
            suffix.push('#');
            suffix.push_str(f);
        }
        Some(Internal {
            path: routes::normalize(&percent_decode(parsed.path())),
            wp_id,
            suffix,
        })
    }
}

impl OldSite {
    /// An absolute or protocol-relative URL on the old site as a site-relative
    /// one, path case and query kept (`https://www.old.test/a/B.jpg?x` →
    /// `/a/B.jpg?x`). `None` for other hosts and URLs already relative.
    pub fn relative(&self, url: &str) -> Option<String> {
        let url = url.trim();
        let parsed = if url.starts_with("//") {
            Url::parse(&format!("https:{url}")).ok()?
        } else {
            Url::parse(url).ok()?
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            return None;
        }
        let host = parsed.host_str().map(bare_host)?;
        if !self.hosts.contains(&host) {
            return None;
        }
        let mut out = parsed.path().to_string();
        if let Some(q) = parsed.query() {
            out.push('?');
            out.push_str(q);
        }
        if let Some(f) = parsed.fragment() {
            out.push('#');
            out.push_str(f);
        }
        Some(out)
    }
}

fn bare_host(h: &str) -> String {
    let h = h.to_ascii_lowercase();
    h.strip_prefix("www.").map(str::to_string).unwrap_or(h)
}

/// Decodes `%XX` escapes (WordPress percent-encodes Unicode slugs in links).
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> OldSite {
        OldSite::new(["https://www.example.com", "http://example.com/"])
    }

    #[test]
    fn recognises_internal_links() {
        let s = site();
        let i = s
            .internal("https://example.com/about/team/#people")
            .unwrap();
        assert_eq!(i.path, "/about/team");
        assert_eq!(i.suffix, "#people");
        assert_eq!(i.wp_id, None);
        assert_eq!(
            s.internal("http://www.example.com/?page_id=12")
                .unwrap()
                .wp_id,
            Some(12)
        );
        assert_eq!(s.internal("/contact/").unwrap().path, "/contact");
        assert_eq!(
            s.internal("//example.com/x?utm=1").unwrap().suffix,
            "?utm=1"
        );
        assert!(s.internal("https://other.org/about/").is_none());
        assert!(s.internal("mailto:a@example.com").is_none());
        assert!(s.internal("#top").is_none());
        assert!(s.internal("relative/path").is_none());
    }

    #[test]
    fn relative_keeps_case_and_query() {
        let s = site();
        assert_eq!(
            s.relative("http://WWW.example.com/wp-content/uploads/2024/03/Harbour.JPG?v=2")
                .as_deref(),
            Some("/wp-content/uploads/2024/03/Harbour.JPG?v=2")
        );
        assert_eq!(s.relative("//example.com/a#b").as_deref(), Some("/a#b"));
        assert!(s.relative("https://other.org/a").is_none());
        assert!(s.relative("/already/relative").is_none());
    }

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(percent_decode("/caf%C3%A9/"), "/café/");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }
}
