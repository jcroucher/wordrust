//! OpenAI-compatible Chat Completions (`POST {base}/chat/completions`), streamed.
//! Shapes follow the openai-python types (`ChatCompletionChunk`,
//! `ChoiceDeltaToolCall{index,id,function{name,arguments}}`) and the model pages on
//! developers.openai.com (2026-10-13). Works with OpenAI, Ollama (`/v1`) and vLLM.

use futures_util::StreamExt;
use serde_json::{Value, json};

use crate::http::{HttpOptions, send_with_retry};
use crate::sse::SseParser;
use crate::{ApiKey, Block, ChatRequest, ChatResponse, LlmError, Message, Role, StopReason, Usage};

pub const DEFAULT_MODEL: &str = "gpt-6.1-sol";

pub struct OpenAiCompat {
    pub model: String,
    pub base_url: String,
    /// `reasoning_effort`; `None` for servers that don't support it (Ollama).
    pub reasoning_effort: Option<String>,
    key: Option<ApiKey>,
    http: reqwest::Client,
    opts: HttpOptions,
}

impl OpenAiCompat {
    /// OpenAI (`https://api.openai.com/v1`, key required) or a local server
    /// (Ollama `http://localhost:11434/v1`, vLLM, LM Studio; key optional).
    pub fn new(
        key: Option<ApiKey>,
        model: &str,
        base_url: &str,
        reasoning_effort: Option<String>,
        opts: &HttpOptions,
    ) -> Result<Self, LlmError> {
        Ok(Self {
            model: model.to_string(),
            base_url: base_url.to_string(),
            reasoning_effort,
            key,
            http: opts.client()?,
            opts: opts.clone(),
        })
    }

    pub fn request_body(&self, req: &ChatRequest) -> Value {
        let mut messages = vec![json!({ "role": "system", "content": req.system })];
        for m in &req.messages {
            messages.extend(to_wire(m));
        }
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| json!({ "type": "function", "function": { "name": t.name, "description": t.description, "parameters": t.input_schema } }))
            .collect();
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "tools": tools,
            "stream": true,
            "stream_options": { "include_usage": true },
            "max_completion_tokens": req.max_tokens,
        });
        if let Some(e) = &self.reasoning_effort {
            body["reasoning_effort"] = json!(e);
        }
        body
    }

    pub async fn complete(
        &self,
        req: &ChatRequest,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<ChatResponse, LlmError> {
        let body = self.request_body(req);
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let bytes = serde_json::to_vec(&body).map_err(|e| LlmError::Protocol(e.to_string()))?;
        let resp = send_with_retry(&self.opts, self.key.as_ref(), || {
            let b = self
                .http
                .post(&url)
                .header("content-type", "application/json")
                .body(bytes.clone());
            match &self.key {
                Some(k) => b.bearer_auth(k.expose()),
                None => b,
            }
        })
        .await?;
        let mut asm = ChunkAssembler::default();
        let mut parser = SseParser::default();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| {
                LlmError::Transport(match &self.key {
                    Some(k) => k.scrub(&e.to_string()),
                    None => e.to_string(),
                })
            })?;
            for frame in parser.push(&String::from_utf8_lossy(&chunk)) {
                if frame.data == "[DONE]" {
                    asm.done = true;
                } else {
                    asm.feed(&frame.data, on_text)?;
                }
            }
        }
        asm.finish(&self.model)
    }
}

/// One neutral message can become several wire messages: tool results are
/// separate `role: "tool"` messages in Chat Completions.
fn to_wire(m: &Message) -> Vec<Value> {
    match m.role {
        Role::Assistant => {
            let text: String = m
                .content
                .iter()
                .filter_map(|b| {
                    if let Block::Text { text } = b {
                        Some(text.as_str())
                    } else {
                        None
                    }
                })
                .collect();
            let calls: Vec<Value> = m
                .content
                .iter()
                .filter_map(|b| match b {
                    Block::ToolUse { id, name, input } => Some(json!({
                        "id": id, "type": "function",
                        "function": { "name": name, "arguments": input.to_string() }
                    })),
                    _ => None,
                })
                .collect();
            let mut msg = json!({ "role": "assistant", "content": if text.is_empty() { Value::Null } else { json!(text) } });
            if !calls.is_empty() {
                msg["tool_calls"] = json!(calls);
            }
            vec![msg]
        }
        Role::User => {
            let mut out = Vec::new();
            let mut text = String::new();
            for b in &m.content {
                match b {
                    Block::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    } => {
                        let content = if *is_error {
                            format!("ERROR: {content}")
                        } else {
                            content.clone()
                        };
                        out.push(json!({ "role": "tool", "tool_call_id": tool_use_id, "content": content }));
                    }
                    Block::Text { text: t } => text.push_str(t),
                    _ => {}
                }
            }
            if !text.is_empty() {
                out.push(json!({ "role": "user", "content": text }));
            }
            out
        }
    }
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
pub struct ChunkAssembler {
    model: Option<String>,
    text: String,
    calls: Vec<PartialCall>,
    finish: Option<String>,
    usage: Usage,
    pub done: bool,
}

