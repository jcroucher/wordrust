//! E13-11: how clients get here. A client ID metadata document client signs
//! in without registering; a dynamically registered client works with CIMD
//! off; the allow and deny lists refuse clients at registration,
//! authorization, the token endpoint and `/mcp`. Documents come from a
//! fixture fetcher (the real one is `cimd::EgressFetcher`, unit-tested).

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::auth::Role;
use cms_core::oauth::cimd::Fetcher;
use cms_core::oauth::embedded::{Embedded, Endpoints, Options};
use cms_core::oauth::policy::{ClientPolicy, OAuthConfig};
use cms_core::oauth::store::PgStore;
use cms_core::oauth::{AsFuture, AuthorizationServer};
use cms_core::{Config, server};
use common::*;
use oauth_as::{IssuedToken, Storage};
use serde_json::{Value, json};

const ISSUER: &str = "http://test.local";
const RESOURCE: &str = "http://test.local/mcp";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const DOC: &str = "https://app.example/oauth/client.json";
const DOC_REDIRECT: &str = "https://app.example/oauth/callback";
const NATIVE_REDIRECT: &str = "http://127.0.0.1:33418/callback";

#[derive(Default)]
struct Fixtures {
    docs: Mutex<HashMap<String, String>>,
    fetches: Mutex<Vec<String>>,
}

impl Fetcher for Fixtures {
    fn get<'a>(&'a self, url: &'a str) -> AsFuture<'a, Result<(u16, Vec<u8>), String>> {
        Box::pin(async move {
            self.fetches.lock().unwrap().push(url.to_string());
            match self.docs.lock().unwrap().get(url) {
                Some(body) => Ok((200, body.clone().into_bytes())),
                None => Err("connection refused".into()),
            }
        })
    }
}

fn doc(id: &str, redirect: &str) -> String {
    json!({
        "client_id": id,
        "client_name": "Fixture App",
        "redirect_uris": [redirect],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    })
    .to_string()
}

struct Site {
    t: TestApp,
    fixtures: Arc<Fixtures>,
}

async fn site(name: &str, cimd: bool, dcr: bool, policy: OAuthConfig) -> Site {
    let fixtures = Arc::new(Fixtures::default());
    fixtures
        .docs
        .lock()
        .unwrap()
        .insert(DOC.into(), doc(DOC, DOC_REDIRECT));
    let f = fixtures.clone();
    let t = setup_with_oauth(
        name,
        |_| {},
        move |config: &Config, pool| -> Arc<dyn AuthorizationServer> {
            Arc::new(Embedded::with_options(
                Endpoints::for_site(
                    &config.base_url,
                    cms_core::mcp::tokens::Scope::ALL
                        .iter()
                        .map(|s| s.as_str().to_string())
                        .collect(),
                ),
                PgStore::new(pool.clone()),
                Options {
                    cimd: cimd.then_some(f as Arc<dyn Fetcher>),
                    dcr,
                    policy: ClientPolicy::new(&policy),
                },
            ))
        },
    )
    .await;
    Site { t, fixtures }
}

fn lists(allow: &[&str], deny: &[&str]) -> OAuthConfig {
    OAuthConfig {
        allow: allow.iter().map(|s| s.to_string()).collect(),
        deny: deny.iter().map(|s| s.to_string()).collect(),
        ..OAuthConfig::default()
    }
}

fn query(client_id: &str, redirect: &str) -> String {
    let challenge = oauth_as::pkce::code_challenge_s256(VERIFIER);
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", redirect),
            ("scope", "content:read content:write"),
            ("state", "xyz"),
            ("code_challenge_method", "S256"),
            ("code_challenge", challenge.as_str()),
            ("resource", RESOURCE),
        ])
        .finish()
}

fn param(location: &str, key: &str) -> Option<String> {
    url::Url::parse(location)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

async fn form(t: &TestApp, path: &str, pairs: &[(&str, &str)]) -> Res {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    t.send(
        Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap(),
    )
    .await
}

async fn register(t: &TestApp, metadata: Value) -> Res {
    t.send(
        Request::builder()
            .method(Method::POST)
            .uri("/oauth/register")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(metadata.to_string()))
            .unwrap(),
    )
    .await
}

