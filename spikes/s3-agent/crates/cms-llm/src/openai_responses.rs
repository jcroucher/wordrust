//! OpenAI Responses API (`POST {base}/responses`), streamed. Needed because
//! `gpt-6.1-sol` rejects function tools together with `reasoning_effort` on
//! Chat Completions (HTTP 400, observed 2026-10-17).
//!
//! Stateless (`store: false`): reasoning items come back with
//! `encrypted_content` and are replayed verbatim on the next turn as
//! [`Block::Opaque`] with provider `"openai"`, the same way Anthropic thinking
//! blocks are. The final `response.completed` event carries the whole output
//! array, so the response is built from that rather than from deltas; deltas only
//! feed `on_text`.

use futures_util::StreamExt;
use serde_json::{Value, json};

use crate::sse::SseParser;
use crate::{
    Block, ChatRequest, ChatResponse, LlmError, Message, Role, StopReason, Usage, send_with_retry,
};

pub const DEFAULT_MODEL: &str = "gpt-6.1-sol";
const PROVIDER: &str = "openai";

pub struct OpenAiResponses {
    pub model: String,
    pub base_url: String,
    /// `reasoning.effort`: none | low | medium | high | xhigh.
    pub reasoning_effort: Option<String>,
    key: String,
    http: reqwest::Client,
}

impl OpenAiResponses {
    /// Reads `OPENAI_API_KEY` (required). `OPENAI_BASE_URL` overrides the endpoint.
    pub fn from_env(model: Option<&str>) -> Result<Self, LlmError> {
        let key =
            std::env::var("OPENAI_API_KEY").map_err(|_| LlmError::MissingKey("OPENAI_API_KEY"))?;
        Ok(Self {
            model: model.unwrap_or(DEFAULT_MODEL).to_string(),
            base_url: std::env::var("OPENAI_BASE_URL")
                .unwrap_or_else(|_| "https://api.openai.com/v1".into()),
            reasoning_effort: Some("high".into()),
            key,
            http: reqwest::Client::new(),
        })
    }

    pub fn request_body(&self, req: &ChatRequest) -> Value {
        let input: Vec<Value> = req.messages.iter().flat_map(to_wire).collect();
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| json!({ "type": "function", "name": t.name, "description": t.description, "parameters": t.input_schema, "strict": false }))
            .collect();
        let mut body = json!({
            "model": self.model,
            "instructions": req.system,
            "input": input,
            "tools": tools,
            "stream": true,
            "store": false,
            "include": ["reasoning.encrypted_content"],
            "max_output_tokens": req.max_tokens,
        });
        if let Some(e) = &self.reasoning_effort {
            body["reasoning"] = json!({ "effort": e });
        }
        body
    }

    pub async fn complete(
        &self,
        req: &ChatRequest,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<ChatResponse, LlmError> {
        let body = self.request_body(req);
        let url = format!("{}/responses", self.base_url.trim_end_matches('/'));
        let resp = send_with_retry(|| {
            self.http
                .post(&url)
                .header("content-type", "application/json")
                .bearer_auth(&self.key)
                .json(&body)
        })
        .await?;
        let mut asm = EventAssembler::default();
        let mut parser = SseParser::default();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| LlmError::Transport(e.to_string()))?;
            for frame in parser.push(&String::from_utf8_lossy(&chunk)) {
                if frame.data != "[DONE]" {
                    asm.feed(&frame.data, on_text)?;
                }
            }
        }
        asm.finish(&self.model)
    }
}

/// Neutral messages become Responses input items: assistant text is a message,
/// tool calls and results are `function_call` / `function_call_output` items,
/// and our own reasoning items go back unchanged. Other providers' opaque blocks
/// are dropped.
fn to_wire(m: &Message) -> Vec<Value> {
    let mut out = Vec::new();
    let mut text = String::new();
    let flush = |text: &mut String, out: &mut Vec<Value>, role: &str| {
        if !text.is_empty() {
            out.push(json!({ "role": role, "content": std::mem::take(text) }));
        }
    };
    let role = match m.role {
        Role::User => "user",
        Role::Assistant => "assistant",
    };
    for b in &m.content {
        match b {
            Block::Text { text: t } => text.push_str(t),
            Block::ToolUse { id, name, input } => {
                flush(&mut text, &mut out, role);
                out.push(json!({ "type": "function_call", "call_id": id, "name": name, "arguments": input.to_string() }));
            }
            Block::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                flush(&mut text, &mut out, role);
                let output = if *is_error {
                    format!("ERROR: {content}")
                } else {
                    content.clone()
                };
                out.push(json!({ "type": "function_call_output", "call_id": tool_use_id, "output": output }));
            }
            Block::Opaque { provider, block } if provider == PROVIDER => {
                flush(&mut text, &mut out, role);
                out.push(block.clone());
            }
            Block::Opaque { .. } => {}
        }
    }
    flush(&mut text, &mut out, role);
    out
}

