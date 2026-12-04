//! `cms-llm`: one provider-neutral conversation model, three providers.
//!
//! - [`anthropic::Anthropic`]: Messages API (`POST /v1/messages`), streamed.
//! - [`openai_responses::OpenAiResponses`]: OpenAI Responses API (`POST /v1/responses`),
//!   streamed; used for OpenAI because reasoning models refuse tools on Chat Completions.
//! - [`openai::OpenAiCompat`]: Chat Completions (`POST /v1/chat/completions`),
//!   streamed; for Ollama and vLLM via `base_url`.
//! - [`replay::Replay`]: plays back recorded responses (tests, recorded-LLM e2e).
//!
//! API keys come only from environment variables and are never logged or stored.

pub mod anthropic;
pub mod openai;
pub mod openai_responses;
pub mod replay;
pub mod sse;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

/// Provider-neutral content block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        content: String,
        is_error: bool,
    },
    /// A provider-specific block that must be sent back unchanged on the next turn
    /// (Anthropic `thinking` blocks with their signature). Other providers drop it.
    Opaque {
        provider: String,
        block: Value,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<Block>,
}

impl Message {
    pub fn user_text(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: vec![Block::Text { text: text.into() }],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatRequest {
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDef>,
    pub max_tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Refusal,
    Other(String),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

impl Usage {
    pub fn add(&mut self, o: &Usage) {
        self.input_tokens += o.input_tokens;
        self.output_tokens += o.output_tokens;
        self.cache_read_tokens += o.cache_read_tokens;
        self.cache_write_tokens += o.cache_write_tokens;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatResponse {
    pub model: String,
    pub content: Vec<Block>,
    pub stop: StopReason,
    pub usage: Usage,
}

impl ChatResponse {
    pub fn tool_uses(&self) -> impl Iterator<Item = (&str, &str, &Value)> {
        self.content.iter().filter_map(|b| match b {
            Block::ToolUse { id, name, input } => Some((id.as_str(), name.as_str(), input)),
            _ => None,
        })
    }
}

#[derive(Debug)]
pub enum LlmError {
    MissingKey(&'static str),
    Http { status: u16, body: String },
    Transport(String),
    Protocol(String),
    Exhausted,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LlmError::MissingKey(v) => write!(f, "environment variable {v} is not set"),
            LlmError::Http { status, body } => write!(f, "HTTP {status}: {body}"),
            LlmError::Transport(e) => write!(f, "transport: {e}"),
            LlmError::Protocol(e) => write!(f, "protocol: {e}"),
            LlmError::Exhausted => write!(f, "replay has no more recorded responses"),
        }
    }
}

impl std::error::Error for LlmError {}

/// USD per million tokens, for the cost meter.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

impl Price {
    pub fn cost(&self, u: &Usage) -> f64 {
        (u.input_tokens as f64 * self.input
            + u.output_tokens as f64 * self.output
            + u.cache_read_tokens as f64 * self.cache_read
            + u.cache_write_tokens as f64 * self.cache_write)
            / 1e6
    }
}

/// Prices captured 2026-10-13 from Anthropic's model table (claude-api skill, cached 2026-09-25)
/// and OpenAI's model pages. Cache-write rates are the 5-minute cache (1.25× input) [I for OpenAI: no write fee].
pub fn price_for(model: &str) -> Option<Price> {
    Some(match model {
        "claude-opus-5-5" => Price {
            input: 4.0,
            output: 20.0,
            cache_read: 0.20,
            cache_write: 5.0,
        },
        "claude-sonnet-5-5" => Price {
            input: 2.0,
            output: 10.0,
            cache_read: 0.20,
            cache_write: 2.5,
        },
        "claude-haiku-4-5" => Price {
            input: 1.0,
            output: 5.0,
            cache_read: 0.10,
            cache_write: 1.25,
        },
        "gpt-6.1-sol" => Price {
            input: 2.0,
            output: 10.0,
            cache_read: 0.10,
            cache_write: 0.0,
        },
        "gpt-6-astra" => Price {
            input: 10.0,
            output: 50.0,
            cache_read: 1.0,
            cache_write: 0.0,
        },
        "gpt-6-luna" => Price {
            input: 0.10,
            output: 0.50,
            cache_read: 0.01,
            cache_write: 0.0,
        },
        _ => return None,
    })
}

/// The providers this crate ships. An enum rather than a trait object keeps the
/// async methods simple.
pub enum Provider {
    Anthropic(anthropic::Anthropic),
    OpenAi(openai_responses::OpenAiResponses),
    OpenAiCompat(openai::OpenAiCompat),
    Replay(replay::Replay),
}

impl Provider {
    pub fn name(&self) -> &'static str {
        match self {
            Provider::Anthropic(_) => "anthropic",
            Provider::OpenAi(_) => "openai",
            Provider::OpenAiCompat(_) => "openai-compatible",
            Provider::Replay(_) => "replay",
        }
    }

    pub fn model(&self) -> String {
        match self {
            Provider::Anthropic(p) => p.model.clone(),
            Provider::OpenAi(p) => p.model.clone(),
            Provider::OpenAiCompat(p) => p.model.clone(),
            Provider::Replay(p) => p.model(),
        }
    }

    /// Sends one turn. Streams under the hood; `on_text` sees text as it arrives.
    pub async fn complete(
        &self,
        req: &ChatRequest,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<ChatResponse, LlmError> {
        match self {
            Provider::Anthropic(p) => p.complete(req, on_text).await,
            Provider::OpenAi(p) => p.complete(req, on_text).await,
            Provider::OpenAiCompat(p) => p.complete(req, on_text).await,
            Provider::Replay(p) => p.complete(req, on_text),
        }
    }
}

/// Retries 408/409/429/5xx and transport errors with exponential backoff,
/// honouring `retry-after` when present.
pub(crate) async fn send_with_retry(
    build: impl Fn() -> reqwest::RequestBuilder,
) -> Result<reqwest::Response, LlmError> {
    let mut delay = std::time::Duration::from_millis(500);
    for attempt in 0..4 {
        match build().send().await {
            Ok(r) if r.status().is_success() => return Ok(r),
            Ok(r) => {
                let status = r.status().as_u16();
                let retry_after = r
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .map(std::time::Duration::from_secs);
                let retryable = matches!(status, 408 | 409 | 429) || status >= 500;
                if !retryable || attempt == 3 {
                    let body = r.text().await.unwrap_or_default();
                    return Err(LlmError::Http {
                        status,
                        body: body.chars().take(2000).collect(),
                    });
                }
                tokio::time::sleep(retry_after.unwrap_or(delay)).await;
            }
            Err(e) if attempt < 3 => {
                let _ = e;
                tokio::time::sleep(delay).await;
            }
            Err(e) => return Err(LlmError::Transport(e.to_string())),
        }
        delay *= 2;
    }
    unreachable!()
}
