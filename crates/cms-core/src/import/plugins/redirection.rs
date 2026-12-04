//! Redirection (E16c-05, `docs/migration/plugins.md` §6.4): its items
//! (`redirection_items`) → redirect rules ([`crate::redirects`]).
//!
//! - A plain URL item becomes an exact rule with its status code.
//! - A regex of the form `^/a/(.*)$` (or `^/a(.*)$`) with the target
//!   `/b/$1` (`/b$1`) is exactly a prefix rule: `/a` → `/b`.
//! - Anything else is reported: other regexes, match types other than the
//!   URL (login, role, referrer, agent, cookie, header, IP, …: route
//!   middleware for a T2 conversion), 404/410 and pass/random actions, and
//!   disabled items (rules have no disabled state).

use cms_wp::dump::Dump;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Item;

/// A rule to create.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Redirect {
    pub source: String,
    /// `exact` or `prefix`.
    #[serde(rename = "match")]
    pub match_kind: String,
    pub target: String,
    pub status_code: i32,
    pub note: String,
}

/// What Redirection gives the import.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Redirection {
    pub rules: Vec<Redirect>,
    #[serde(skip)]
    pub items: Vec<Item>,
}

/// `^/a/(.*)$` → `/a/`, `^/a(.*)$` → `/a`.
fn prefix_of(regex: &str) -> Option<String> {
    let inner = regex
        .strip_prefix('^')?
        .strip_suffix('$')
        .unwrap_or(regex.strip_prefix('^')?);
    let lit = inner
        .strip_suffix("(.*)")
        .or_else(|| inner.strip_suffix("(.+)"))?;
    let plain = lit.starts_with('/')
        && lit
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/-_".contains(c));
    plain.then(|| lit.to_string())
}

/// Reads the items of the dump's Redirection tables.
pub fn read(dump: &Dump) -> Redirection {
    let mut out = Redirection::default();
    for r in dump.rows("redirection_items") {
        let get = |k: &str| r.get(k).cloned().flatten().unwrap_or_default();
        let url = get("url");
        let source = format!("redirect {url}");
        let code: i32 = get("action_code").parse().unwrap_or(301);
        let data: Value = serde_json::from_str(&get("action_data")).unwrap_or(Value::Null);
        let target = data["url"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| get("action_data"));
        if get("status") != "enabled" {
            out.items.push(Item::reported(
                "redirection",
                source,
                "disabled in Redirection, so not imported (redirect rules have no disabled state)",
            ));
            continue;
        }
        if get("match_type") != "url" {
            out.items.push(Item::reported(
                "redirection",
                source,
                format!(
                    "matches on “{}”: conditional redirects need a converted module (T2)",
                    get("match_type")
                ),
            ));
            continue;
        }
        match get("action_type").as_str() {
            "url" => {}
            "error" => {
                out.items.push(Item::reported(
                    "redirection",
                    source,
                    format!("answers {code}: there are no {code} rules; the address stays unknown"),
                ));
                continue;
            }
            other => {
                out.items.push(Item::reported(
                    "redirection",
                    source,
                    format!("the “{other}” action has no counterpart"),
                ));
                continue;
            }
        }
        let regex = get("regex") == "1";
        let rule = if regex {
            match (prefix_of(&url), target.strip_suffix("$1")) {
                (Some(from), Some(to)) if !to.contains('$') => Some(Redirect {
                    source: from.trim_end_matches('/').to_string(),
                    match_kind: "prefix".into(),
                    target: to.trim_end_matches('/').to_string(),
                    status_code: code,
                    note: format!("From Redirection's {url}"),
                }),
                _ => None,
            }
        } else {
            Some(Redirect {
                source: url.clone(),
                match_kind: "exact".into(),
                target: target.clone(),
                status_code: code,
                note: "From Redirection".into(),
            })
        };
        match rule {
            Some(rule) => {
                out.items.push(Item::mapped(
                    "redirection",
                    source,
                    format!(
                        "{} rule {} → {} ({})",
                        rule.match_kind, rule.source, rule.target, rule.status_code
                    ),
                ));
                out.rules.push(rule);
            }
            None => out.items.push(Item::reported(
                "redirection",
                source,
                format!(
                    "the regular expression → {target} isn't a prefix, so it can't be a rule here"
                ),
            )),
        }
    }
    for g in dump.rows("redirection_groups") {
        if g.get("module_id")
            .cloned()
            .flatten()
            .as_deref()
            .is_some_and(|m| m != "1")
        {
            out.items.push(Item::reported(
                "redirection",
                format!(
                    "group {}",
                    g.get("name").cloned().flatten().unwrap_or_default()
                ),
                "an Apache/Nginx server-config group",
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regex_prefixes() {
        assert_eq!(prefix_of("^/blog/(.*)$").as_deref(), Some("/blog/"));
        assert_eq!(prefix_of("^/old(.*)$").as_deref(), Some("/old"));
        assert_eq!(prefix_of("^/(\\d+)/(\\d+)/?$"), None);
        assert_eq!(prefix_of("/a/(.*)"), None, "anchored only");
    }
}
