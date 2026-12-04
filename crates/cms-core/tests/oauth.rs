//! E13-07: the `AuthorizationServer` trait with its `oauth-as` adapter (the
//! whole authorization code flow, consent narrowing, audience, refresh reuse,
//! revocation, the refusals) and the Hydra stub, both used as `dyn`.

use std::sync::Arc;

use cms_core::oauth::embedded::{Embedded, Endpoints};
use cms_core::oauth::hydra::Hydra;
use cms_core::oauth::{AuthorizationServer, AuthorizeError};
use oauth_as::{Client, ClientAuth, ClientId, GrantType, MemoryStorage, ScopeSet};
use serde_json::Value;
use uuid::Uuid;

const SITE: &str = "https://site.example";
const RESOURCE: &str = "https://site.example/mcp";
const REDIRECT: &str = "https://client.example/callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn query(extra: &[(&str, &str)]) -> Vec<(String, String)> {
    let challenge = oauth_as::pkce::code_challenge_s256(VERIFIER);
    let mut q = pairs(&[
        ("response_type", "code"),
        ("client_id", "claude"),
        ("redirect_uri", REDIRECT),
        ("scope", "content:read content:write content:publish"),
        ("state", "xyz"),
        ("code_challenge_method", "S256"),
        ("resource", RESOURCE),
    ]);
    q.push(("code_challenge".into(), challenge));
    for (k, v) in extra {
        q.retain(|(key, _)| key != k);
        q.push((k.to_string(), v.to_string()));
    }
    q
}

async fn server() -> Embedded<MemoryStorage> {
    let scopes = cms_core::mcp::tokens::Scope::ALL
        .iter()
        .map(|s| s.as_str().to_string())
        .collect();
    let s = Embedded::new(Endpoints::for_site(SITE, scopes), MemoryStorage::new());
    s.register_client(Client {
        client_id: ClientId::new("claude"),
        auth: ClientAuth::Public,
        grant_types: vec![GrantType::AuthorizationCode, GrantType::RefreshToken],
        redirect_uris: vec![REDIRECT.into()],
        allowed_scopes: ScopeSet::parse("content:read content:write content:publish").unwrap(),
        default_scopes: ScopeSet::parse("content:read").unwrap(),
        name: Some("Claude".into()),
        registration: None,
    })
    .await
    .unwrap();
    s
}

fn query_of(location: &str) -> Vec<(String, String)> {
    url::Url::parse(location)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

fn get<'a>(q: &'a [(String, String)], key: &str) -> Option<&'a str> {
    q.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// Consent → code → tokens, as `dyn AuthorizationServer`.
async fn tokens(s: &dyn AuthorizationServer, granted: &[&str]) -> Value {
    let q = query(&[]);
    let granted: Vec<String> = granted.iter().map(|s| s.to_string()).collect();
    let location = s.approve(&q, Uuid::nil(), &granted).await.unwrap();
    let back = query_of(&location);
    assert!(location.starts_with(REDIRECT), "{location}");
    assert_eq!(get(&back, "state"), Some("xyz"));
    assert_eq!(get(&back, "iss"), Some(SITE), "RFC 9207 iss");
    s.token(&pairs(&[
        ("grant_type", "authorization_code"),
        ("client_id", "claude"),
        ("code", get(&back, "code").unwrap()),
        ("redirect_uri", REDIRECT),
        ("code_verifier", VERIFIER),
        ("resource", RESOURCE),
    ]))
    .await
    .unwrap()
}

