//! Anthropic Messages API over raw HTTP (no official Rust SDK). Shapes follow the
//! cURL reference in the `claude-api` skill (2026-10-13): `anthropic-version:
//! 2023-06-01`, streamed SSE (`message_start`, `content_block_start/delta/stop`,
//! `message_delta`, `message_stop`), client tools with `eager_input_streaming`,
//! top-level automatic prompt caching, and server-side refusal fallback.

use futures_util::StreamExt;
use serde_json::{Value, json};

use crate::http::{HttpOptions, send_with_retry};
use crate::sse::SseParser;
use crate::{ApiKey, Block, ChatRequest, ChatResponse, LlmError, Message, Role, StopReason, Usage};

pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
const API_VERSION: &str = "2023-06-01";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

pub struct Anthropic {
    pub model: String,
    pub base_url: String,
    /// `output_config.effort`: low | medium | high | xhigh | max. Opus 5.5
    /// defaults to `medium`, so the agent sets it explicitly.
    pub effort: Option<String>,
    /// Send `fallbacks: "default"` so a refusal routes to a fallback model.
    pub refusal_fallback: bool,
    key: ApiKey,
    http: reqwest::Client,
    opts: HttpOptions,
}

impl Anthropic {
    /// The key is held in memory only; it goes in the `x-api-key` header and nowhere else.
    pub fn new(
        key: ApiKey,
        model: Option<&str>,
        base_url: Option<&str>,
        effort: Option<&str>,
        opts: &HttpOptions,
    ) -> Result<Self, LlmError> {
        let model = model.unwrap_or(DEFAULT_MODEL).to_string();
        let refusal_fallback = matches!(
            model.as_str(),
            "claude-opus-5-5" | "claude-opus-5" | "claude-fable-5-1" | "claude-sonnet-5-5"
        );
        Ok(Self {
            model,
            base_url: base_url.unwrap_or("https://api.anthropic.com").to_string(),
            effort: Some(effort.unwrap_or("high").to_string()),
            refusal_fallback,
            key,
            http: opts.client()?,
            opts: opts.clone(),
        })
    }

    pub fn request_body(&self, req: &ChatRequest) -> Value {
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.input_schema,
                    // Streamed requests with client tools: let large inputs (file bodies) stream.
                    "eager_input_streaming": true,
                })
            })
            .collect();
        let mut body = json!({
            "model": self.model,
            "max_tokens": req.max_tokens,
            "stream": true,
            "system": req.system,
            "messages": req.messages.iter().map(to_wire).collect::<Vec<_>>(),
            "tools": tools,
            // Automatic caching of the stable prefix (tools -> system -> history).
            "cache_control": { "type": "ephemeral" },
        });
        if let Some(e) = &self.effort {
            body["output_config"] = json!({ "effort": e });
        }
        if self.refusal_fallback {
            body["fallbacks"] = json!("default");
        }
        body
    }

    pub async fn complete(
        &self,
        req: &ChatRequest,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<ChatResponse, LlmError> {
        let body = self.request_body(req);
        let url = format!("{}/v1/messages", self.base_url.trim_end_matches('/'));
        let bytes = serde_json::to_vec(&body).map_err(|e| LlmError::Protocol(e.to_string()))?;
        let resp = send_with_retry(&self.opts, Some(&self.key), || {
            let mut b = self
                .http
                .post(&url)
                .header("x-api-key", self.key.expose())
                .header("anthropic-version", API_VERSION)
                .header("content-type", "application/json");
            if self.refusal_fallback {
                b = b.header("anthropic-beta", FALLBACK_BETA);
            }
            b.body(bytes.clone())
        })
        .await?;
        let mut asm = StreamAssembler::default();
        let mut parser = SseParser::default();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| LlmError::Transport(self.key.scrub(&e.to_string())))?;
            for frame in parser.push(&String::from_utf8_lossy(&chunk)) {
                asm.feed(&frame.data, on_text)?;
            }
        }
        asm.finish(&self.model)
    }
}

fn to_wire(m: &Message) -> Value {
    let content: Vec<Value> = m
        .content
        .iter()
        .filter_map(|b| match b {
            Block::Text { text } => Some(json!({ "type": "text", "text": text })),
            Block::ToolUse { id, name, input } => Some(json!({ "type": "tool_use", "id": id, "name": name, "input": input })),
            Block::ToolResult { tool_use_id, content, is_error } => {
                Some(json!({ "type": "tool_result", "tool_use_id": tool_use_id, "content": content, "is_error": is_error }))
            }
            // Thinking blocks go back unchanged (append-only history keeps them valid).
            Block::Opaque { provider, block } if provider == "anthropic" => Some(block.clone()),
            Block::Opaque { .. } => None,
        })
        .collect();
    json!({ "role": match m.role { Role::User => "user", Role::Assistant => "assistant" }, "content": content })
}

