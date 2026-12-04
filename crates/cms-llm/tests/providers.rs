//! Contract tests for the HTTP providers against a local mock server that
//! replays recorded SSE streams (E12-01). Nothing here reaches a real provider.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use cms_llm::anthropic::Anthropic;
use cms_llm::openai::OpenAiCompat;
use cms_llm::{
    ApiKey, Block, ChatRequest, HttpOptions, LlmError, Message, Provider, Role, StopReason, ToolDef,
};
use serde_json::{Value, json};

const KEY: &str = "sk-test-0123456789abcdef";

#[derive(Default)]
struct Seen {
    bodies: Vec<Value>,
    raw: Vec<String>,
    headers: Vec<HeaderMap>,
}

/// What the mock answers, in order: (status, extra headers, body).
type Script = Vec<(u16, Vec<(&'static str, String)>, String)>;

#[derive(Clone)]
struct Mock {
    seen: Arc<Mutex<Seen>>,
    script: Arc<Mutex<Script>>,
}

async fn handle(State(m): State<Mock>, headers: HeaderMap, body: Bytes) -> Response {
    let raw = String::from_utf8_lossy(&body).into_owned();
    {
        let mut s = m.seen.lock().unwrap();
        s.bodies
            .push(serde_json::from_str(&raw).unwrap_or(Value::Null));
        s.raw.push(raw);
        s.headers.push(headers);
    }
    let (status, extra, body) = m.script.lock().unwrap().remove(0);
    let mut res = (StatusCode::from_u16(status).unwrap(), body).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        if status == 200 {
            "text/event-stream"
        } else {
            "application/json"
        }
        .parse()
        .unwrap(),
    );
    for (k, v) in extra {
        res.headers_mut().insert(k, v.parse().unwrap());
    }
    res
}

async fn serve(path: &str, script: Script) -> (String, Mock) {
    let mock = Mock {
        seen: Arc::default(),
        script: Arc::new(Mutex::new(script)),
    };
    let app = Router::new()
        .route(path, post(handle))
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), mock)
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn fast() -> HttpOptions {
    HttpOptions {
        base_delay: Duration::from_millis(5),
        ..HttpOptions::default()
    }
}

fn tools() -> Vec<ToolDef> {
    vec![ToolDef {
        name: "repo_read".into(),
        description: "Read a file".into(),
        input_schema: json!({"type": "object", "required": ["path"], "properties": {"path": {"type": "string"}}}),
    }]
}

/// Runs the two-turn tool loop: ask, run the tool, send the result, get text.
async fn round_trip(p: &Provider) -> (cms_llm::ChatResponse, cms_llm::ChatResponse) {
    let mut req = ChatRequest {
        system: "You are the site engineer.".into(),
        messages: vec![Message::user_text("What does the events module do?")],
        tools: tools(),
        max_tokens: 4096,
    };
    let first = p.complete(&req, &mut |_| {}).await.unwrap();
    assert_eq!(first.stop, StopReason::ToolUse);
    let (id, name, input) = first.tool_uses().next().unwrap();
    assert_eq!(name, "repo_read");
    assert_eq!(input["path"], "modules/events/src/lib.rs");
    let id = id.to_string();
    req.messages.push(Message {
        role: Role::Assistant,
        content: first.content.clone(),
    });
    req.messages.push(Message {
        role: Role::User,
        content: vec![Block::ToolResult {
            tool_use_id: id,
            content: "fn rsvp() {}".into(),
            is_error: false,
        }],
    });
    let mut streamed = String::new();
    let second = p
        .complete(&req, &mut |t| streamed.push_str(t))
        .await
        .unwrap();
    assert_eq!(streamed, "The module has one command.");
    (first, second)
}

#[tokio::test]
async fn anthropic_tool_use_round_trip() {
    let (base, mock) = serve(
        "/v1/messages",
        vec![
            (200, vec![], fixture("anthropic-tool-use.sse")),
            (200, vec![], fixture("anthropic-final.sse")),
        ],
    )
    .await;
    let p = Provider::Anthropic(
        Anthropic::new(ApiKey::new(KEY).unwrap(), None, Some(&base), None, &fast()).unwrap(),
    );
    let (first, second) = round_trip(&p).await;
    assert_eq!(first.usage.cache_read_tokens, 3000);
    assert_eq!(second.usage.cache_write_tokens, 50);
    assert_eq!(second.stop, StopReason::EndTurn);

    let seen = mock.seen.lock().unwrap();
    for (h, raw) in seen.headers.iter().zip(&seen.raw) {
        assert_eq!(h["x-api-key"], KEY, "the key goes in the header");
        assert_eq!(h["anthropic-version"], "2023-06-01");
        assert_eq!(h["anthropic-beta"], "server-side-fallback-2026-07-01");
        assert!(!raw.contains(KEY), "the key never goes in the body");
    }
    let b = &seen.bodies[1];
    assert_eq!(b["model"], "claude-opus-5-5");
    assert_eq!(b["stream"], true);
    assert_eq!(b["fallbacks"], "default");
    assert_eq!(b["output_config"]["effort"], "high");
    assert_eq!(b["cache_control"]["type"], "ephemeral");
    assert!(b.get("tool_choice").is_none());
    assert_eq!(b["tools"][0]["name"], "repo_read");
    assert_eq!(b["tools"][0]["eager_input_streaming"], true);
    // The thinking block goes back exactly as received (append-only history).
    assert_eq!(b["messages"][1]["content"][0]["type"], "thinking");
    assert_eq!(b["messages"][1]["content"][0]["signature"], "sig-abc");
    assert_eq!(b["messages"][1]["content"][1]["type"], "tool_use");
    assert_eq!(b["messages"][2]["content"][0]["type"], "tool_result");
    assert_eq!(b["messages"][2]["content"][0]["tool_use_id"], "toolu_1");
}

