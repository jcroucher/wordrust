//! Which OAuth clients may register and connect (E13-11).
//!
//! `[oauth]` in `cms.toml`, or `CMS_OAUTH_*`:
//!
//! - `cimd` (`CMS_OAUTH_CIMD`, default on): clients that identify themselves
//!   with a client ID metadata document URL. MCP's preferred way.
//! - `dcr` (`CMS_OAUTH_DCR`, default on): RFC 7591 dynamic registration at
//!   `POST /oauth/register`, for clients that don't do CIMD yet. Deprecated by
//!   MCP 2026-07-28.
//! - `deny` (`CMS_OAUTH_DENY`, comma-separated): refused everywhere, whoever
//!   registered them. Existing grants stop working at the next request.
//! - `allow` (`CMS_OAUTH_ALLOW`): when non-empty, a self-registered client
//!   (CIMD or DCR) must match it. Clients an operator added with
//!   `cms oauth client-add` aren't held to it.
//!
//! An entry is a `client_id` (exactly), a host (`claude.ai`), or a domain
//! and its subdomains (`*.example.com`). A host entry matches the host of a
//! CIMD `client_id` URL and the host of every redirect URI: one listed host
//! denies a client, and allowing one takes all of its hosts (or its ID).

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OAuthConfig {
    pub cimd: bool,
    pub dcr: bool,
    pub allow: Vec<String>,
    pub deny: Vec<String>,
}

impl Default for OAuthConfig {
    fn default() -> Self {
        OAuthConfig {
            cimd: true,
            dcr: true,
            allow: Vec::new(),
            deny: Vec::new(),
        }
    }
}

/// How a client came to exist, for the allow list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Added by an operator (`cms oauth client-add`).
    Operator,
    /// A client ID metadata document or a dynamic registration.
    SelfRegistered,
}

/// The allow and deny lists, normalised.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientPolicy {
    allow: Vec<String>,
    deny: Vec<String>,
}

fn normalise(entries: &[String]) -> Vec<String> {
    entries
        .iter()
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty())
        .collect()
}

/// A URI the policy checks, and its host when it has one.
#[derive(Debug)]
struct Target {
    uri: String,
    host: Option<String>,
}

fn host(uri: &str) -> Option<String> {
    url::Url::parse(uri)
        .ok()?
        .host_str()
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
}

impl ClientPolicy {
    pub fn new(config: &OAuthConfig) -> Self {
        ClientPolicy {
            allow: normalise(&config.allow),
            deny: normalise(&config.deny),
        }
    }

    /// Whether there's anything to check.
    pub fn is_open(&self) -> bool {
        self.allow.is_empty() && self.deny.is_empty()
    }

    /// Whether `entry` names `target`: its whole URI, or its host (`*.`
    /// for a domain and its subdomains). A URI with no host (a custom
    /// scheme) can only be named whole.
    fn names(entry: &str, target: &Target) -> bool {
        if entry == target.uri {
            return true;
        }
        let Some(host) = &target.host else {
            return false;
        };
        let entry = entry.to_ascii_lowercase();
        match entry.strip_prefix("*.") {
            Some(domain) => *host == domain || host.ends_with(&format!(".{domain}")),
            None => *host == entry,
        }
    }

    /// Deny semantics: the client ID, or any one of its targets, is listed.
    fn any_named(list: &[String], client_id: &str, targets: &[Target]) -> bool {
        list.iter()
            .any(|e| e == client_id || targets.iter().any(|t| Self::names(e, t)))
    }

    /// Allow semantics: the client ID is listed, or every one of its targets
    /// is (an allowed redirect next to an unlisted or hostless one doesn't
    /// get through).
    fn all_named(list: &[String], client_id: &str, targets: &[Target]) -> bool {
        list.iter().any(|e| e == client_id)
            || (!targets.is_empty()
                && targets
                    .iter()
                    .all(|t| list.iter().any(|e| Self::names(e, t))))
    }

    /// Every redirect URI, and a CIMD client ID: each one is checked, whether
    /// or not it parses to a host.
    fn targets(client_id: &str, redirect_uris: &[String]) -> Vec<Target> {
        let mut targets: Vec<Target> = redirect_uris
            .iter()
            .map(|u| Target {
                uri: u.clone(),
                host: host(u),
            })
            .collect();
        if client_id.starts_with("https://") {
            targets.push(Target {
                uri: client_id.to_string(),
                host: host(client_id),
            });
        }
        targets
    }

