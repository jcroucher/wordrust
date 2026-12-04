//! Client ID metadata documents (E13-11): a client whose `client_id` is an
//! `https` URL is the JSON document at that URL. The crate validates
//! documents (`oauth_as::cimd`) but never fetches; this module fetches.
//!
//! - **The fetch** goes through [`crate::egress::get`]: `https` only, public
//!   addresses only and pinned (no DNS rebinding), no redirects, 5 s, and the
//!   draft's 5 KB cap at the socket. Only a `200` counts.
//! - **On failure** the authorization request is refused on an error page.
//!   Nothing falls back to an older copy or to a registration.
//! - **Caching**: a document that validated is used for [`FRESH_FOR`], then
//!   fetched again on the next authorization request. Failures aren't cached.
//! - **Budget**: anyone can mint document URLs, and each new one is a fetch
//!   and a stored client, so fetches are limited per host
//!   ([`FETCHES_PER_HOST`]) and overall ([`FETCHES_TOTAL`]) per 15 minutes;
//!   past that the request is refused with a 429. Only a client some user
//!   holds a live grant from is exempt from the shared budget (it keeps its
//!   host's). Document clients nobody
//!   holds a grant for are swept a day after they were last stored
//!   ([`super::store::PgStore::sweep_idle_clients`]).
//! - **The client** goes into the store like any other, so the token endpoint
//!   and `/mcp` treat it the same. It's public (PKCE, no secret), and its
//!   redirect URIs must be on the document's own origin (the crate's strict
//!   default; native apps with loopback redirects use registration instead).

use std::sync::Arc;
use std::time::Duration;

use oauth_as::cimd::{
    CimdPolicy, ClientIdUrl, MAX_CLIENT_ID_DOCUMENT_BYTES, ValidatedClientIdDocument,
};
use oauth_as::{Client, ScopeSet};

use super::AsFuture;
use crate::egress::EgressConfig;

/// How long a validated document is trusted before it's fetched again.
pub const FRESH_FOR: Duration = Duration::from_secs(5 * 60);
/// Document fetches per host, and from all hosts, per 15-minute window.
pub const FETCHES_PER_HOST: u32 = 20;
pub const FETCHES_TOTAL: u32 = 300;

/// Why a document client was refused: the HTTP status for the error page,
/// and a description naming a rule (never the document's own text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub message: String,
}

fn refusal(message: impl Into<String>) -> Refusal {
    Refusal {
        status: 400,
        message: message.into(),
    }
}
const TIMEOUT: Duration = Duration::from_secs(5);

/// One `GET` of a document URL: the status and body, or why there's none.
pub trait Fetcher: Send + Sync {
    fn get<'a>(&'a self, url: &'a str) -> AsFuture<'a, Result<(u16, Vec<u8>), String>>;
}

/// The real fetcher, on the host's egress rules.
pub struct EgressFetcher(pub EgressConfig);

impl Fetcher for EgressFetcher {
    fn get<'a>(&'a self, url: &'a str) -> AsFuture<'a, Result<(u16, Vec<u8>), String>> {
        Box::pin(async move {
            let url = url::Url::parse(url).map_err(|_| "not a URL".to_string())?;
            crate::egress::get(
                &url,
                "application/json",
                MAX_CLIENT_ID_DOCUMENT_BYTES,
                TIMEOUT,
                &self.0,
            )
            .await
            .map(|r| (r.status, r.body))
            .map_err(|e| e.message)
        })
    }
}

/// Whether `client_id` names a metadata document rather than a stored client.
pub fn is_document_url(client_id: &str) -> bool {
    client_id.starts_with("https://")
}

pub struct Cimd {
    policy: CimdPolicy,
    fetcher: Arc<dyn Fetcher>,
    /// Every scope the site offers: the ceiling, and what a document that
    /// names none may ask for (the user still chooses on the consent screen).
    scopes: ScopeSet,
    fresh: moka::sync::Cache<String, ()>,
    budget: crate::auth::limiter::LoginLimiter,
}