fn native_registration() -> Value {
    json!({
        "client_name": "Native CLI",
        "redirect_uris": [NATIVE_REDIRECT],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "application_type": "native",
    })
}

/// authorize → consent (as an editor, granting `content:read`) → token.
async fn sign_in(t: &TestApp, client_id: &str, redirect: &str) -> Value {
    t.user("editor@example.com", Role::Editor).await;
    let session = t.login("editor@example.com").await;
    let q = query(client_id, redirect);
    let res = t.get(&format!("/oauth/authorize?{q}")).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.text());
    let res = t
        .call(
            Method::GET,
            &format!("/api/v1/oauth/consent?{q}"),
            Some(&session),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["consent"]["client_id"], client_id);
    let res = t
        .call(
            Method::POST,
            "/api/v1/oauth/consent",
            Some(&session),
            Some(json!({ "query": q, "scopes": ["content:read"] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let location = res.json()["redirect"].as_str().unwrap().to_string();
    assert!(location.starts_with(redirect), "{location}");
    assert_eq!(param(&location, "iss").as_deref(), Some(ISSUER));
    let code = param(&location, "code").unwrap();
    let res = form(
        t,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", redirect),
            ("client_id", client_id),
            ("code_verifier", VERIFIER),
            ("resource", RESOURCE),
        ],
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let tok = res.json();
    assert_eq!(tok["scope"], "content:read");
    tok
}

/// Serves the app and lists tools with `token` over real HTTP.
async fn tools_status(t: &TestApp, token: &str) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let app = server::app(t.state.clone());
    tokio::spawn(async move {
        let _ = server::serve(listener, app).await;
    });
    reqwest::Client::new()
        .post(url)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .bearer_auth(token)
        .body(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }).to_string(),
        )
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

#[tokio::test]
async fn a_metadata_document_client_signs_in_without_registering() {
    let s = site("oauth_clients_cimd", true, false, OAuthConfig::default()).await;
    let m =
        s.t.get("/.well-known/oauth-authorization-server")
            .await
            .json();
    assert_eq!(m["client_id_metadata_document_supported"], true);
    assert!(m.get("registration_endpoint").is_none(), "{m}");
    assert_eq!(
        register(&s.t, native_registration()).await.status,
        StatusCode::NOT_FOUND
    );

    let tok = sign_in(&s.t, DOC, DOC_REDIRECT).await;
    // Fetched once: the second authorization within FRESH_FOR uses the stored client.
    assert_eq!(s.fixtures.fetches.lock().unwrap().as_slice(), [DOC]);
    let stored = PgStore::new(s.t.state.pool.clone())
        .get_client(&oauth_as::ClientId::new(DOC))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.name.as_deref(), Some("Fixture App"));
    assert!(matches!(stored.auth, oauth_as::ClientAuth::Public));

    // The token works at /mcp, and refresh works for a document client.
    assert_ne!(
        tools_status(&s.t, tok["access_token"].as_str().unwrap()).await,
        401
    );
    let res = form(
        &s.t,
        "/oauth/token",
        &[
            ("grant_type", "refresh_token"),
            ("client_id", DOC),
            ("refresh_token", tok["refresh_token"].as_str().unwrap()),
        ],
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    // A document that can't be fetched, or that names a redirect on another
    // origin, is refused on the error page, never redirected.
    let missing = "https://gone.example/client.json";
    let res =
        s.t.get(&format!(
            "/oauth/authorize?{}",
            query(missing, "https://gone.example/cb")
        ))
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(res.headers.get(header::LOCATION).is_none());
    assert!(res.text().contains("couldn"), "{}", res.text());
    let sneaky = "https://sneaky.example/client.json";
    s.fixtures
        .docs
        .lock()
        .unwrap()
        .insert(sneaky.into(), doc(sneaky, "https://victim.example/cb"));
    let res =
        s.t.get(&format!(
            "/oauth/authorize?{}",
            query(sneaky, "https://victim.example/cb")
        ))
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.text());
    assert!(res.headers.get(header::LOCATION).is_none());

    // An operator can't pre-register a document URL as an ordinary client.
    assert!(cms_core::oauth::store::public_client(DOC, None, &[DOC_REDIRECT.into()]).is_err());
}

