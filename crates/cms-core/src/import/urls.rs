//! The per-URL report (E14-13): every public address the old WordPress site
//! answered, listed from the export, and what a site here answers for it (200,
//! 301s ending in a 200, or missing). The wizard checks staging after each dry
//! run and the live site after the commit, in-process.
//!
//! The list covers what WordPress serves for an export: each public item at its
//! permalink and `?p=` / `?page_id=`, each post's feed, embed view and date
//! archives, each attachment's page, `?attachment_id=` and file, each term's
//! archive (nested path), feed and `?cat=` / `?tag=`, each author's archive and
//! `?author=`, and the home page, feeds and page 2.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use cms_wp::wxr::{Item, Wxr};
use serde::{Deserialize, Serialize};

use super::parity::{Fetcher, Site, follow};
use super::report::Report;

/// One old-site address.
#[derive(Debug, Clone, PartialEq)]
pub struct OldUrl {
    /// Path and query.
    pub url: String,
    /// `item`, `short`, `feed`, `embed`, `date`, `attachment`, `file`,
    /// `term`, `author` or `site`.
    pub kind: &'static str,
    /// The item's or term's title, when there is one.
    pub title: String,
    /// Why it isn't public here on purpose, when it isn't.
    pub expected: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UrlSummary {
    pub total: usize,
    /// Answered 200 at the same address.
    pub ok: usize,
    /// Answered with 301s ending in a 200.
    pub redirect: usize,
    pub missing: usize,
    /// Not public here on purpose (a password-protected post is a draft, a
    /// type the plan skips, a file that couldn't be imported).
    pub excluded: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UrlCheck {
    pub url: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// The final status after redirects (0: no answer, or a redirect loop).
    pub status: u16,
    /// Each hop: `301 /old → /new`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirects: Vec<String>,
    /// `ok`, `redirect`, `missing` or `excluded`.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UrlReport {
    pub summary: UrlSummary,
    pub items: Vec<UrlCheck>,
}

/// Path and query of a URL (`https://old.example/a/?p=1` → `/a/?p=1`).
fn path_of(link: &str) -> Option<String> {
    let u = url::Url::parse(link.trim()).ok()?;
    Some(match u.query() {
        Some(q) => format!("{}?{q}", u.path()),
        None => u.path().to_string(),
    })
}

/// Post types WordPress keeps to itself: no public URLs.
fn internal_type(post_type: &str) -> bool {
    post_type.starts_with("wp_")
        || matches!(
            post_type,
            "attachment"
                | "nav_menu_item"
                | "revision"
                | "custom_css"
                | "customize_changeset"
                | "oembed_cache"
                | "user_request"
        )
}

/// Every public old-site address in `wxr`. `skipped_types` are post types the
/// plan doesn't import (type → reason); `report` is the import's, for what it
/// left out on purpose.
pub fn old_urls(
    wxr: &Wxr,
    skipped_types: &HashMap<String, String>,
    report: &Report,
) -> Vec<OldUrl> {
    let mut out: BTreeMap<String, OldUrl> = BTreeMap::new();
    let mut add = |url: String, kind: &'static str, title: &str, expected: Option<String>| {
        out.entry(url.clone()).or_insert(OldUrl {
            url,
            kind,
            title: title.to_string(),
            expected,
        });
    };
    let drafted: BTreeSet<&str> = report
        .items
        .iter()
        .filter(|i| {
            i.warnings
                .iter()
                .any(|w| w.message.contains("password-protected"))
        })
        .filter_map(|i| i.old_path.as_deref())
        .collect();
    let lost: BTreeSet<String> = report
        .media_failures
        .iter()
        .filter_map(|f| path_of(&f.url))
        .collect();
    let pages: HashMap<u64, &Item> = wxr
        .items
        .iter()
        .filter(|i| i.post_type == "page")
        .map(|i| (i.post_id, i))
        .collect();

    for item in &wxr.items {
        // Attachments are `inherit` (public with their parent).
        let public = item.status == "publish"
            || (item.post_type == "attachment" && item.status == "inherit");
        if !public {
            continue;
        }
        let Some(link) = path_of(&item.link) else {
            continue;
        };
        if item.post_type == "attachment" {
            let file = item.attachment_url.as_deref().and_then(path_of);
            let why = file
                .as_ref()
                .filter(|f| lost.contains(*f))
                .map(|_| "The file couldn't be imported (see media failures).".to_string());
            add(link, "attachment", &item.title, why.clone());
            add(
                format!("/?attachment_id={}", item.post_id),
                "short",
                &item.title,
                why.clone(),
            );
            if let Some(f) = file {
                add(f, "file", &item.title, why);
            }
            continue;
        }
        if internal_type(&item.post_type) {
            continue;
        }
        let expected = if !item.post_password.is_empty() {
            Some("Password-protected in WordPress: a draft here.".to_string())
        } else {
            skipped_types
                .get(&item.post_type)
                .map(|r| format!("Not imported: {r}"))
        };
        // Drafted by the import, though the check above should catch it.
        let expected = expected.or_else(|| {
            drafted
                .contains(link.as_str())
                .then(|| "Imported as a draft.".to_string())
        });
        // Pages the export links as `?page_id=`: WordPress serves them at their
        // slug path too.
        if item.post_type == "page"
            && link.contains("page_id=")
            && let Some(p) = super::wp_page_path(&pages, item)
        {
            add(p, "item", &item.title, expected.clone());
        }
        add(link.clone(), "item", &item.title, expected.clone());
        let short = if item.post_type == "page" {
            "page_id"
        } else {
            "p"
        };
        add(
            format!("/?{short}={}", item.post_id),
            "short",
            &item.title,
            expected.clone(),
        );
        if item.post_type == "post" && !link.contains('?') {
            let base = link.trim_end_matches('/');
            add(
                format!("{base}/feed/"),
                "feed",
                &item.title,
                expected.clone(),
            );
            add(
                format!("{base}/embed/"),
                "embed",
                &item.title,
                expected.clone(),
            );
            if expected.is_none()
                && let Some(d) = item.post_date
            {
                for f in ["/%Y/", "/%Y/%m/", "/%Y/%m/%d/"] {
                    add(d.format(f).to_string(), "date", "", None);
                }
            }
        }
    }

    let chain = |t: &cms_wp::wxr::Term| {
        let mut chain = vec![t.slug.clone()];
        let mut parent = t.parent.clone();
        while let Some(p) = wxr
            .terms
            .iter()
            .find(|x| x.taxonomy == t.taxonomy && x.slug == parent && !parent.is_empty())
        {
            chain.insert(0, p.slug.clone());
            parent = p.parent.clone();
            if chain.len() > 10 {
                break;
            }
        }
        chain.join("/")
    };
    for t in &wxr.terms {
        let (base, short) = match t.taxonomy.as_str() {
            "category" => ("category", format!("/?cat={}", t.id)),
            "post_tag" => ("tag", format!("/?tag={}", t.slug)),
            _ => continue,
        };
        add(format!("/{base}/{}/", chain(t)), "term", &t.name, None);
        add(format!("/{base}/{}/feed/", chain(t)), "feed", &t.name, None);
        add(short, "short", &t.name, None);
    }
    for a in &wxr.authors {
        add(
            format!("/author/{}/", a.login),
            "author",
            &a.display_name,
            None,
        );
        add(format!("/?author={}", a.id), "short", &a.display_name, None);
    }
    for u in ["/", "/feed/", "/comments/feed/", "/page/2/"] {
        add(u.to_string(), "site", "", None);
    }
    out.into_values().collect()
}

/// Requests every URL from `site` (following its 301s) and classifies it.
pub async fn check(fetcher: &dyn Fetcher, host: &str, urls: Vec<OldUrl>) -> UrlReport {
    let site = Site {
        fetcher,
        hosts: vec![host.to_string()],
    };
    let mut report = UrlReport::default();
    for u in urls {
        let (side, _) = follow(&site, &u.url).await;
        let outcome = match (&u.expected, side.status) {
            (Some(_), s) if s != 200 => "excluded",
            (_, 200) if side.redirects.is_empty() => "ok",
            (_, 200) => "redirect",
            _ => "missing",
        };
        let s = &mut report.summary;
        s.total += 1;
        match outcome {
            "ok" => s.ok += 1,
            "redirect" => s.redirect += 1,
            "excluded" => s.excluded += 1,
            _ => s.missing += 1,
        }
        report.items.push(UrlCheck {
            url: u.url,
            kind: u.kind.to_string(),
            title: u.title,
            status: side.status,
            redirects: side.redirects,
            outcome: outcome.to_string(),
            note: u.expected.filter(|_| outcome == "excluded"),
        });
    }
    report
}

/// A page of a report: filtered by outcome, kind and text in the URL or title.
pub fn filter<'a>(
    report: &'a UrlReport,
    outcome: Option<&str>,
    kind: Option<&str>,
    q: Option<&str>,
) -> Vec<&'a UrlCheck> {
    let q = q.map(str::to_lowercase).filter(|q| !q.is_empty());
    report
        .items
        .iter()
        .filter(|i| outcome.is_none_or(|o| i.outcome == o))
        .filter(|i| kind.is_none_or(|k| i.kind == k))
        .filter(|i| {
            q.as_ref().is_none_or(|q| {
                i.url.to_lowercase().contains(q) || i.title.to_lowercase().contains(q)
            })
        })
        .collect()
}