impl Cimd {
    pub fn new(fetcher: Arc<dyn Fetcher>, scopes: &[String]) -> Self {
        let scopes = ScopeSet::parse(&scopes.join(" ")).unwrap_or_default();
        let mut policy = CimdPolicy::new();
        policy.registration_bounds.allowed_scopes = scopes.clone();
        Cimd {
            policy,
            fetcher,
            scopes,
            fresh: moka::sync::Cache::builder()
                .max_capacity(10_000)
                .time_to_live(FRESH_FOR)
                .build(),
            budget: crate::auth::limiter::LoginLimiter::with_ip_limit(0).evicting_oldest(),
        }
    }

    /// The crate's policy, for its metadata (`client_id_metadata_document_supported`).
    pub fn policy(&self) -> &CimdPolicy {
        &self.policy
    }

    /// `Ok(None)`: fetched recently, the stored client stands. `Ok(Some)`:
    /// the client to store. `Err`: why the request must be refused (a rule,
    /// never the document's own text).
    /// `granted`: some user holds a live grant from this client.
    pub async fn resolve(&self, client_id: &str, granted: bool) -> Result<Option<Client>, Refusal> {
        let url = ClientIdUrl::parse(client_id, &self.policy).map_err(|e| {
            refusal(format!(
                "the client ID isn't a valid metadata document URL ({e:?})"
            ))
        })?;
        if self.fresh.contains_key(client_id) {
            return Ok(None);
        }
        let host = url::Url::parse(url.as_str())
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
            .unwrap_or_default();
        // A client some user holds a grant from (so someone consented to it)
        // re-validates against its own host's budget only. Every other fetch,
        // new document or merely stored one, shares one budget: anyone can
        // mint documents on as many hosts as they like, and must not be able
        // to lock out clients people use, or to buy unlimited re-fetches.
        let busy = Refusal {
            status: 429,
            message: "Too many new apps are signing in right now. Try again in 15 minutes.".into(),
        };
        if !granted && self.budget.exhausted("cimd", FETCHES_TOTAL) {
            return Err(busy);
        }
        if !self
            .budget
            .try_begin(&format!("cimd-host:{host}"), FETCHES_PER_HOST)
            || (!granted && !self.budget.try_begin("cimd", FETCHES_TOTAL))
        {
            return Err(busy);
        }
        let (status, body) = self.fetcher.get(url.as_str()).await.map_err(|e| {
            refusal(format!(
                "the client's metadata document couldn't be fetched: {e}"
            ))
        })?;
        if status != 200 {
            return Err(refusal(format!(
                "the client's metadata document answered {status}, not 200"
            )));
        }
        let doc = ValidatedClientIdDocument::validate(&url, &body, &self.policy).map_err(|e| {
            refusal(format!(
                "the client's metadata document was refused ({e:?})"
            ))
        })?;
        let mut client = doc.to_client();
        if client.allowed_scopes.is_empty() {
            client.allowed_scopes = self.scopes.clone();
        }
        // A request that names no scope gets read access, as for other clients.
        client.default_scopes = ScopeSet::parse("content:read")
            .ok()
            .filter(|d| d.is_subset(&client.allowed_scopes))
            .unwrap_or_default();
        self.fresh.insert(client_id.to_string(), ());
        Ok(Some(client))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    pub struct Fixtures(pub Mutex<HashMap<String, (u16, Vec<u8>)>>, pub Mutex<u32>);

    impl Fetcher for Fixtures {
        fn get<'a>(&'a self, url: &'a str) -> AsFuture<'a, Result<(u16, Vec<u8>), String>> {
            Box::pin(async move {
                *self.1.lock().unwrap() += 1;
                self.0
                    .lock()
                    .unwrap()
                    .get(url)
                    .cloned()
                    .ok_or_else(|| "connection refused".to_string())
            })
        }
    }

    const ID: &str = "https://app.example/client.json";

    fn cimd(docs: &[(&str, u16, &str)]) -> (Cimd, Arc<Fixtures>) {
        let f = Arc::new(Fixtures(
            Mutex::new(
                docs.iter()
                    .map(|(u, s, b)| (u.to_string(), (*s, b.as_bytes().to_vec())))
                    .collect(),
            ),
            Mutex::new(0),
        ));
        let scopes = ["content:read".to_string(), "content:write".to_string()];
        (Cimd::new(f.clone(), &scopes), f)
    }

    #[tokio::test]
    async fn a_valid_document_becomes_a_public_client_and_is_cached() {
        let doc = format!(
            r#"{{"client_id":"{ID}","client_name":"App","redirect_uris":["https://app.example/cb"]}}"#
        );
        let (c, f) = cimd(&[(ID, 200, &doc)]);
        let client = c.resolve(ID, false).await.unwrap().unwrap();
        assert_eq!(client.client_id.as_str(), ID);
        assert_eq!(client.name.as_deref(), Some("App"));
        assert!(matches!(client.auth, oauth_as::ClientAuth::Public));
        assert_eq!(
            client.allowed_scopes.to_string(),
            "content:read content:write"
        );
        assert_eq!(client.default_scopes.to_string(), "content:read");
        assert!(
            c.resolve(ID, false).await.unwrap().is_none(),
            "fresh: not fetched again"
        );
        assert_eq!(*f.1.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn bad_documents_and_failed_fetches_are_refused_and_not_cached() {
        let other_origin =
            format!(r#"{{"client_id":"{ID}","redirect_uris":["https://evil.example/cb"]}}"#);
        let wrong_id = r#"{"client_id":"https://app.example/other.json","redirect_uris":["https://app.example/cb"]}"#;
        let secret = format!(
            r#"{{"client_id":"{ID}","client_secret":"x","redirect_uris":["https://app.example/cb"]}}"#
        );
        for (status, body) in [
            (200, other_origin.as_str()),
            (200, wrong_id),
            (200, secret.as_str()),
            (200, "not json"),
            (302, ""),
            (404, ""),
        ] {
            let (c, f) = cimd(&[(ID, status, body)]);
            assert!(c.resolve(ID, false).await.is_err(), "{status} {body}");
            assert!(c.resolve(ID, false).await.is_err(), "not cached");
            assert_eq!(*f.1.lock().unwrap(), 2);
        }
        let (c, _) = cimd(&[]);
        assert!(
            c.resolve(ID, false)
                .await
                .unwrap_err()
                .message
                .contains("couldn't be fetched")
        );
        // Never fetched: not https, or an address that isn't public.
        for id in [
            "http://app.example/c.json",
            "https://127.0.0.1/c.json",
            "https://10.0.0.1/c.json",
        ] {
            let (c, f) = cimd(&[]);
            assert!(c.resolve(id, false).await.is_err(), "{id}");
            assert_eq!(*f.1.lock().unwrap(), 0, "{id}");
        }
    }

    #[tokio::test]
    async fn new_documents_are_fetched_within_a_budget() {
        let (c, f) = cimd(&[]);
        for i in 0..FETCHES_PER_HOST {
            let r = c
                .resolve(&format!("https://app.example/c{i}.json"), false)
                .await
                .unwrap_err();
            assert_eq!(r.status, 400);
        }
        let r = c
            .resolve("https://app.example/one-more.json", false)
            .await
            .unwrap_err();
        assert_eq!(r.status, 429);
        assert_eq!(
            *f.1.lock().unwrap(),
            FETCHES_PER_HOST,
            "refused before fetching"
        );
        // Another host has its own budget.
        assert_eq!(
            c.resolve("https://other.example/c.json", false)
                .await
                .unwrap_err()
                .status,
            400
        );
    }

    #[tokio::test]
    async fn new_documents_on_many_hosts_cant_lock_out_a_client_people_use() {
        let doc = format!(r#"{{"client_id":"{ID}","redirect_uris":["https://app.example/cb"]}}"#);
        let (c, _) = cimd(&[(ID, 200, &doc)]);
        for i in 0..FETCHES_TOTAL {
            let _ = c
                .resolve(&format!("https://h{i}.attacker.example/c.json"), false)
                .await;
        }
        let r = c
            .resolve("https://fresh.example/c.json", false)
            .await
            .unwrap_err();
        assert_eq!(r.status, 429, "the shared budget is spent");
        assert!(
            c.resolve(ID, true).await.unwrap().is_some(),
            "a granted client still re-validates"
        );
    }

    #[tokio::test]
    async fn the_egress_fetcher_refuses_names_that_resolve_to_private_addresses() {
        let mut config = EgressConfig::default();
        config
            .resolve
            .insert("internal.example".into(), "10.1.2.3".parse().unwrap());
        let err = EgressFetcher(config)
            .get("https://internal.example/client.json")
            .await
            .unwrap_err();
        assert!(err.contains("isn't a public address"), "{err}");
    }
}