#[tokio::test]
async fn a_dynamically_registered_client_works_with_cimd_off() {
    let s = site("oauth_clients_dcr", false, true, OAuthConfig::default()).await;
    let m =
        s.t.get("/.well-known/oauth-authorization-server")
            .await
            .json();
    assert_eq!(m["client_id_metadata_document_supported"], false);
    assert_eq!(
        m["registration_endpoint"],
        format!("{ISSUER}/oauth/register")
    );

    let res = register(&s.t, native_registration()).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    let info = res.json();
    let id = info["client_id"].as_str().unwrap().to_string();
    assert!(info.get("client_secret").is_none(), "public client: {info}");
    assert!(
        info.get("registration_access_token").is_none(),
        "no RFC 7592: {info}"
    );
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'oauth.client_registered' AND target = $1",
    )
    .bind(&id)
    .fetch_one(&s.t.state.pool)
    .await
    .unwrap();
    assert_eq!(audited, 1);

    let tok = sign_in(&s.t, &id, NATIVE_REDIRECT).await;
    assert_ne!(
        tools_status(&s.t, tok["access_token"].as_str().unwrap()).await,
        401
    );

    // With CIMD off, a document URL is just an unknown client.
    let res =
        s.t.get(&format!("/oauth/authorize?{}", query(DOC, DOC_REDIRECT)))
            .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(s.fixtures.fetches.lock().unwrap().is_empty());

    // Bad metadata is refused with RFC 7591's codes.
    let res = register(&s.t, json!({ "redirect_uris": ["not a uri"] })).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(
        res.json()["error"]
            .as_str()
            .unwrap()
            .starts_with("invalid_"),
        "{}",
        res.text()
    );
    let res = register(&s.t, json!({ "redirect_uris": [NATIVE_REDIRECT], "token_endpoint_auth_method": "none", "scope": "admin:everything" })).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.text());
}

