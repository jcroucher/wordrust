//! E13-09: the authorization server's endpoints and `/mcp` as its resource
//! server. The whole code flow over HTTP (authorize → consent → token →
//! `/mcp`), plain PKCE refused, a token for another resource refused by
//! `/mcp`, the metadata documents, revocation and denial.

mod common;

use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::auth::Role;
use cms_core::oauth::store::PgStore;
use cms_core::server;
use common::*;
use oauth_as::{Client, ClientAuth, ClientId, GrantType, IssuedToken, ScopeSet, Storage};
use rmcp::service::{ClientLifecycleMode, ClientServiceExt};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Value, json};

const ISSUER: &str = "http://test.local";
const RESOURCE: &str = "http://test.local/mcp";
const REDIRECT: &str = "https://client.example/callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

struct Site {
    t: TestApp,
    mcp: String,
}

async fn site(name: &str) -> Site {
    let t = setup(name).await;
    PgStore::new(t.state.pool.clone())
        .put_client(Client {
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
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mcp = format!("http://{}/mcp", listener.local_addr().unwrap());
    let app = server::app(t.state.clone());
    tokio::spawn(async move {
        let _ = server::serve(listener, app).await;
    });
    Site { t, mcp }
}

fn query(extra: &[(&str, &str)]) -> String {
    let challenge = oauth_as::pkce::code_challenge_s256(VERIFIER);
    let mut q = vec![
        ("response_type", "code"),
        ("client_id", "claude"),
        ("redirect_uri", REDIRECT),
        ("scope", "content:read content:write"),
        ("state", "xyz"),
        ("code_challenge_method", "S256"),
        ("code_challenge", challenge.as_str()),
        ("resource", RESOURCE),
    ];
    for (k, v) in extra {
        q.retain(|(key, _)| key != k);
        q.push((k, v));
    }
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(q)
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

async fn tools_list(s: &Site, token: &str) -> reqwest::Response {
    reqwest::Client::new()
        .post(&s.mcp)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("Mcp-Method", "tools/list")
        .bearer_auth(token)
        .body(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }).to_string(),
        )
        .send()
        .await
        .unwrap()
}

/// The tool names `token` sees, through the rmcp client.
async fn tool_names(s: &Site, token: &str) -> Vec<String> {
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(s.mcp.clone()).auth_header(token.to_string()),
    );
    let c =
        ().serve_with_lifecycle(transport, ClientLifecycleMode::Initialize)
            .await
            .expect("client connects");
    let names = c
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    c.cancel().await.unwrap();
    names
}