    /// Whether the deny list names `client_id` or one of its hosts (checked
    /// before a metadata document is fetched).
    pub fn denies(&self, client_id: &str, redirect_uris: &[String]) -> bool {
        Self::any_named(
            &self.deny,
            client_id,
            &Self::targets(client_id, redirect_uris),
        )
    }

    /// Whether `client_id`, redirecting to `redirect_uris`, may register or
    /// connect.
    pub fn permits(&self, client_id: &str, redirect_uris: &[String], origin: Origin) -> bool {
        let targets = Self::targets(client_id, redirect_uris);
        if Self::any_named(&self.deny, client_id, &targets) {
            return false;
        }
        origin == Origin::Operator
            || self.allow.is_empty()
            || Self::all_named(&self.allow, client_id, &targets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(allow: &[&str], deny: &[&str]) -> ClientPolicy {
        ClientPolicy::new(&OAuthConfig {
            allow: allow.iter().map(|s| s.to_string()).collect(),
            deny: deny.iter().map(|s| s.to_string()).collect(),
            ..OAuthConfig::default()
        })
    }

    const CLAUDE: &str = "https://claude.ai/oauth/mcp-oauth-client-metadata";

    #[test]
    fn deny_wins_over_everything_and_matches_ids_hosts_and_domains() {
        let p = policy(
            &["claude.ai"],
            &["https://claude.ai/oauth/mcp-oauth-client-metadata"],
        );
        assert!(!p.permits(CLAUDE, &[], Origin::SelfRegistered));
        assert!(!p.permits(CLAUDE, &[], Origin::Operator));

        let p = policy(&[], &["*.evil.example"]);
        let evil = ["https://app.evil.example/cb".to_string()];
        assert!(!p.permits("dcr-1", &evil, Origin::SelfRegistered));
        let apex = ["https://evil.example/cb".to_string()];
        assert!(!p.permits("dcr-1", &apex, Origin::SelfRegistered));
        let fine = ["https://notevil.example/cb".to_string()];
        assert!(p.permits("dcr-1", &fine, Origin::SelfRegistered));

        let p = policy(&[], &["Cursor-Client"]);
        assert!(!p.permits("Cursor-Client", &[], Origin::SelfRegistered));
        assert!(p.permits("cursor-client", &[], Origin::SelfRegistered));
    }

    #[test]
    fn a_non_empty_allow_list_holds_self_registered_clients_only() {
        let p = policy(&["claude.ai", "localhost"], &[]);
        assert!(p.permits(CLAUDE, &[], Origin::SelfRegistered));
        let local = ["http://localhost:33418/callback".to_string()];
        assert!(p.permits("dcr-1", &local, Origin::SelfRegistered));
        let other = ["https://other.example/cb".to_string()];
        assert!(!p.permits("https://other.example/client", &[], Origin::SelfRegistered));
        assert!(!p.permits("dcr-2", &other, Origin::SelfRegistered));
        // Every host must be allowed, not just one of them.
        let mixed = [
            "http://localhost:33418/callback".to_string(),
            "https://attacker.example/cb".to_string(),
        ];
        assert!(!p.permits("dcr-3", &mixed, Origin::SelfRegistered));
        assert!(!p.permits("dcr-4", &[], Origin::SelfRegistered));
        // A hostless redirect (a custom scheme) must be listed whole.
        let custom = [
            "http://localhost:33418/callback".to_string(),
            "com.attacker.app:/cb".to_string(),
        ];
        assert!(!p.permits("dcr-5", &custom, Origin::SelfRegistered));
        let p2 = policy(&["localhost", "com.example.app:/cb"], &["com.bad.app:/cb"]);
        let listed = [
            "http://localhost:33418/callback".to_string(),
            "com.example.app:/cb".to_string(),
        ];
        assert!(p2.permits("dcr-6", &listed, Origin::SelfRegistered));
        assert!(!p2.permits(
            "dcr-7",
            &["com.bad.app:/cb".to_string()],
            Origin::SelfRegistered
        ));
        let p = policy(&["https://app.example/client.json"], &[]);
        assert!(p.permits(
            "https://app.example/client.json",
            &[],
            Origin::SelfRegistered
        ));
        assert!(p.permits("ops", &other, Origin::Operator));
        assert!(policy(&[], &[]).is_open());
        assert!(policy(&[], &[]).permits("x", &other, Origin::SelfRegistered));
    }
}