#[tokio::test]
async fn registration_is_throttled() {
    let s = site(
        "oauth_clients_throttle",
        false,
        true,
        OAuthConfig::default(),
    )
    .await;
    let mut last = StatusCode::OK;
    for _ in 0..201 {
        last = register(&s.t, native_registration()).await.status;
        if last == StatusCode::TOO_MANY_REQUESTS {
            break;
        }
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    let res = register(&s.t, native_registration()).await;
    assert_eq!(res.json()["error"], "slow_down");
    assert_eq!(res.headers[header::RETRY_AFTER], "900");
}

#[tokio::test]
async fn blocked_clients_are_refused() {
    let s = site(
        "oauth_clients_blocked",
        true,
        true,
        lists(&[], &["blocked.example", "*.evil.example", "claude"]),
    )
    .await;

    // Clients nobody denied still work.
    sign_in(&s.t, DOC, DOC_REDIRECT).await;
    s.fixtures.fetches.lock().unwrap().clear();

    // A denied document client: refused before anything is fetched.
    let blocked = "https://blocked.example/client.json";
    let res =
        s.t.get(&format!(
            "/oauth/authorize?{}",
            query(blocked, "https://blocked.example/cb")
        ))
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.text());
    assert!(res.headers.get(header::LOCATION).is_none());
    assert!(res.text().contains("isn"), "{}", res.text());
    assert!(s.fixtures.fetches.lock().unwrap().is_empty());

    // A registration redirecting to a denied host.
    let mut evil = native_registration();
    evil["redirect_uris"] = json!(["https://app.evil.example/cb"]);
    let res = register(&s.t, evil).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.text());
    assert_eq!(res.json()["error"], "invalid_redirect_uri");

    // A client that exists already (operator-added) and is then denied: its
    // grants stop at authorize, token and /mcp.
    let store = PgStore::new(s.t.state.pool.clone());
    store
        .put_client(
            cms_core::oauth::store::public_client(
                "claude",
                Some("Claude"),
                &["https://client.example/cb".into()],
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let res =
        s.t.get(&format!(
            "/oauth/authorize?{}",
            query("claude", "https://client.example/cb")
        ))
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(res.headers.get(header::LOCATION).is_none());
    let user: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'editor@example.com'")
            .fetch_one(&s.t.state.pool)
            .await
            .unwrap();
    let now = SystemTime::now();
    let secret = "c3".repeat(32);
    let token: IssuedToken = serde_json::from_value(json!({
        "access_token": secret, "client_id": "claude", "subject": user.to_string(),
        "scope": "content:read", "resource": [RESOURCE],
        "issued_at": now, "grant_established_at": now,
        "expires_at": now + Duration::from_secs(600),
    }))
    .unwrap();
    let _ = store.put_token(token).await.unwrap();
    assert_eq!(tools_status(&s.t, &secret).await, 401);
    let res = form(
        &s.t,
        "/oauth/token",
        &[
            ("grant_type", "refresh_token"),
            ("client_id", "claude"),
            ("refresh_token", &"d4".repeat(32)),
        ],
    )
    .await;
    assert_eq!(res.json()["error"], "unauthorized_client", "{}", res.text());
}

#[tokio::test]
async fn an_allow_list_admits_only_matching_self_registered_clients() {
    let s = site(
        "oauth_clients_allow",
        true,
        true,
        lists(&["app.example", "127.0.0.1"], &[]),
    )
    .await;
    sign_in(&s.t, DOC, DOC_REDIRECT).await;
    assert_eq!(
        register(&s.t, native_registration()).await.status,
        StatusCode::CREATED
    );

    let elsewhere = "https://elsewhere.example/client.json";
    s.fixtures.docs.lock().unwrap().insert(
        elsewhere.into(),
        doc(elsewhere, "https://elsewhere.example/cb"),
    );
    let res =
        s.t.get(&format!(
            "/oauth/authorize?{}",
            query(elsewhere, "https://elsewhere.example/cb")
        ))
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.text());
    let mut other = native_registration();
    other["redirect_uris"] = json!(["https://elsewhere.example/cb"]);
    assert_eq!(register(&s.t, other).await.status, StatusCode::BAD_REQUEST);

    // Operator-added clients aren't held to the allow list.
    PgStore::new(s.t.state.pool.clone())
        .put_client(
            cms_core::oauth::store::public_client("ops", None, &["https://ops.internal/cb".into()])
                .unwrap(),
        )
        .await
        .unwrap();
    let res =
        s.t.get(&format!(
            "/oauth/authorize?{}",
            query("ops", "https://ops.internal/cb")
        ))
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.text());
}

#[test]
fn the_site_reads_oauth_settings_from_the_environment() {
    let mut c = Config::default();
    assert!(c.oauth.cimd && c.oauth.dcr);
    c.apply_env(|k| match k {
        "CMS_OAUTH_DCR" => Some("off".into()),
        "CMS_OAUTH_DENY" => Some("bad.example, *.evil.example".into()),
        _ => None,
    });
    assert!(c.oauth.cimd);
    assert!(!c.oauth.dcr);
    assert_eq!(c.oauth.deny, ["bad.example", "*.evil.example"]);
}

