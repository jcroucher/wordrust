//! E13-06: a compatibility smoke against a running site, for the per-release
//! client checklist ([`docs/ops/mcp.md` §6](../../../docs/ops/mcp.md)). It
//! speaks MCP the way a client does, in both protocol lifecycles, with a
//! real token, and leaves nothing behind but a trashed draft.
//!
//! ```sh
//! WR_MCP_URL=https://site.example/mcp WR_MCP_TOKEN=wrpat_… \
//!   cargo test -p cms-core --test mcp_smoke -- --ignored --nocapture
//! ```
//!
//! The token needs `content:read` and `content:write`. Ignored by default:
//! it needs a site. The same steps run on every `cargo test` against an
//! in-process site, so the script itself stays working.

mod common;

use cms_core::auth::Role;
use cms_core::mcp::tokens::{self, NewToken, Scope};
use cms_core::server;
use rmcp::model::{CallToolRequestParams, ProtocolVersion};
use rmcp::service::{ClientLifecycleMode, ClientServiceExt, RoleClient, RunningService};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Value, json};

/// Words no tool name may contain (deploys, approvals and users are never
/// reachable over MCP).
const NEVER: &[&str] = &["deploy", "approve", "release", "rollback", "user", "token"];

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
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
        .expect("the client connects (check the URL's host matches CMS_BASE_URL, and the token)")
}

async fn call(c: &RunningService<RoleClient, ()>, name: &str, args: Value) -> Value {
    let r = c
        .call_tool(
            CallToolRequestParams::new(name.to_string())
                .with_arguments(args.as_object().unwrap().clone()),
        )
        .await
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_ne!(r.is_error, Some(true), "{name}: {r:?}");
    r.structured_content.unwrap_or(Value::Null)
}

#[tokio::test]
#[ignore = "needs a running site: set WR_MCP_URL and WR_MCP_TOKEN"]
async fn a_client_connects_lists_reads_and_writes_a_draft() {
    smoke(&env("WR_MCP_URL"), &env("WR_MCP_TOKEN")).await;
}

/// The smoke itself, against the in-process site on a real port.
#[tokio::test]
async fn the_smoke_passes_against_a_local_site() {
    let t = common::setup("mcp_smoke").await;
    let editor = t.user("editor@example.com", Role::Editor).await;
    let token = tokens::create(
        &t.state.pool,
        editor,
        Role::Editor,
        NewToken {
            name: "smoke",
            role: None,
            scopes: vec![Scope::ContentRead, Scope::ContentWrite],
            days: Some(1),
        },
    )
    .await
    .unwrap()
    .token;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let app = server::app(t.state.clone());
    tokio::spawn(async move {
        let _ = server::serve(listener, app).await;
    });
    smoke(&url, &token).await;
    let trashed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM obj_core_article WHERE title LIKE 'MCP smoke %' AND status = 'trash'",
    )
    .fetch_one(&t.state.pool)
    .await
    .unwrap();
    assert_eq!(trashed, 2);
}

/// The perf harness's P4 MCP request (`scripts/perf/mcp_query_20.json`, with
/// `run.sh`'s headers) is a valid call returning 20 rows, so the scenario
/// times real work, not refusals.
#[tokio::test]
async fn the_perf_harness_mcp_call_returns_20_rows() {
    let t = common::setup("mcp_perf_call").await;
    cms_core::perf::seed(
        &t.state,
        &cms_core::perf::SeedConfig {
            articles: 30,
            pages: 1,
            users: 4,
            categories: 2,
            tags: 2,
        },
    )
    .await
    .unwrap();
    let editor: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'perf-1@example.com'")
            .fetch_one(&t.state.pool)
            .await
            .unwrap();
    let token = tokens::create(
        &t.state.pool,
        editor,
        Role::Editor,
        NewToken {
            name: "perf",
            role: None,
            scopes: vec![Scope::ContentRead],
            days: Some(1),
        },
    )
    .await
    .unwrap()
    .token;
    let body = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/perf/mcp_query_20.json"
    ))
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let app = server::app(t.state.clone());
    tokio::spawn(async move {
        let _ = server::serve(listener, app).await;
    });
    let res = reqwest::Client::new()
        .post(url)
        .bearer_auth(&token)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("MCP-Protocol-Version", "2026-07-28")
        .header("Mcp-Method", "tools/call")
        .header("Mcp-Name", "core_article_list")
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let text = res.text().await.unwrap();
    // JSON, or one SSE event carrying it.
    let json = text
        .lines()
        .find_map(|l| l.strip_prefix("data:"))
        .unwrap_or(&text)
        .trim();
    let msg: Value = serde_json::from_str(json).unwrap();
    let items = &msg["result"]["structuredContent"]["items"];
    assert_eq!(items.as_array().map(Vec::len), Some(20), "{msg}");
}

async fn smoke(url: &str, token: &str) {
    let modes = [
        ("2025-11-25", ClientLifecycleMode::Initialize),
        (
            "2026-07-28",
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            },
        ),
    ];
    for (label, mode) in modes {
        let c = connect(url, token, mode).await;
        let names: Vec<String> = c
            .list_all_tools()
            .await
            .expect("tools/list")
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        assert!(
            names.iter().any(|n| n == "core_article_list"),
            "{label}: no core_article_list (does the token have content:read?): {names:?}"
        );
        for n in &names {
            assert!(
                !n.split('_').any(|seg| NEVER.contains(&seg)),
                "{label}: {n} should never be a tool"
            );
        }
        call(&c, "core_article_list", json!({ "limit": 1 })).await;
        let title = format!("MCP smoke {label}");
        let post = call(&c, "core_article_create", json!({ "title": title })).await;
        let id = post["id"].clone();
        assert_eq!(
            call(&c, "core_article_get", json!({ "id": id })).await["title"],
            title
        );
        // A draft: trashing it needs no confirmation.
        call(&c, "core_article_trash", json!({ "id": id })).await;
        println!(
            "{label}: ok ({} tools; draft {id} created and trashed)",
            names.len()
        );
        c.cancel().await.unwrap();
    }
}