#[tokio::test]
async fn the_code_flow_end_to_end() {
    let s: Arc<dyn AuthorizationServer> = Arc::new(server().await);
    assert_eq!(s.name(), "oauth-as");

    // The consent screen shows the client's name, what it asked for and the
    // resource the token will be bound to.
    let consent = s.authorize(&query(&[])).await.unwrap();
    assert_eq!(consent.client_name.as_deref(), Some("Claude"));
    // (In the crate's order: sorted.)
    assert_eq!(
        consent.scopes,
        ["content:publish", "content:read", "content:write"]
    );
    assert_eq!(consent.resource, [RESOURCE]);
    // A client that leaves `resource` out still gets a bound token.
    let bare: Vec<_> = query(&[])
        .into_iter()
        .filter(|(k, _)| k != "resource")
        .collect();
    assert_eq!(s.authorize(&bare).await.unwrap().resource, [RESOURCE]);

    // The user grants less than was asked; the token carries what they chose.
    let t = tokens(s.as_ref(), &["content:read", "content:write"]).await;
    assert_eq!(t["scope"], "content:read content:write");
    assert_eq!(t["token_type"], "Bearer");
    let access = t["access_token"].as_str().unwrap();
    let grant = s.validate(access, RESOURCE).await.unwrap().unwrap();
    assert_eq!(grant.user_id, Uuid::nil());
    assert_eq!(grant.client_id, "claude");
    assert_eq!(grant.scopes, ["content:read", "content:write"]);
    assert!(grant.expires_at > chrono::Utc::now());

    // A token is only for the resource it was issued for (RFC 8707).
    assert!(
        s.validate(access, "https://other.example/mcp")
            .await
            .unwrap()
            .is_none()
    );
    assert!(s.validate("made-up", RESOURCE).await.unwrap().is_none());

    // Refresh rotates; presenting the spent refresh token again revokes the
    // whole family, including the access token the rotation produced.
    let refresh = t["refresh_token"].as_str().unwrap().to_string();
    let form = |token: &str| {
        pairs(&[
            ("grant_type", "refresh_token"),
            ("client_id", "claude"),
            ("refresh_token", token),
            ("resource", RESOURCE),
        ])
    };
    let rotated = s.token(&form(&refresh)).await.unwrap();
    let new_access = rotated["access_token"].as_str().unwrap().to_string();
    assert_ne!(rotated["refresh_token"].as_str().unwrap(), refresh);
    assert!(s.validate(&new_access, RESOURCE).await.unwrap().is_some());
    let reuse = s.token(&form(&refresh)).await.unwrap_err();
    assert_eq!(reuse.error, "invalid_grant");
    assert!(s.validate(&new_access, RESOURCE).await.unwrap().is_none());

    // Revocation (RFC 7009).
    let t = tokens(s.as_ref(), &["content:read"]).await;
    let access = t["access_token"].as_str().unwrap();
    s.revoke(&pairs(&[("client_id", "claude"), ("token", access)]))
        .await
        .unwrap();
    assert!(s.validate(access, RESOURCE).await.unwrap().is_none());
    // Unknown tokens revoke fine, as the RFC says.
    s.revoke(&pairs(&[("client_id", "claude"), ("token", "nope")]))
        .await
        .unwrap();
}