#[derive(Default)]
pub struct EventAssembler {
    /// The `response` object from the terminal event.
    response: Option<Value>,
}

impl EventAssembler {
    pub fn feed(
        &mut self,
        data: &str,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<(), LlmError> {
        let e: Value = serde_json::from_str(data)
            .map_err(|e| LlmError::Protocol(format!("bad event JSON: {e}")))?;
        match e["type"].as_str().unwrap_or("") {
            "response.output_text.delta" => {
                if let Some(t) = e["delta"].as_str() {
                    on_text(t);
                }
            }
            "response.completed" | "response.incomplete" => {
                self.response = Some(e["response"].clone());
            }
            "response.failed" => {
                return Err(LlmError::Protocol(format!(
                    "response failed: {}",
                    e["response"]["error"]
                )));
            }
            "error" => return Err(LlmError::Protocol(format!("stream error: {e}"))),
            _ => {}
        }
        Ok(())
    }

    pub fn finish(self, requested_model: &str) -> Result<ChatResponse, LlmError> {
        let r = self
            .response
            .ok_or_else(|| LlmError::Protocol("stream ended without response.completed".into()))?;
        let mut content = Vec::new();
        let mut refused = false;
        for item in r["output"].as_array().into_iter().flatten() {
            match item["type"].as_str().unwrap_or("") {
                "message" => {
                    let mut text = String::new();
                    for part in item["content"].as_array().into_iter().flatten() {
                        match part["type"].as_str() {
                            Some("output_text") => {
                                text.push_str(part["text"].as_str().unwrap_or(""))
                            }
                            Some("refusal") => {
                                refused = true;
                                text.push_str(part["refusal"].as_str().unwrap_or(""));
                            }
                            _ => {}
                        }
                    }
                    if !text.is_empty() {
                        content.push(Block::Text { text });
                    }
                }
                "function_call" => {
                    let args = item["arguments"].as_str().unwrap_or("");
                    let input = if args.trim().is_empty() {
                        json!({})
                    } else {
                        serde_json::from_str(args).unwrap_or(Value::String(args.into()))
                    };
                    content.push(Block::ToolUse {
                        id: item["call_id"].as_str().unwrap_or("").to_string(),
                        name: item["name"].as_str().unwrap_or("").to_string(),
                        input,
                    });
                }
                "reasoning" => content.push(Block::Opaque {
                    provider: PROVIDER.into(),
                    block: item.clone(),
                }),
                _ => {}
            }
        }
        let has_calls = content.iter().any(|b| matches!(b, Block::ToolUse { .. }));
        let stop = match (
            r["status"].as_str(),
            r["incomplete_details"]["reason"].as_str(),
        ) {
            _ if refused => StopReason::Refusal,
            (Some("completed"), _) if has_calls => StopReason::ToolUse,
            (Some("completed"), _) => StopReason::EndTurn,
            (_, Some("max_output_tokens")) => StopReason::MaxTokens,
            (_, Some("content_filter")) => StopReason::Refusal,
            (s, reason) => {
                StopReason::Other(format!("{}:{}", s.unwrap_or("?"), reason.unwrap_or("?")))
            }
        };
        let u = &r["usage"];
        let cached = u["input_tokens_details"]["cached_tokens"]
            .as_u64()
            .unwrap_or(0);
        let usage = Usage {
            input_tokens: u["input_tokens"]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(cached),
            output_tokens: u["output_tokens"].as_u64().unwrap_or(0),
            cache_read_tokens: cached,
            cache_write_tokens: 0,
        };
        Ok(ChatResponse {
            model: r["model"].as_str().unwrap_or(requested_model).to_string(),
            content,
            stop,
            usage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completed(output: Value, status: &str, extra: Value) -> String {
        let mut r = json!({
            "model": "gpt-6.1-sol-2026-09-01",
            "status": status,
            "output": output,
            "usage": { "input_tokens": 1000, "output_tokens": 50, "input_tokens_details": { "cached_tokens": 800 } },
        });
        for (k, v) in extra.as_object().into_iter().flatten() {
            r[k] = v.clone();
        }
        let kind = if status == "completed" {
            "response.completed"
        } else {
            "response.incomplete"
        };
        json!({ "type": kind, "response": r }).to_string()
    }

    #[test]
    fn builds_response_from_completed_event_and_streams_text() {
        let mut a = EventAssembler::default();
        let mut seen = String::new();
        a.feed(
            r#"{"type":"response.output_text.delta","delta":"Let me "}"#,
            &mut |t| seen.push_str(t),
        )
        .unwrap();
        a.feed(
            r#"{"type":"response.output_text.delta","delta":"look."}"#,
            &mut |t| seen.push_str(t),
        )
        .unwrap();
        let reasoning = json!({ "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "enc-abc" });
        let ev = completed(
            json!([
                reasoning,
                { "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "Let me look." }] },
                { "type": "function_call", "id": "fc_1", "call_id": "call_a", "name": "repo_read", "arguments": "{\"path\":\"x\"}" },
                { "type": "function_call", "id": "fc_2", "call_id": "call_b", "name": "repo_search", "arguments": "{\"pattern\":\"rsvp\"}" },
            ]),
            "completed",
            json!({}),
        );
        a.feed(&ev, &mut |_| {}).unwrap();
        let r = a.finish("gpt-6.1-sol").unwrap();
        assert_eq!(seen, "Let me look.");
        assert_eq!(r.stop, StopReason::ToolUse);
        assert_eq!(
            r.content[0],
            Block::Opaque {
                provider: "openai".into(),
                block: reasoning
            }
        );
        let calls: Vec<_> = r.tool_uses().collect();
        assert_eq!((calls[0].0, calls[0].1), ("call_a", "repo_read"));
        assert_eq!(calls[0].2["path"], "x");
        assert_eq!(calls[1].2["pattern"], "rsvp");
        assert_eq!(
            r.usage,
            Usage {
                input_tokens: 200,
                output_tokens: 50,
                cache_read_tokens: 800,
                cache_write_tokens: 0
            }
        );
    }

    #[test]
    fn incomplete_max_tokens_and_failures() {
        let mut a = EventAssembler::default();
        a.feed(
            &completed(
                json!([]),
                "incomplete",
                json!({ "incomplete_details": { "reason": "max_output_tokens" } }),
            ),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(a.finish("m").unwrap().stop, StopReason::MaxTokens);

        let mut a = EventAssembler::default();
        let err = a.feed(
            r#"{"type":"response.failed","response":{"error":{"code":"server_error"}}}"#,
            &mut |_| {},
        );
        assert!(matches!(err, Err(LlmError::Protocol(m)) if m.contains("server_error")));

        assert!(EventAssembler::default().finish("m").is_err());
    }

    #[test]
    fn request_replays_own_reasoning_and_maps_tool_turns() {
        let p = OpenAiResponses {
            model: "gpt-6.1-sol".into(),
            base_url: "http://x".into(),
            reasoning_effort: Some("high".into()),
            key: "k".into(),
            http: reqwest::Client::new(),
        };
        let reasoning =
            json!({ "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "enc" });
        let req = ChatRequest {
            system: "sys".into(),
            messages: vec![
                Message::user_text("task"),
                Message {
                    role: Role::Assistant,
                    content: vec![
                        Block::Opaque {
                            provider: "anthropic".into(),
                            block: json!({ "type": "thinking" }),
                        },
                        Block::Opaque {
                            provider: "openai".into(),
                            block: reasoning.clone(),
                        },
                        Block::Text {
                            text: "Building.".into(),
                        },
                        Block::ToolUse {
                            id: "c1".into(),
                            name: "build_run".into(),
                            input: json!({ "module": "events" }),
                        },
                    ],
                },
                Message {
                    role: Role::User,
                    content: vec![Block::ToolResult {
                        tool_use_id: "c1".into(),
                        content: "boom".into(),
                        is_error: true,
                    }],
                },
            ],
            tools: vec![crate::ToolDef {
                name: "build_run".into(),
                description: "d".into(),
                input_schema: json!({ "type": "object" }),
            }],
            max_tokens: 1000,
        };
        let b = p.request_body(&req);
        assert_eq!(b["instructions"], "sys");
        assert_eq!(b["reasoning"]["effort"], "high");
        assert_eq!(b["store"], false);
        assert_eq!(b["tools"][0]["name"], "build_run");
        let input = b["input"].as_array().unwrap();
        assert_eq!(input[0], json!({ "role": "user", "content": "task" }));
        assert_eq!(input[1], reasoning);
        assert_eq!(
            input[2],
            json!({ "role": "assistant", "content": "Building." })
        );
        assert_eq!(input[3]["type"], "function_call");
        assert_eq!(input[3]["arguments"], "{\"module\":\"events\"}");
        assert_eq!(
            input[4],
            json!({ "type": "function_call_output", "call_id": "c1", "output": "ERROR: boom" })
        );
        assert_eq!(input.len(), 5);
    }
}