/// Rebuilds the final message from SSE events.
#[derive(Default)]
pub struct StreamAssembler {
    model: Option<String>,
    blocks: Vec<Value>,
    partial_json: Vec<String>,
    stop: Option<String>,
    usage: Usage,
    done: bool,
}

impl StreamAssembler {
    pub fn feed(
        &mut self,
        data: &str,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<(), LlmError> {
        let ev: Value = serde_json::from_str(data)
            .map_err(|e| LlmError::Protocol(format!("bad SSE JSON: {e}")))?;
        match ev["type"].as_str().unwrap_or_default() {
            "message_start" => {
                let m = &ev["message"];
                self.model = m["model"].as_str().map(str::to_string);
                let u = &m["usage"];
                self.usage.input_tokens = u["input_tokens"].as_u64().unwrap_or(0);
                self.usage.cache_read_tokens = u["cache_read_input_tokens"].as_u64().unwrap_or(0);
                self.usage.cache_write_tokens =
                    u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                self.usage.output_tokens = u["output_tokens"].as_u64().unwrap_or(0);
            }
            "content_block_start" => {
                let i = ev["index"].as_u64().unwrap_or(0) as usize;
                if self.blocks.len() <= i {
                    self.blocks.resize(i + 1, Value::Null);
                    self.partial_json.resize(i + 1, String::new());
                }
                self.blocks[i] = ev["content_block"].clone();
            }
            "content_block_delta" => {
                let i = ev["index"].as_u64().unwrap_or(0) as usize;
                let d = &ev["delta"];
                let block = self
                    .blocks
                    .get_mut(i)
                    .ok_or_else(|| LlmError::Protocol("delta before start".into()))?;
                match d["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        let t = d["text"].as_str().unwrap_or_default();
                        on_text(t);
                        append(block, "text", t);
                    }
                    "input_json_delta" => self.partial_json[i]
                        .push_str(d["partial_json"].as_str().unwrap_or_default()),
                    "thinking_delta" => append(
                        block,
                        "thinking",
                        d["thinking"].as_str().unwrap_or_default(),
                    ),
                    "signature_delta" => block["signature"] = d["signature"].clone(),
                    _ => {}
                }
            }
            "content_block_stop" => {
                let i = ev["index"].as_u64().unwrap_or(0) as usize;
                if self.blocks.get(i).is_some_and(|b| b["type"] == "tool_use") {
                    let raw = std::mem::take(&mut self.partial_json[i]);
                    // Strict parse; invalid JSON is passed on as a string so the caller can
                    // answer with an error tool_result instead of running the tool.
                    self.blocks[i]["input"] = if raw.trim().is_empty() {
                        json!({})
                    } else {
                        serde_json::from_str(&raw).unwrap_or(Value::String(raw))
                    };
                }
            }
            "message_delta" => {
                if let Some(s) = ev["delta"]["stop_reason"].as_str() {
                    self.stop = Some(s.to_string());
                }
                if let Some(o) = ev["usage"]["output_tokens"].as_u64() {
                    self.usage.output_tokens = o;
                }
            }
            "message_stop" => self.done = true,
            "error" => return Err(LlmError::Protocol(format!("stream error: {}", ev["error"]))),
            _ => {} // ping and future events
        }
        Ok(())
    }

    pub fn finish(self, requested_model: &str) -> Result<ChatResponse, LlmError> {
        if !self.done {
            return Err(LlmError::Protocol(
                "stream ended before message_stop".into(),
            ));
        }
        let content = self
            .blocks
            .into_iter()
            .filter(|b| !b.is_null())
            .map(|b| match b["type"].as_str() {
                Some("text") => Block::Text {
                    text: b["text"].as_str().unwrap_or_default().to_string(),
                },
                Some("tool_use") => Block::ToolUse {
                    id: b["id"].as_str().unwrap_or_default().to_string(),
                    name: b["name"].as_str().unwrap_or_default().to_string(),
                    input: b["input"].clone(),
                },
                _ => Block::Opaque {
                    provider: "anthropic".into(),
                    block: b,
                },
            })
            .collect();
        let stop = match self.stop.as_deref() {
            Some("end_turn") => StopReason::EndTurn,
            Some("tool_use") => StopReason::ToolUse,
            Some("max_tokens") => StopReason::MaxTokens,
            Some("refusal") => StopReason::Refusal,
            Some(other) => StopReason::Other(other.to_string()),
            None => StopReason::Other("none".into()),
        };
        Ok(ChatResponse {
            model: self.model.unwrap_or_else(|| requested_model.to_string()),
            content,
            stop,
            usage: self.usage,
        })
    }
}