impl ChunkAssembler {
    pub fn feed(
        &mut self,
        data: &str,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<(), LlmError> {
        let c: Value = serde_json::from_str(data)
            .map_err(|e| LlmError::Protocol(format!("bad chunk JSON: {e}")))?;
        if let Some(err) = c.get("error") {
            return Err(LlmError::Protocol(format!("stream error: {err}")));
        }
        if let Some(m) = c["model"].as_str() {
            self.model = Some(m.to_string());
        }
        if let Some(u) = c.get("usage").filter(|u| !u.is_null()) {
            let cached = u["prompt_tokens_details"]["cached_tokens"]
                .as_u64()
                .unwrap_or(0);
            self.usage.input_tokens = u["prompt_tokens"]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(cached);
            self.usage.cache_read_tokens = cached;
            self.usage.output_tokens = u["completion_tokens"].as_u64().unwrap_or(0);
        }
        for choice in c["choices"].as_array().into_iter().flatten() {
            let d = &choice["delta"];
            if let Some(t) = d["content"].as_str() {
                on_text(t);
                self.text.push_str(t);
            }
            for tc in d["tool_calls"].as_array().into_iter().flatten() {
                let i = tc["index"].as_u64().unwrap_or(0) as usize;
                if self.calls.len() <= i {
                    self.calls.resize_with(i + 1, PartialCall::default);
                }
                let p = &mut self.calls[i];
                if let Some(id) = tc["id"].as_str() {
                    p.id = id.to_string();
                }
                if let Some(n) = tc["function"]["name"].as_str() {
                    p.name.push_str(n);
                }
                if let Some(a) = tc["function"]["arguments"].as_str() {
                    p.arguments.push_str(a);
                }
            }
            if let Some(f) = choice["finish_reason"].as_str() {
                self.finish = Some(f.to_string());
            }
        }
        Ok(())
    }

    pub fn finish(self, requested_model: &str) -> Result<ChatResponse, LlmError> {
        if !self.done && self.finish.is_none() {
            return Err(LlmError::Protocol(
                "stream ended without finish_reason".into(),
            ));
        }
        let mut content = Vec::new();
        if !self.text.is_empty() {
            content.push(Block::Text { text: self.text });
        }
        for c in self.calls {
            let input = if c.arguments.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&c.arguments).unwrap_or(Value::String(c.arguments))
            };
            content.push(Block::ToolUse {
                id: c.id,
                name: c.name,
                input,
            });
        }
        let stop = match self.finish.as_deref() {
            Some("stop") => StopReason::EndTurn,
            Some("tool_calls") => StopReason::ToolUse,
            Some("length") => StopReason::MaxTokens,
            Some("content_filter") => StopReason::Refusal,
            Some(o) => StopReason::Other(o.into()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembles_parallel_tool_call_fragments_and_usage() {
        let mut a = ChunkAssembler::default();
        for d in [
            r#"{"model":"gpt-6.1-sol","choices":[{"index":0,"delta":{"role":"assistant","content":"Let me look."}}],"usage":null}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_a","type":"function","function":{"name":"repo_read","arguments":"{\"pa"}}]}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":1,"id":"call_b","type":"function","function":{"name":"repo_search","arguments":"{\"pattern\":\"rsvp\"}"}}]}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"x\"}"}}]}}]}"#,
            r#"{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":50,"prompt_tokens_details":{"cached_tokens":800}}}"#,
        ] {
            a.feed(d, &mut |_| {}).unwrap();
        }
        a.done = true;
        let r = a.finish("gpt-6.1-sol").unwrap();
        assert_eq!(r.stop, StopReason::ToolUse);
        let calls: Vec<_> = r.tool_uses().collect();
        assert_eq!(calls[0].1, "repo_read");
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
    fn tool_results_become_tool_messages_and_opaque_blocks_are_dropped() {
        let p = OpenAiCompat::new(
            None,
            "qwen3-coder",
            "http://localhost:11434/v1",
            None,
            &HttpOptions::default(),
        )
        .unwrap();
        let req = ChatRequest {
            system: "s".into(),
            messages: vec![
                Message {
                    role: Role::Assistant,
                    content: vec![
                        Block::Opaque {
                            provider: "anthropic".into(),
                            block: json!({"type": "thinking"}),
                        },
                        Block::ToolUse {
                            id: "c1".into(),
                            name: "build_run".into(),
                            input: json!({"module": "events"}),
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
            tools: vec![],
            max_tokens: 1000,
        };
        let b = p.request_body(&req);
        assert_eq!(
            b["messages"][1]["tool_calls"][0]["function"]["arguments"],
            "{\"module\":\"events\"}"
        );
        assert_eq!(b["messages"][2]["role"], "tool");
        assert_eq!(b["messages"][2]["content"], "ERROR: boom");
        assert!(b.get("reasoning_effort").is_none());
    }
}