/// E13-11 review: a document client nobody holds a grant for is swept a day
/// after it was last stored; one with live tokens stays.
#[tokio::test]
async fn idle_self_registered_clients_are_swept() {
    let s = site("oauth_clients_sweep", true, true, OAuthConfig::default()).await;
    sign_in(&s.t, DOC, DOC_REDIRECT).await;
    let idle = "https://idle.example/client.json";
    let store = PgStore::new(s.t.state.pool.clone());
    let mut client =
        cms_core::oauth::store::public_client("tmp", None, &["https://idle.example/cb".into()])
            .unwrap();
    client.client_id = oauth_as::ClientId::new(idle);
    store.put_client(client).await.unwrap();
    // A dynamic registration nobody signed in with, and an operator's client.
    let res = register(&s.t, native_registration()).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let dcr = res.json()["client_id"].as_str().unwrap().to_string();
    store
        .put_client(
            cms_core::oauth::store::public_client("ops", None, &["https://ops.example/cb".into()])
                .unwrap(),
        )
        .await
        .unwrap();
    // Only the client someone consented to counts as holding grants (and so
    // re-validates outside the shared fetch budget).
    assert!(store.client_has_grants(DOC).await.unwrap());
    assert!(!store.client_has_grants(idle).await.unwrap());
    let age = |days: i32| {
        let pool = s.t.state.pool.clone();
        async move {
            sqlx::query("UPDATE oauth_clients SET created_at = now() - make_interval(days => $1)")
                .bind(days)
                .execute(&pool)
                .await
                .unwrap();
        }
    };
    let left = || {
        let pool = s.t.state.pool.clone();
        async move {
            let mut v: Vec<String> = sqlx::query_scalar("SELECT client_id FROM oauth_clients")
                .fetch_all(&pool)
                .await
                .unwrap();
            v.sort();
            v
        }
    };
    // After a day the unused document client goes; the registration stays a week.
    age(2).await;
    assert_eq!(store.sweep_idle_clients().await.unwrap(), 1);
    let mut want = vec![DOC.to_string(), dcr.clone(), "ops".to_string()];
    want.sort();
    assert_eq!(left().await, want);
    age(cms_core::oauth::store::IDLE_DCR_DAYS + 1).await;
    assert_eq!(store.sweep_idle_clients().await.unwrap(), 1);
    let mut want = vec![DOC.to_string(), "ops".to_string()];
    want.sort();
    assert_eq!(left().await, want);
}

/// E13-15: what Claude's connector docs say a server must offer [S:
/// claude.com/docs/connectors/building/authentication], checked against a
/// client shaped like claude.ai's: CIMD advertised with public clients, a
/// 401 challenge naming the resource metadata, one authorization server, the
/// hosted callback, PKCE, and refresh tokens rotated.
#[tokio::test]
async fn a_claude_ai_shaped_client_gets_what_it_needs() {
    const CLAUDE: &str = "https://claude.ai/oauth/mcp-client-metadata";
    const CALLBACK: &str = "https://claude.ai/api/mcp/auth_callback";
    let s = site("oauth_clients_claude", true, true, OAuthConfig::default()).await;
    s.fixtures
        .docs
        .lock()
        .unwrap()
        .insert(CLAUDE.into(), doc(CLAUDE, CALLBACK));

    // Claude uses CIMD only when both of these are advertised, else DCR.
    let m =
        s.t.get("/.well-known/oauth-authorization-server")
            .await
            .json();
    assert_eq!(m["client_id_metadata_document_supported"], true);
    assert!(
        m["token_endpoint_auth_methods_supported"]
            .as_array()
            .unwrap()
            .contains(&json!("none")),
        "{m}"
    );
    assert!(m["registration_endpoint"].is_string(), "the DCR fallback");
    // Only the first authorization server is used: there is one.
    let prm =
        s.t.get("/.well-known/oauth-protected-resource/mcp")
            .await
            .json();
    assert_eq!(prm["authorization_servers"], json!([ISSUER]));
    // Discovery starts from a 401 that names the metadata.
    let res =
        s.t.send(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    let challenge = res.headers[header::WWW_AUTHENTICATE].to_str().unwrap();
    assert!(
        challenge.contains(&format!(
            "resource_metadata=\"{ISSUER}/.well-known/oauth-protected-resource/mcp\""
        )),
        "{challenge}"
    );

    let tok = sign_in(&s.t, CLAUDE, CALLBACK).await;
    assert_ne!(
        tools_status(&s.t, tok["access_token"].as_str().unwrap()).await,
        401
    );
    // Refresh rotates: the new token works, the old one is spent.
    let old = tok["refresh_token"].as_str().unwrap();
    let refresh = |rt: String| {
        let t = &s.t;
        async move {
            form(
                t,
                "/oauth/token",
                &[
                    ("grant_type", "refresh_token"),
                    ("client_id", CLAUDE),
                    ("refresh_token", &rt),
                ],
            )
            .await
        }
    };
    let res = refresh(old.to_string()).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let new = res.json()["refresh_token"].as_str().unwrap().to_string();
    assert_ne!(new, old);
    assert_eq!(
        refresh(old.to_string()).await.status,
        StatusCode::BAD_REQUEST
    );
}
