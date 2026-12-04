//! Update notices (E07-11): tells admins when a newer core release exists,
//! with its notes and the `cms upgrade` instructions. Notify only; nothing is
//! downloaded or installed.
//!
//! - The feed is a GitHub-style releases list (`[{tag_name, name, body,
//!   html_url, published_at, draft, prerelease}]`) at `CMS_UPDATE_FEED`,
//!   default the project's GitHub releases ([`DEFAULT_FEED`]) [I].
//! - `CMS_UPDATE_CHECK=off` turns checks off: no outbound request is ever
//!   made, and the API says checks are disabled.
//! - There is no background polling. The feed is fetched when an admin asks
//!   (the dashboard) and cached for [`CACHE_TTL`], so a busy admin costs one
//!   request per 12 hours.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const DEFAULT_FEED: &str = "https://api.github.com/repos/jcroucher/wordrust/releases";
pub const CACHE_TTL: Duration = Duration::from_secs(12 * 60 * 60);
const TIMEOUT: Duration = Duration::from_secs(5);
/// Where the upgrade steps are documented.
pub const UPGRADE_DOCS: &str = "docs/ops/releases.md#8-core-upgrades";

/// Update-check settings, from [`crate::config::Config`]
/// (`CMS_UPDATE_CHECK`, `CMS_UPDATE_FEED`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateConfig {
    /// `None` when checks are off.
    pub feed: Option<String>,
}

impl UpdateConfig {
    pub fn from_config(config: &crate::config::Config) -> Self {
        Self {
            feed: config
                .update_check
                .then(|| config.update_feed.trim().to_string())
                .filter(|f| !f.is_empty()),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct FeedRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// A release newer than the running core.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Release {
    pub version: String,
    pub name: Option<String>,
    /// Release notes as plain text (Markdown source); the admin shows it as text.
    pub notes: String,
    pub url: Option<String>,
    pub published_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatus {
    pub enabled: bool,
    pub current: String,
    pub update_available: bool,
    pub latest: Option<Release>,
    /// Every newer stable release, newest first (notes the admin may want to read).
    pub newer: Vec<Release>,
    pub instructions: String,
    pub docs: String,
    /// Why the check failed, if it did (the site works the same either way).
    pub error: Option<String>,
}

/// `v1.2.3`, `1.2.3` or `1.2` → (1, 2, 3). Pre-release suffixes are ignored
/// for ordering; pre-releases are filtered out of the feed anyway.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn instructions(version: &str) -> String {
    format!(
        "To move to {version}, back up the site, then run `cms upgrade` on the server. \
         It tests your site against the new core in the sandbox, migrates and restarts with health checks, \
         and reverts automatically if anything fails."
    )
}

/// Newer stable releases than `current`, newest first.
fn newer(current: &str, feed: Vec<FeedRelease>) -> Vec<Release> {
    let Some(cur) = parse_version(current) else {
        return Vec::new();
    };
    let mut out: Vec<((u64, u64, u64), Release)> = feed
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let v = parse_version(&r.tag_name)?;
            (v > cur).then(|| {
                (
                    v,
                    Release {
                        version: format!("{}.{}.{}", v.0, v.1, v.2),
                        name: r.name,
                        notes: r.body.unwrap_or_default(),
                        url: r.html_url,
                        published_at: r.published_at,
                    },
                )
            })
        })
        .collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.0));
    out.dedup_by(|a, b| a.0 == b.0);
    out.into_iter().map(|(_, r)| r).collect()
}

type Cached = (Instant, Result<Vec<Release>, String>);
static CACHE: LazyLock<Mutex<HashMap<String, Cached>>> = LazyLock::new(Default::default);

async fn fetch(feed: &str) -> Result<Vec<FeedRelease>, String> {
    let client = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent(concat!("wordrust/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let res = client
        .get(feed)
        .header("accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("couldn't reach the update feed: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("the update feed answered {}", res.status()));
    }
    let bytes = res.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("the update feed is too large".into());
    }
    serde_json::from_slice(&bytes)
        .map_err(|e| format!("the update feed isn't a releases list: {e}"))
}

/// The update status for `current` (normally `CARGO_PKG_VERSION`). Makes no
/// request when checks are off.
pub async fn status(config: &UpdateConfig, current: &str) -> UpdateStatus {
    let Some(feed) = &config.feed else {
        return UpdateStatus {
            enabled: false,
            current: current.to_string(),
            update_available: false,
            latest: None,
            newer: Vec::new(),
            instructions: String::new(),
            docs: UPGRADE_DOCS.into(),
            error: None,
        };
    };
    let key = format!("{feed}\n{current}");
    let cached = CACHE
        .lock()
        .expect("update cache lock")
        .get(&key)
        .filter(|(at, _)| at.elapsed() < CACHE_TTL)
        .map(|(_, r)| r.clone());
    let result = match cached {
        Some(r) => r,
        None => {
            let r = fetch(feed).await.map(|f| newer(current, f));
            if let Err(e) = &r {
                tracing::warn!(error = %e, "update check failed");
            }
            CACHE
                .lock()
                .expect("update cache lock")
                .insert(key, (Instant::now(), r.clone()));
            r
        }
    };
    let (newer, error) = match result {
        Ok(n) => (n, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let latest = newer.first().cloned();
    UpdateStatus {
        enabled: true,
        current: current.to_string(),
        update_available: latest.is_some(),
        instructions: latest
            .as_ref()
            .map(|r| instructions(&r.version))
            .unwrap_or_default(),
        latest,
        newer,
        docs: UPGRADE_DOCS.into(),
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.2"), Some((0, 2, 0)));
        assert_eq!(parse_version("1.0.0-rc.1"), Some((1, 0, 0)));
        assert_eq!(parse_version("nightly"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
    }

    #[test]
    fn config() {
        let mut c = crate::config::Config::default();
        assert_eq!(
            UpdateConfig::from_config(&c).feed.as_deref(),
            Some(DEFAULT_FEED)
        );
        c.update_check = false;
        assert_eq!(UpdateConfig::from_config(&c).feed, None);
    }

    #[test]
    fn only_newer_stable_releases_newest_first() {
        let feed: Vec<FeedRelease> = serde_json::from_value(serde_json::json!([
            { "tag_name": "v0.1.0" },
            { "tag_name": "v0.3.0", "body": "Three" },
            { "tag_name": "v0.4.0-rc.1", "prerelease": true },
            { "tag_name": "v0.2.1", "body": "Two" },
            { "tag_name": "v9.0.0", "draft": true },
            { "tag_name": "not-a-version" }
        ]))
        .unwrap();
        let n = newer("0.1.0", feed);
        let versions: Vec<&str> = n.iter().map(|r| r.version.as_str()).collect();
        assert_eq!(versions, ["0.3.0", "0.2.1"]);
        assert_eq!(n[0].notes, "Three");
    }
}