#[tokio::test]
async fn refusals() {
    let s = server().await;

    // A plain PKCE challenge, or none, never reaches consent.
    for q in [
        query(&[("code_challenge_method", "plain")]),
        query(&[])
            .into_iter()
            .filter(|(k, _)| k != "code_challenge")
            .collect(),
    ] {
        match s.authorize(&q).await {
            Err(AuthorizeError::Redirect(to)) => {
                assert_eq!(
                    get(&query_of(&to), "error"),
                    Some("invalid_request"),
                    "{to}"
                );
                assert_eq!(get(&query_of(&to), "iss"), Some(SITE));
            }
            other => panic!("{other:?}"),
        }
    }

    // A redirect URI that doesn't match exactly is shown, never followed.
    let q = query(&[("redirect_uri", "https://client.example/callback/")]);
    assert!(matches!(
        s.authorize(&q).await,
        Err(AuthorizeError::Direct(_))
    ));
    let q = query(&[("client_id", "unknown")]);
    assert!(matches!(
        s.authorize(&q).await,
        Err(AuthorizeError::Direct(_))
    ));

    // A token for another resource isn't issued.
    let q = query(&[("resource", "https://other.example/mcp")]);
    assert!(matches!(
        s.authorize(&q).await,
        Err(AuthorizeError::Redirect(_))
    ));

    // Consent can only narrow: nothing outside the request, and not nothing.
    let q = query(&[("scope", "content:read")]);
    for granted in [
        vec!["content:read".to_string(), "content:publish".into()],
        vec![],
    ] {
        assert!(matches!(
            s.approve(&q, Uuid::nil(), &granted).await,
            Err(AuthorizeError::Direct(_))
        ));
    }

    // Denial goes back to the client as access_denied, with iss.
    let to = s.deny(&query(&[])).await.unwrap();
    assert_eq!(get(&query_of(&to), "error"), Some("access_denied"));
    assert_eq!(get(&query_of(&to), "state"), Some("xyz"));
    assert_eq!(get(&query_of(&to), "iss"), Some(SITE));

    // The code is single use, and needs the right verifier.
    let location = s
        .approve(&query(&[]), Uuid::nil(), &["content:read".into()])
        .await
        .unwrap();
    let back = query_of(&location);
    let redeem = |verifier: &str| {
        pairs(&[
            ("grant_type", "authorization_code"),
            ("client_id", "claude"),
            ("code", get(&back, "code").unwrap()),
            ("redirect_uri", REDIRECT),
            ("code_verifier", verifier),
        ])
    };
    let wrong = s.token(&redeem("x".repeat(43).as_str())).await.unwrap_err();
    assert_eq!(wrong.error, "invalid_grant");
    // A wrong verifier doesn't spend the code (the verifier has 256 bits, so
    // guessing gets nowhere); redeeming it does.
    s.token(&redeem(VERIFIER)).await.unwrap();
    assert_eq!(
        s.token(&redeem(VERIFIER)).await.unwrap_err().error,
        "invalid_grant"
    );

    // Grants nobody here uses.
    let e = s
        .token(&pairs(&[
            ("grant_type", "client_credentials"),
            ("client_id", "claude"),
        ]))
        .await
        .unwrap_err();
    assert_eq!(e.error, "unsupported_grant_type");
    assert_eq!(e.status, 400);

    // DCR is off unless an adapter offers it (E13-11).
    assert!(s.register(&serde_json::json!({})).await.is_err());
}

#[tokio::test]
async fn metadata_says_what_the_server_does() {
    let s = server().await;
    let m = s.metadata();
    assert_eq!(m["issuer"], SITE);
    assert_eq!(
        m["authorization_endpoint"],
        format!("{SITE}/oauth/authorize")
    );
    assert_eq!(m["token_endpoint"], format!("{SITE}/oauth/token"));
    assert_eq!(m["revocation_endpoint"], format!("{SITE}/oauth/revoke"));
    assert_eq!(
        m["code_challenge_methods_supported"],
        serde_json::json!(["S256"])
    );
    assert_eq!(m["authorization_response_iss_parameter_supported"], true);
    // Only what the site serves.
    assert_eq!(
        m["grant_types_supported"],
        serde_json::json!(["authorization_code", "refresh_token"])
    );
    assert!(m.get("device_authorization_endpoint").is_none());
    assert!(
        m["scopes_supported"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "content:publish")
    );
}

#[tokio::test]
async fn hydra_stub() {
    let s: Arc<dyn AuthorizationServer> = Arc::new(Hydra {
        public_url: "https://auth.example/".into(),
        admin_url: "http://hydra:4445".into(),
    });
    assert_eq!(s.name(), "hydra");
    assert_eq!(s.metadata()["issuer"], "https://auth.example");
    assert_eq!(
        s.metadata()["token_endpoint"],
        "https://auth.example/oauth2/token"
    );
    assert!(matches!(
        s.authorize(&query(&[])).await,
        Err(AuthorizeError::Direct(e)) if e.status == 503
    ));
    assert_eq!(
        s.token(&[]).await.unwrap_err().error,
        "temporarily_unavailable"
    );
    assert!(s.validate("t", RESOURCE).await.is_err());
}