fn append(block: &mut Value, key: &str, s: &str) {
    let cur = block[key].as_str().unwrap_or_default().to_string();
    block[key] = Value::String(cur + s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolDef;

    const STREAM: &str = r#"event: message_start
data: {"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-opus-5-5","content":[],"usage":{"input_tokens":120,"cache_read_input_tokens":3000,"cache_creation_input_tokens":0,"output_tokens":1}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig-abc"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Reading the module."}}

event: content_block_stop
data: {"type":"content_block_stop","index":1}

event: content_block_start
data: {"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_1","name":"repo_read","input":{}}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\": \"modu"}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"les/events/src/lib.rs\"}"}}

event: content_block_stop
data: {"type":"content_block_stop","index":2}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":42}}

event: message_stop
data: {"type":"message_stop"}

"#;

    #[test]
    fn assembles_thinking_text_and_tool_use() {
        let mut asm = StreamAssembler::default();
        let mut p = SseParser::default();
        let mut seen = String::new();
        // Feed in awkward chunk sizes to exercise the SSE splitter.
        for chunk in STREAM.as_bytes().chunks(37) {
            for f in p.push(std::str::from_utf8(chunk).unwrap()) {
                asm.feed(&f.data, &mut |t| seen.push_str(t)).unwrap();
            }
        }
        let r = asm.finish("claude-opus-5-5").unwrap();
        assert_eq!(seen, "Reading the module.");
        assert_eq!(r.stop, StopReason::ToolUse);
        assert_eq!(r.usage.output_tokens, 42);
        assert_eq!(r.usage.cache_read_tokens, 3000);
        assert!(
            matches!(&r.content[0], Block::Opaque { block, .. } if block["signature"] == "sig-abc")
        );
        let (id, name, input) = r.tool_uses().next().unwrap();
        assert_eq!((id, name), ("toolu_1", "repo_read"));
        assert_eq!(input["path"], "modules/events/src/lib.rs");
    }

    #[test]
    fn invalid_tool_json_is_surfaced_not_executed() {
        let mut asm = StreamAssembler::default();
        for d in [
            r#"{"type":"message_start","message":{"model":"m","usage":{}}}"#,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t","name":"repo_edit","input":{}}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\": \"a"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":5}}"#,
            r#"{"type":"message_stop"}"#,
        ] {
            asm.feed(d, &mut |_| {}).unwrap();
        }
        let r = asm.finish("m").unwrap();
        assert_eq!(r.stop, StopReason::MaxTokens);
        assert!(r.tool_uses().next().unwrap().2.is_string());
    }

    #[test]
    fn request_body_shape() {
        let p = Anthropic::new(
            ApiKey::new("sk-test-key").unwrap(),
            None,
            None,
            None,
            &HttpOptions::default(),
        )
        .unwrap();
        let req = ChatRequest {
            system: "sys".into(),
            messages: vec![
                Message::user_text("hi"),
                Message {
                    role: Role::Assistant,
                    content: vec![
                        Block::Opaque {
                            provider: "anthropic".into(),
                            block: json!({"type": "thinking", "thinking": "", "signature": "s"}),
                        },
                        Block::ToolUse {
                            id: "t1".into(),
                            name: "repo_read".into(),
                            input: json!({"path": "x"}),
                        },
                    ],
                },
                Message {
                    role: Role::User,
                    content: vec![Block::ToolResult {
                        tool_use_id: "t1".into(),
                        content: "ok".into(),
                        is_error: false,
                    }],
                },
            ],
            tools: vec![ToolDef {
                name: "repo_read".into(),
                description: "d".into(),
                input_schema: json!({"type": "object"}),
            }],
            max_tokens: 64000,
        };
        let b = p.request_body(&req);
        assert_eq!(b["stream"], true);
        assert_eq!(b["fallbacks"], "default");
        assert_eq!(b["output_config"]["effort"], "high");
        assert_eq!(b["tools"][0]["eager_input_streaming"], true);
        assert_eq!(b["messages"][1]["content"][0]["signature"], "s");
        assert_eq!(b["messages"][2]["content"][0]["type"], "tool_result");
        assert!(
            b.get("tool_choice").is_none(),
            "forced tool_choice 400s with thinking"
        );
        assert!(
            !b.to_string().contains("sk-test-key"),
            "the key never goes in the body"
        );
        assert!(
            b.get("thinking").is_none(),
            "Opus 5.5 rejects disabled thinking; leave it adaptive"
        );
    }
}