/// Logs in as an editor and runs the flow up to the token response.
async fn tokens(s: &Site, granted: &[&str]) -> Value {
    s.t.user("editor@example.com", Role::Editor).await;
    let session = s.t.login("editor@example.com").await;
    let q = query(&[]);

    let res = s.t.get(&format!("/oauth/authorize?{q}")).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.text());
    assert_eq!(res.location(), format!("/admin/oauth/consent?{q}"));

    let res =
        s.t.call(
            Method::GET,
            &format!("/api/v1/oauth/consent?{q}"),
            Some(&session),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let c = &res.json()["consent"];
    assert_eq!(c["client_id"], "claude");
    assert_eq!(c["client_name"], "Claude");
    assert_eq!(c["scopes"], json!(["content:read", "content:write"]));
    assert_eq!(c["resource"], json!([RESOURCE]));

    let res =
        s.t.call(
            Method::POST,
            "/api/v1/oauth/consent",
            Some(&session),
            Some(json!({ "query": q, "scopes": granted })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let location = res.json()["redirect"].as_str().unwrap().to_string();
    assert!(location.starts_with(REDIRECT), "{location}");
    assert_eq!(param(&location, "state").as_deref(), Some("xyz"));
    assert_eq!(param(&location, "iss").as_deref(), Some(ISSUER));
    let code = param(&location, "code").unwrap();

    let res = form(
        &s.t,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", "claude"),
            ("code", &code),
            ("redirect_uri", REDIRECT),
            ("code_verifier", VERIFIER),
            ("resource", RESOURCE),
        ],
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    res.json()
}

#[tokio::test]
async fn the_code_flow_reaches_mcp_with_the_granted_scopes_only() {
    let s = site("oauth_http_flow").await;
    let body = tokens(&s, &["content:read"]).await;
    assert_eq!(body["scope"], "content:read");
    let access = body["access_token"].as_str().unwrap();

    let names = tool_names(&s, access).await;
    assert!(!names.is_empty());
    assert!(
        names
            .iter()
            .all(|n| n.ends_with("_list") || n.ends_with("_get")),
        "a content:read grant sees only reads: {names:?}"
    );

    // Refresh rotates; revoking the access token ends it at /mcp.
    let res = form(
        &s.t,
        "/oauth/token",
        &[
            ("grant_type", "refresh_token"),
            ("client_id", "claude"),
            ("refresh_token", body["refresh_token"].as_str().unwrap()),
        ],
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let next = res.json()["access_token"].as_str().unwrap().to_string();
    assert!(!tool_names(&s, &next).await.is_empty());
    let res = form(
        &s.t,
        "/oauth/revoke",
        &[("client_id", "claude"), ("token", &next)],
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(tools_list(&s, &next).await.status(), 401);

    // Consent was audited.
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'oauth.consent' AND target = 'claude'",
    )
    .fetch_one(&s.t.state.pool)
    .await
    .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn plain_pkce_and_untrusted_redirects_are_refused() {
    let s = site("oauth_http_refusals").await;

    // Plain PKCE goes back to the client as invalid_request, with iss.
    let res =
        s.t.get(&format!(
            "/oauth/authorize?{}",
            query(&[
                ("code_challenge_method", "plain"),
                ("code_challenge", VERIFIER)
            ])
        ))
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let location = res.location();
    assert!(location.starts_with(REDIRECT), "{location}");
    assert_eq!(param(location, "error").as_deref(), Some("invalid_request"));
    assert_eq!(param(location, "iss").as_deref(), Some(ISSUER));
    // So does a request with no challenge at all.
    let q = query(&[]).replace("code_challenge=", "x=");
    let res = s.t.get(&format!("/oauth/authorize?{q}")).await;
    assert_eq!(
        param(res.location(), "error").as_deref(),
        Some("invalid_request")
    );

    // An unregistered redirect URI is never followed.
    let res =
        s.t.get(&format!(
            "/oauth/authorize?{}",
            query(&[("redirect_uri", "https://evil.example/<cb>")])
        ))
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(!res.headers.contains_key(header::LOCATION));
    assert!(
        !res.text().contains("<cb>"),
        "the page escapes what it echoes"
    );

    // The consent API needs a staff session.
    let res =
        s.t.call(
            Method::GET,
            &format!("/api/v1/oauth/consent?{}", query(&[])),
            None,
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    s.t.user("member@example.com", Role::Subscriber).await;
    let member = s.t.login("member@example.com").await;
    let res =
        s.t.call(
            Method::POST,
            "/api/v1/oauth/consent",
            Some(&member),
            Some(json!({ "query": query(&[]), "scopes": ["content:read"] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // A scope the client didn't ask for can't be granted.
    s.t.user("editor@example.com", Role::Editor).await;
    let editor = s.t.login("editor@example.com").await;
    let res =
        s.t.call(
            Method::POST,
            "/api/v1/oauth/consent",
            Some(&editor),
            Some(json!({ "query": query(&[]), "scopes": ["content:publish"] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.text());

    // Denial sends access_denied back, with iss.
    let res =
        s.t.call(
            Method::POST,
            "/api/v1/oauth/deny",
            Some(&editor),
            Some(json!({ "query": query(&[]) })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let location = res.json()["redirect"].as_str().unwrap().to_string();
    assert_eq!(param(&location, "error").as_deref(), Some("access_denied"));
    assert_eq!(param(&location, "iss").as_deref(), Some(ISSUER));

    // Garbage and hash-shaped references never reach the store as tokens.
    for bad in ["nope", &format!("sha256:{}", "0".repeat(64))] {
        assert_eq!(tools_list(&s, bad).await.status(), 401);
        let res = form(
            &s.t,
            "/oauth/token",
            &[
                ("grant_type", "refresh_token"),
                ("client_id", "claude"),
                ("refresh_token", bad),
            ],
        )
        .await;
        assert_eq!(res.json()["error"], "invalid_grant");
    }
}

#[tokio::test]
async fn mcp_refuses_a_token_for_another_resource() {
    let s = site("oauth_http_audience").await;
    let user = s.t.user("editor@example.com", Role::Editor).await;
    let now = SystemTime::now();
    let token = |secret: &str, resource: &str| -> IssuedToken {
        serde_json::from_value(json!({
            "access_token": secret, "client_id": "claude", "subject": user.to_string(),
            "scope": "content:read", "resource": [resource],
            "issued_at": now, "grant_established_at": now,
            "expires_at": now + Duration::from_secs(600),
        }))
        .unwrap()
    };
    let store = PgStore::new(s.t.state.pool.clone());
    let ours = "a1".repeat(32);
    let theirs = "b2".repeat(32);
    let _ = store.put_token(token(&ours, RESOURCE)).await.unwrap();
    let _ = store
        .put_token(token(&theirs, "https://other.example/mcp"))
        .await
        .unwrap();

    assert!(!tool_names(&s, &ours).await.is_empty());
    let res = tools_list(&s, &theirs).await;
    assert_eq!(res.status(), 401);
    let challenge = res.headers()["www-authenticate"]
        .to_str()
        .unwrap()
        .to_string();
    assert!(challenge.contains("error=\"invalid_token\""), "{challenge}");

    // A deactivated user's token stops working.
    sqlx::query("UPDATE users SET status = 'deactivated' WHERE id = $1")
        .bind(user)
        .execute(&s.t.state.pool)
        .await
        .unwrap();
    assert_eq!(tools_list(&s, &ours).await.status(), 401);
}

#[tokio::test]
async fn the_metadata_documents_name_the_real_authorization_server() {
    let s = site("oauth_http_metadata").await;
    let prm =
        s.t.get("/.well-known/oauth-protected-resource/mcp")
            .await
            .json();
    assert_eq!(prm["resource"], RESOURCE);
    assert_eq!(prm["authorization_servers"], json!([ISSUER]));

    // RFC 8414 §3: the issuer's metadata is at its well-known path, and its
    // `issuer` is exactly the identifier the resource named.
    let res = s.t.get("/.well-known/oauth-authorization-server").await;
    assert_eq!(res.status, StatusCode::OK);
    let m = res.json();
    assert_eq!(m["issuer"], ISSUER);
    assert_eq!(
        m["authorization_endpoint"],
        format!("{ISSUER}/oauth/authorize")
    );
    assert_eq!(m["token_endpoint"], format!("{ISSUER}/oauth/token"));
    assert_eq!(m["revocation_endpoint"], format!("{ISSUER}/oauth/revoke"));
    assert_eq!(m["response_types_supported"], json!(["code"]));
    assert_eq!(m["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(
        m["grant_types_supported"],
        json!(["authorization_code", "refresh_token"])
    );
    assert_eq!(m["authorization_response_iss_parameter_supported"], true);
    assert_eq!(m["scopes_supported"], prm["scopes_supported"]);
    assert!(m.get("device_authorization_endpoint").is_none());
}

/// E13-08 M1/M2: a refresh chain has an absolute end, and deactivating the
/// user ends every grant they hold (refresh included), with a barrier for
/// anything in flight.
#[tokio::test]
async fn grants_end_with_the_user_and_refresh_chains_have_an_end() {
    let s = site("oauth_http_lifecycle").await;
    let tok = tokens(&s, &["content:read"]).await;
    let pool = &s.t.state.pool;
    let editor: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'editor@example.com'")
            .fetch_one(pool)
            .await
            .unwrap();

    let expires: Option<i64> =
        sqlx::query_scalar("SELECT expires_ns FROM oauth_refresh_tokens WHERE subject = $1")
            .bind(editor.to_string())
            .fetch_one(pool)
            .await
            .unwrap();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    let chain = cms_core::oauth::embedded::REFRESH_CHAIN.as_nanos() as i64;
    let expires = expires.expect("the chain has an absolute expiry");
    assert!((expires - now - chain).abs() < 60_000_000_000, "{expires}");

    let admin = s.t.user("admin@example.com", Role::Admin).await;
    cms_core::users::deactivate(pool, admin, editor)
        .await
        .unwrap();
    for table in ["oauth_access_tokens", "oauth_refresh_tokens", "oauth_codes"] {
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) FROM {table} WHERE subject = $1"
        )))
        .bind(editor.to_string())
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    let barriers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oauth_barriers WHERE kind = 'consent' AND scope = 'claude' AND subject = $1",
    )
    .bind(editor.to_string())
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(barriers, 1);

    let res = form(
        &s.t,
        "/oauth/token",
        &[
            ("grant_type", "refresh_token"),
            ("client_id", "claude"),
            ("refresh_token", tok["refresh_token"].as_str().unwrap()),
        ],
    )
    .await;
    assert_eq!(res.json()["error"], "invalid_grant", "{}", res.text());
    assert_eq!(
        tools_list(&s, tok["access_token"].as_str().unwrap())
            .await
            .status(),
        401
    );
}

/// E13-08 L1/L2: revocation authenticates the client before answering, even
/// for a value that can't be a token; a plaintext client secret isn't stored.
#[tokio::test]
async fn revocation_authenticates_first_and_client_secrets_stay_hashed() {
    let s = site("oauth_http_revoke_auth").await;
    let res = form(
        &s.t,
        "/oauth/revoke",
        &[("client_id", "nobody"), ("token", "garbage")],
    )
    .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.text());
    assert_eq!(res.json()["error"], "invalid_client");
    let res = form(
        &s.t,
        "/oauth/revoke",
        &[("client_id", "claude"), ("token", "garbage")],
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    let mut client =
        cms_core::oauth::store::public_client("confidential", None, &[REDIRECT.into()]).unwrap();
    client.auth = ClientAuth::ConfidentialSecret {
        secret: "plaintext".into(),
    };
    let err = PgStore::new(s.t.state.pool.clone())
        .put_client(client)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("hash"), "{err}");
}

/// E13-08 M3: the admin, and so the consent screen, can't be framed.
#[tokio::test]
async fn the_admin_refuses_to_be_framed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("index.html"),
        "<!doctype html><title>admin</title>",
    )
    .unwrap();
    let path = dir.path().to_path_buf();
    let t = setup_with_config("oauth_http_framing", move |c| c.admin_dir = path).await;
    for uri in ["/admin/", "/admin/oauth/consent?client_id=x"] {
        let res = t.get(uri).await;
        assert_eq!(res.status, StatusCode::OK, "{uri}");
        assert_eq!(res.headers[header::X_FRAME_OPTIONS], "DENY", "{uri}");
        assert_eq!(
            res.headers[header::CONTENT_SECURITY_POLICY],
            "frame-ancestors 'none'",
            "{uri}"
        );
    }
}

/// E13-12 over OAuth: the consent screen offers a user only the scopes their
/// role can use and refuses the rest, and an admin who grants the editor
/// scopes hands the client an editor's tools.
#[tokio::test]
async fn consent_offers_only_what_the_role_can_use_and_grants_intersect() {
    let s = site("oauth_http_matrix").await;
    // Sorted, as the consent screen lists them.
    let mut all: Vec<&str> = cms_core::mcp::tokens::Scope::ALL
        .iter()
        .map(|x| x.as_str())
        .collect();
    all.sort();
    PgStore::new(s.t.state.pool.clone())
        .put_client(Client {
            client_id: ClientId::new("wide"),
            auth: ClientAuth::Public,
            grant_types: vec![GrantType::AuthorizationCode],
            redirect_uris: vec![REDIRECT.into()],
            allowed_scopes: ScopeSet::parse(&all.join(" ")).unwrap(),
            default_scopes: ScopeSet::parse("content:read").unwrap(),
            name: None,
            registration: None,
        })
        .await
        .unwrap();
    let q = query(&[("client_id", "wide"), ("scope", &all.join(" "))]);
    let admin_only = ["modules:admin", "diagnostics:read", "changes:create"];
    let editor_scopes: Vec<&str> = all
        .iter()
        .copied()
        .filter(|x| !admin_only.contains(x))
        .collect();

    // The editor is shown, and may grant, the editor scopes only.
    s.t.user("editor@example.com", Role::Editor).await;
    let editor = s.t.login("editor@example.com").await;
    let res =
        s.t.call(
            Method::GET,
            &format!("/api/v1/oauth/consent?{q}"),
            Some(&editor),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["consent"]["scopes"], json!(editor_scopes));
    let res =
        s.t.call(
            Method::POST,
            "/api/v1/oauth/consent",
            Some(&editor),
            Some(json!({ "query": q, "scopes": ["content:read", "diagnostics:read"] })),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );

    // The admin is shown everything; what they grant is what the client gets.
    s.t.user("admin@example.com", Role::Admin).await;
    let admin = s.t.login("admin@example.com").await;
    let res =
        s.t.call(
            Method::GET,
            &format!("/api/v1/oauth/consent?{q}"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.json()["consent"]["scopes"], json!(all));
    for (granted, allowed) in [(&editor_scopes, false), (&all, true)] {
        let res =
            s.t.call(
                Method::POST,
                "/api/v1/oauth/consent",
                Some(&admin),
                Some(json!({ "query": q, "scopes": granted })),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        let code = param(res.json()["redirect"].as_str().unwrap(), "code").unwrap();
        let res = form(
            &s.t,
            "/oauth/token",
            &[
                ("grant_type", "authorization_code"),
                ("client_id", "wide"),
                ("code", &code),
                ("redirect_uri", REDIRECT),
                ("code_verifier", VERIFIER),
                ("resource", RESOURCE),
            ],
        )
        .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        let access = res.json()["access_token"].as_str().unwrap().to_string();
        let names = tool_names(&s, &access).await;
        assert!(names.contains(&"core_article_list".to_string()));
        for tool in ["email_deliveries", "cr_create"] {
            assert_eq!(names.contains(&tool.to_string()), allowed, "{tool}");
            let res = reqwest::Client::new()
                .post(&s.mcp)
                .header("Accept", "application/json, text/event-stream")
                .header("Content-Type", "application/json")
                .header("Mcp-Method", "tools/call")
                .header("Mcp-Name", tool)
                .bearer_auth(&access)
                .body(
                    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                            "params": { "name": tool, "arguments": {} } })
                    .to_string(),
                )
                .send()
                .await
                .unwrap();
            assert_eq!(res.status() == 403, !allowed, "{tool}");
        }
    }
}

/// Runs authorize → consent → token for `session` with `client`, granting
/// `granted`. Returns the token response.
async fn grant(s: &Site, session: &Session, client: &str, granted: &[&str]) -> Value {
    let q = query(&[("client_id", client)]);
    let res =
        s.t.call(
            Method::POST,
            "/api/v1/oauth/consent",
            Some(session),
            Some(json!({ "query": q, "scopes": granted })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let code = param(res.json()["redirect"].as_str().unwrap(), "code").unwrap();
    let res = form(
        &s.t,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", client),
            ("code", &code),
            ("redirect_uri", REDIRECT),
            ("code_verifier", VERIFIER),
            ("resource", RESOURCE),
        ],
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    res.json()
}

/// Whether `/mcp` let `token` through auth and the rate limits (a bare
/// `tools/list` is then answered by the protocol layer).
async fn admitted(s: &Site, token: &str) -> bool {
    !matches!(tools_list(s, token).await.status().as_u16(), 401 | 429)
}

async fn refresh(s: &Site, client: &str, token: &str) -> Res {
    form(
        &s.t,
        "/oauth/token",
        &[
            ("grant_type", "refresh_token"),
            ("client_id", client),
            ("refresh_token", token),
        ],
    )
    .await
}

async fn add_client(s: &Site, id: &str, name: &str) {
    PgStore::new(s.t.state.pool.clone())
        .put_client(Client {
            client_id: ClientId::new(id),
            auth: ClientAuth::Public,
            grant_types: vec![GrantType::AuthorizationCode, GrantType::RefreshToken],
            redirect_uris: vec![REDIRECT.into()],
            allowed_scopes: ScopeSet::parse("content:read content:write").unwrap(),
            default_scopes: ScopeSet::parse("content:read").unwrap(),
            name: Some(name.into()),
            registration: None,
        })
        .await
        .unwrap();
}

/// E13-14: presenting a spent refresh token (over HTTP, on the Postgres
/// store) revokes the whole family, including the access token its rotation
/// issued.
#[tokio::test]
async fn a_reused_refresh_token_revokes_its_family() {
    let s = site("oauth_http_reuse").await;
    let first = tokens(&s, &["content:read"]).await;
    let spent = first["refresh_token"].as_str().unwrap();
    let res = refresh(&s, "claude", spent).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let rotated = res.json();
    let access = rotated["access_token"].as_str().unwrap();
    assert!(admitted(&s, access).await);

    let res = refresh(&s, "claude", spent).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.text());
    assert_eq!(res.json()["error"], "invalid_grant");
    assert_eq!(tools_list(&s, access).await.status(), 401);
    let res = refresh(&s, "claude", rotated["refresh_token"].as_str().unwrap()).await;
    assert_eq!(res.json()["error"], "invalid_grant");
}

/// E13-14: `/mcp` limits requests per token and per OAuth client; over the
/// limit is 429 with `Retry-After`. `/oauth/token` limits each address.
#[tokio::test]
async fn requests_over_the_limits_get_429_with_retry_after() {
    use cms_core::auth::rate::RateLimits;

    let s = site("oauth_http_rates").await;
    let editor_token = tokens(&s, &["content:read"]).await;
    s.t.user("author@example.com", Role::Author).await;
    let author = s.t.login("author@example.com").await;
    let author_token = grant(&s, &author, "claude", &["content:read"]).await;
    let (a, b) = (
        editor_token["access_token"].as_str().unwrap(),
        author_token["access_token"].as_str().unwrap(),
    );
    let retry_after = |res: &reqwest::Response| -> u64 {
        res.headers()["retry-after"]
            .to_str()
            .unwrap()
            .parse()
            .unwrap()
    };

    // Per grant: the editor's third request is refused, the author's isn't.
    s.t.state.rate_limiter.set_limits(RateLimits {
        mcp_token: Some(2),
        mcp_client: None,
        oauth_token: None,
    });
    for _ in 0..2 {
        assert!(admitted(&s, a).await);
    }
    let res = tools_list(&s, a).await;
    assert_eq!(res.status(), 429);
    assert!((1..=60).contains(&retry_after(&res)));
    assert_eq!(
        res.json::<Value>().await.unwrap()["error"]["code"],
        "rate_limited"
    );
    assert!(admitted(&s, b).await);

    // Per client: the two users of one app share its limit.
    s.t.state.rate_limiter.set_limits(RateLimits {
        mcp_token: None,
        mcp_client: Some(4),
        oauth_token: None,
    });
    // Nothing counted while it was off: two requests each fill it.
    for t in [a, b, a, b] {
        assert!(admitted(&s, t).await);
    }
    let res = tools_list(&s, b).await;
    assert_eq!(res.status(), 429, "the client's limit is shared");
    assert!((1..=60).contains(&retry_after(&res)));

    // The token endpoint, per address (needs a real connection).
    s.t.state.rate_limiter.set_limits(RateLimits {
        mcp_token: None,
        mcp_client: None,
        oauth_token: Some(2),
    });
    let token_url = s.mcp.replace("/mcp", "/oauth/token");
    let post = |client: &str| {
        reqwest::Client::new()
            .post(&token_url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(
                url::form_urlencoded::Serializer::new(String::new())
                    .extend_pairs([
                        ("grant_type", "refresh_token"),
                        ("client_id", client),
                        ("refresh_token", &"0".repeat(64)),
                    ])
                    .finish(),
            )
            .send()
    };
    for _ in 0..2 {
        assert_eq!(post("claude").await.unwrap().status(), 400);
    }
    let res = post("claude").await.unwrap();
    assert_eq!(res.status(), 429);
    assert!((1..=60).contains(&retry_after(&res)));
    assert_eq!(res.headers()["cache-control"], "no-store");
    assert_eq!(res.json::<Value>().await.unwrap()["error"], "slow_down");
    // The limit is the address's: made-up client IDs don't get round it.
    for client in ["other", "made-up-1", "made-up-2"] {
        assert_eq!(post(client).await.unwrap().status(), 429);
    }
}

/// E13-14: a user sees the apps they connected and can disconnect one: its
/// tokens stop at the next request, other apps keep working, and signing in
/// again asks again. Audited.
#[tokio::test]
async fn connected_apps_are_listed_and_can_be_disconnected() {
    let s = site("oauth_http_apps").await;
    add_client(&s, "cursor", "Cursor").await;
    let claude = tokens(&s, &["content:read", "content:write"]).await;
    let session = s.t.login("editor@example.com").await;
    let cursor = grant(&s, &session, "cursor", &["content:read"]).await;

    let res =
        s.t.call(Method::GET, "/api/v1/oauth/grants", Some(&session), None)
            .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let items = res.json()["items"].clone();
    let apps: Vec<(&str, Option<&str>, Value)> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            (
                g["client_id"].as_str().unwrap(),
                g["client_name"].as_str(),
                g["scopes"].clone(),
            )
        })
        .collect();
    assert_eq!(
        apps,
        [
            (
                "claude",
                Some("Claude"),
                json!(["content:read", "content:write"])
            ),
            ("cursor", Some("Cursor"), json!(["content:read"])),
        ]
    );
    assert!(items[0]["since"].is_string());

    // Another user sees none of this.
    s.t.user("author@example.com", Role::Author).await;
    let author = s.t.login("author@example.com").await;
    let res =
        s.t.call(Method::GET, "/api/v1/oauth/grants", Some(&author), None)
            .await;
    assert_eq!(res.json()["items"], json!([]));
    // Disconnecting "claude" as the author touches nothing of the editor's.
    let res =
        s.t.call(
            Method::POST,
            "/api/v1/oauth/grants/revoke",
            Some(&author),
            Some(json!({ "client_id": "claude" })),
        )
        .await;
    assert_eq!(res.json()["revoked"], 0);
    assert!(admitted(&s, claude["access_token"].as_str().unwrap()).await);

    let res =
        s.t.call(
            Method::POST,
            "/api/v1/oauth/grants/revoke",
            Some(&session),
            Some(json!({ "client_id": "claude" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(res.json()["revoked"].as_u64().unwrap() >= 2);
    assert!(!admitted(&s, claude["access_token"].as_str().unwrap()).await);
    let res = refresh(&s, "claude", claude["refresh_token"].as_str().unwrap()).await;
    assert_eq!(res.json()["error"], "invalid_grant");
    assert!(admitted(&s, cursor["access_token"].as_str().unwrap()).await);
    let res =
        s.t.call(Method::GET, "/api/v1/oauth/grants", Some(&session), None)
            .await;
    assert_eq!(res.json()["items"][0]["client_id"], "cursor");
    assert_eq!(res.json()["items"].as_array().unwrap().len(), 1);

    // Signing in again works (and asks again: it's a new consent).
    let again = grant(&s, &session, "claude", &["content:read"]).await;
    assert!(admitted(&s, again["access_token"].as_str().unwrap()).await);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'oauth.grant_revoked' AND target = 'claude'",
    )
    .fetch_one(&s.t.state.pool)
    .await
    .unwrap();
    assert_eq!(n, 2);
}