#[tokio::test]
async fn openai_compatible_tool_use_round_trip() {
    let (base, mock) = serve(
        "/v1/chat/completions",
        vec![
            (200, vec![], fixture("openai-tool-use.sse")),
            (200, vec![], fixture("openai-final.sse")),
        ],
    )
    .await;
    let p = Provider::OpenAi(
        OpenAiCompat::new(
            Some(ApiKey::new(KEY).unwrap()),
            "gpt-6.1-sol",
            &format!("{base}/v1"),
            Some("high".into()),
            &fast(),
        )
        .unwrap(),
    );
    let (first, second) = round_trip(&p).await;
    assert_eq!(first.usage.input_tokens, 200);
    assert_eq!(first.usage.cache_read_tokens, 800);
    assert_eq!(second.usage.output_tokens, 8);

    let seen = mock.seen.lock().unwrap();
    for (h, raw) in seen.headers.iter().zip(&seen.raw) {
        assert_eq!(h["authorization"], format!("Bearer {KEY}"));
        assert!(!raw.contains(KEY));
    }
    let b = &seen.bodies[1];
    assert_eq!(b["stream_options"]["include_usage"], true);
    assert_eq!(b["tools"][0]["function"]["name"], "repo_read");
    assert_eq!(b["messages"][0]["role"], "system");
    assert_eq!(b["messages"][2]["tool_calls"][0]["id"], "call_a");
    assert_eq!(b["messages"][3]["role"], "tool");
    assert_eq!(b["messages"][3]["tool_call_id"], "call_a");
}

#[tokio::test]
async fn rate_limits_and_server_errors_are_retried() {
    let (base, mock) = serve(
        "/v1/messages",
        vec![
            (429, vec![("retry-after", "0".into())], "{}".into()),
            (503, vec![], "{}".into()),
            (200, vec![], fixture("anthropic-final.sse")),
        ],
    )
    .await;
    let p = Anthropic::new(ApiKey::new(KEY).unwrap(), None, Some(&base), None, &fast()).unwrap();
    let req = ChatRequest {
        system: "s".into(),
        messages: vec![Message::user_text("hi")],
        tools: vec![],
        max_tokens: 100,
    };
    let r = p.complete(&req, &mut |_| {}).await.unwrap();
    assert_eq!(r.stop, StopReason::EndTurn);
    assert_eq!(mock.seen.lock().unwrap().bodies.len(), 3);

    // A 400 isn't retried.
    let (base, mock) = serve("/v1/messages", vec![(400, vec![], "{\"error\":1}".into())]).await;
    let p = Anthropic::new(ApiKey::new(KEY).unwrap(), None, Some(&base), None, &fast()).unwrap();
    assert!(matches!(
        p.complete(&req, &mut |_| {}).await,
        Err(LlmError::Http { status: 400, .. })
    ));
    assert_eq!(mock.seen.lock().unwrap().bodies.len(), 1);
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The key never appears in an error or a log line, even when the provider
/// echoes it back.
#[tokio::test]
async fn the_key_is_redacted_from_errors_and_logs() {
    // A global subscriber: a thread-local one can miss events whose callsite
    // interest was cached by another test thread first.
    let logs = Captured::default();
    let writer = logs.clone();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish(),
    )
    .expect("only this test sets the global subscriber");

    let echo = format!("{{\"error\":\"invalid x-api-key {KEY}\"}}");
    let (base, _) = serve(
        "/v1/messages",
        vec![
            (500, vec![], echo.clone()),
            (500, vec![], echo.clone()),
            (500, vec![], echo.clone()),
            (401, vec![], echo),
        ],
    )
    .await;
    let p = Anthropic::new(ApiKey::new(KEY).unwrap(), None, Some(&base), None, &fast()).unwrap();
    let req = ChatRequest {
        system: "s".into(),
        messages: vec![Message::user_text("hi")],
        tools: vec![],
        max_tokens: 100,
    };
    let err = p.complete(&req, &mut |_| {}).await.unwrap_err();
    let shown = format!("{err} {err:?}");
    assert!(
        shown.contains("401") && shown.contains("[redacted]"),
        "{shown}"
    );
    assert!(!shown.contains(KEY), "{shown}");
    tracing::error!(error = %err, "provider call failed");
    let logged = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("retrying"), "{logged}");
    assert!(!logged.contains(KEY), "{logged}");
}
