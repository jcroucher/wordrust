//! E00-13 acceptance tests with the rmcp client, for both protocol lifecycles:
//! 2025-11-25 (`initialize` handshake) and 2026-07-28 (`server/discover`, stateless).

use rmcp::model::{CallToolRequestParams, ProtocolVersion, ReadResourceRequestParams};
use rmcp::service::{ClientLifecycleMode, ClientServiceExt, RoleClient, RunningService};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use s5_mcp::*;
use serde_json::json;

struct Server {
    url: String,
    origin: String,
    editor: String,
    reader: String,
    tokens: TokenStore,
}

async fn spawn() -> Server {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let tokens = TokenStore::default();
    let editor = tokens.mint("editor", &[SCOPE_READ, SCOPE_WRITE]);
    let reader = tokens.mint("reader", &[SCOPE_READ]);
    let state = AppState {
        tokens: tokens.clone(),
        resource: format!("{origin}/mcp"),
        origin: origin.clone(),
    };
    tokio::spawn(async move {
        axum::serve(
            listener,
            app(state, vec!["127.0.0.1".into(), "localhost".into()]),
        )
        .await
        .unwrap();
    });
    Server {
        url: format!("{origin}/mcp"),
        origin,
        editor,
        reader,
        tokens,
    }
}

fn modes() -> Vec<(&'static str, ClientLifecycleMode)> {
    vec![
        ("2025-11-25 initialize", ClientLifecycleMode::Initialize),
        (
            "2026-07-28 discover",
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            },
        ),
    ]
}

async fn connect(
    url: &str,
    token: &str,
    mode: ClientLifecycleMode,
) -> RunningService<RoleClient, ()> {
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(url.to_string())
            .auth_header(token.to_string()),
    );
    ().serve_with_lifecycle(transport, mode)
        .await
        .expect("client connects")
}

fn args(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    v.as_object().unwrap().clone()
}

#[tokio::test]
async fn editor_lists_and_calls_both_tools_and_reads_resource_in_both_versions() {
    let s = spawn().await;
    for (label, mode) in modes() {
        let client = connect(&s.url, &s.editor, mode).await;
        let negotiated = client.peer_info().map(|i| i.protocol_version.to_string());
        println!("{label}: negotiated {negotiated:?}");

        let names: Vec<String> = client
            .list_all_tools()
            .await
            .unwrap()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        assert_eq!(names, ["content.search", "content.publish"], "{label}");

        let tools = client.list_all_tools().await.unwrap();
        let publish = tools.iter().find(|t| t.name == "content.publish").unwrap();
        let ann = publish.annotations.as_ref().unwrap();
        assert_eq!(
            (ann.read_only_hint, ann.destructive_hint),
            (Some(false), Some(true)),
            "{label}"
        );

        let r = client
            .call_tool(
                CallToolRequestParams::new("content.search")
                    .with_arguments(args(json!({"q": "rust"}))),
            )
            .await
            .unwrap();
        assert_ne!(r.is_error, Some(true), "{label}: {r:?}");
        let r = client
            .call_tool(
                CallToolRequestParams::new("content.publish")
                    .with_arguments(args(json!({"id": "post-1"}))),
            )
            .await
            .unwrap();
        assert_ne!(r.is_error, Some(true), "{label}: {r:?}");

        let res = client
            .read_resource(ReadResourceRequestParams::new("wordrust://site/info"))
            .await
            .unwrap();
        assert_eq!(res.contents.len(), 1, "{label}");
        client.cancel().await.unwrap();
    }
}

#[tokio::test]
async fn reader_token_sees_only_read_tools_and_cannot_publish() {
    let s = spawn().await;
    for (label, mode) in modes() {
        let client = connect(&s.url, &s.reader, mode).await;
        let names: Vec<String> = client
            .list_all_tools()
            .await
            .unwrap()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        assert_eq!(names, ["content.search"], "{label}");

        let outcome = client
            .call_tool(
                CallToolRequestParams::new("content.publish")
                    .with_arguments(args(json!({"id": "post-1"}))),
            )
            .await;
        match &outcome {
            Ok(r) => assert_eq!(r.is_error, Some(true), "{label}: publish must fail: {r:?}"),
            Err(e) => println!("{label}: publish refused at transport level: {e}"),
        }
        println!(
            "{label}: reader publish outcome -> {}",
            if outcome.is_ok() {
                "tool error (handler check)"
            } else {
                "HTTP error (middleware 403)"
            }
        );
        let _ = client.cancel().await;
    }
}

#[tokio::test]
async fn missing_and_invalid_tokens_get_401_with_resource_metadata_challenge() {
    let s = spawn().await;
    let http = reqwest::Client::new();
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
    for token in [None, Some("wrpat_not-a-real-token")] {
        let mut req = http
            .post(&s.url)
            .header("Accept", "application/json, text/event-stream")
            .json(&body);
        if let Some(t) = token {
            req = req.bearer_auth(t);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), 401);
        let challenge = resp.headers()["www-authenticate"]
            .to_str()
            .unwrap()
            .to_string();
        println!(
            "401 ({}): WWW-Authenticate: {challenge}",
            if token.is_some() {
                "invalid"
            } else {
                "missing"
            }
        );
        assert!(challenge.starts_with("Bearer "));
        assert!(challenge.contains(&format!(
            "resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\"",
            s.origin
        )));
    }

    // Revoked tokens stop working immediately.
    let tmp = s.tokens.mint("tmp", &[SCOPE_READ]);
    s.tokens.revoke(&tmp);
    let resp = http
        .post(&s.url)
        .bearer_auth(&tmp)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);
}

#[tokio::test]
async fn reader_calling_publish_with_standard_headers_gets_403_insufficient_scope() {
    let s = spawn().await;
    let resp = reqwest::Client::new()
        .post(&s.url)
        .bearer_auth(&s.reader)
        .header("Accept", "application/json, text/event-stream")
        .header("Mcp-Method", "tools/call")
        .header("Mcp-Name", "content.publish")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "content.publish", "arguments": {"id": "x"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 403);
    let challenge = resp.headers()["www-authenticate"].to_str().unwrap();
    assert!(
        challenge.contains("error=\"insufficient_scope\"")
            && challenge.contains("scope=\"content:write\""),
        "{challenge}"
    );
}

#[tokio::test]
async fn protected_resource_metadata_is_served_at_both_well_known_paths() {
    let s = spawn().await;
    for path in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
    ] {
        let doc: serde_json::Value = reqwest::get(format!("{}{path}", s.origin))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(doc["resource"], s.url);
        assert!(
            doc["authorization_servers"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        );
        assert_eq!(
            doc["scopes_supported"],
            json!(["content:read", "content:write"])
        );
    }
}

#[test]
fn tokens_are_stored_only_as_sha256_digests() {
    let store = TokenStore::default();
    let token = store.mint("x", &[SCOPE_READ]);
    assert!(token.starts_with(TOKEN_PREFIX) && token.len() == TOKEN_PREFIX.len() + 64);
    let keys = store.stored_keys();
    assert_eq!(keys.len(), 1);
    assert!(!keys[0].contains(&token[TOKEN_PREFIX.len()..]));
}
