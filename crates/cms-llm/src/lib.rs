//! `cms-llm`: one provider-neutral conversation model and the providers the
//! builder's agent talks to (E12-01, E12-02, `docs/ai-agent.md` §6).
//!
//! - [`anthropic::Anthropic`]: Messages API (`POST /v1/messages`), streamed.
//! - [`openai::OpenAiCompat`]: Chat Completions (`POST {base}/chat/completions`),
//!   streamed; OpenAI, Ollama, vLLM and LM Studio through `base_url`.
//! - [`fixture::Fixture`]: the recorded-LLM provider. It replays recorded
//!   responses keyed by a hash of the request and fails loudly on a request it
//!   has no recording for. Tests and CI use only this: no paid calls.
//! - [`fixture::Scripted`]: responses in order, for unit tests.
//!
//! Keys ([`ApiKey`]) come from the environment or a key file, live in memory
//! only, and are never logged or sent anywhere but the auth header.
//!
//! Tool names use underscores (`repo_read`): neither Anthropic nor OpenAI
//! accepts dots ([S3](../../docs/research/spikes/s3-agent.md)).

pub mod anthropic;
pub mod fixture;
mod http;
pub mod openai;
mod secret;
pub mod sse;

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use http::HttpOptions;
pub use secret::ApiKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

/// A provider-neutral content block.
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
    /// A provider-specific block that must go back unchanged on the next turn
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

    pub fn tool_uses(&self) -> impl Iterator<Item = (&str, &str, &Value)> {
        self.content.iter().filter_map(|b| match b {
            Block::ToolUse { id, name, input } => Some((id.as_str(), name.as_str(), input)),
            _ => None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// One model call. History is append-only: Anthropic thinking blocks are only
/// valid when echoed back unchanged.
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
    /// No key configured for a provider that needs one.
    MissingKey(String),
    Config(String),
    /// A non-success HTTP status after retries. The body is scrubbed of the key.
    Http {
        status: u16,
        body: String,
    },
    Transport(String),
    Protocol(String),
    /// The recorded-LLM provider has no recording for this request.
    FixtureMiss(String),
    /// A scripted provider ran out of responses.
    Exhausted,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LlmError::MissingKey(v) => write!(f, "no API key: set {v}"),
            LlmError::Config(e) => write!(f, "configuration: {e}"),
            LlmError::Http { status, body } => write!(f, "HTTP {status}: {body}"),
            LlmError::Transport(e) => write!(f, "transport: {e}"),
            LlmError::Protocol(e) => write!(f, "protocol: {e}"),
            LlmError::FixtureMiss(e) => write!(f, "fixture miss: {e}"),
            LlmError::Exhausted => write!(f, "the scripted provider has no more responses"),
        }
    }
}

impl std::error::Error for LlmError {}

/// USD per million tokens, for the cost meter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

impl Price {
    /// Cost in micro-dollars (`ai_usage.cost_micros`).
    pub fn cost_micros(&self, u: &Usage) -> i64 {
        (u.input_tokens as f64 * self.input
            + u.output_tokens as f64 * self.output
            + u.cache_read_tokens as f64 * self.cache_read
            + u.cache_write_tokens as f64 * self.cache_write)
            .round() as i64
    }
}

/// Default prices (claude-api skill table cached 2026-09-25; OpenAI model
/// pages 2026-10-13). Cache writes are the 5-minute rate (1.25× input).
/// Unknown and local models have no price (cost not metered). A settings-
/// editable table is E12-11 (M2).
pub fn price_for(model: &str) -> Option<Price> {
    let p = |input: f64, output: f64, cache_read: f64, cache_write: f64| Price {
        input,
        output,
        cache_read,
        cache_write,
    };
    Some(match model {
        "claude-opus-5-5" => p(4.0, 20.0, 0.20, 5.0),
        "claude-sonnet-5-5" => p(2.0, 10.0, 0.20, 2.5),
        "claude-haiku-4-5" => p(1.0, 5.0, 0.10, 1.25),
        "gpt-6.1-sol" => p(2.0, 10.0, 0.10, 0.0),
        _ => return None,
    })
}

pub type LlmFuture<'a> = Pin<Box<dyn Future<Output = Result<ChatResponse, LlmError>> + Send + 'a>>;

/// The providers this crate ships. An enum keeps the async methods simple.
pub enum Provider {
    Anthropic(anthropic::Anthropic),
    OpenAi(openai::OpenAiCompat),
    Fixture(fixture::Fixture),
    Scripted(fixture::Scripted),
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Provider({}, {})", self.name(), self.model())
    }
}

impl Provider {
    pub fn name(&self) -> &'static str {
        match self {
            Provider::Anthropic(_) => "anthropic",
            Provider::OpenAi(_) => "openai-compatible",
            Provider::Fixture(_) => "fixture",
            Provider::Scripted(_) => "scripted",
        }
    }

    pub fn model(&self) -> String {
        match self {
            Provider::Anthropic(p) => p.model.clone(),
            Provider::OpenAi(p) => p.model.clone(),
            Provider::Fixture(p) => p.model(),
            Provider::Scripted(p) => p.model(),
        }
    }

    /// Sends one turn. Streams under the hood; `on_text` sees text as it arrives.
    pub fn complete<'a>(
        &'a self,
        req: &'a ChatRequest,
        on_text: &'a mut (dyn FnMut(&str) + Send),
    ) -> LlmFuture<'a> {
        match self {
            Provider::Anthropic(p) => Box::pin(p.complete(req, on_text)),
            Provider::OpenAi(p) => Box::pin(p.complete(req, on_text)),
            Provider::Fixture(p) => Box::pin(p.complete(req, on_text)),
            Provider::Scripted(p) => {
                let r = p.complete(req, on_text);
                Box::pin(async move { r })
            }
        }
    }

    /// Builds the configured provider; `None` when no provider is configured
    /// (the agent is then off).
    pub fn from_config(c: &ProviderConfig) -> Result<Option<Provider>, LlmError> {
        let http = HttpOptions {
            timeout: c.timeout,
            ..HttpOptions::default()
        };
        Ok(Some(match c.kind.as_deref() {
            None | Some("") | Some("none") => return Ok(None),
            Some("anthropic") => {
                let key = c
                    .key
                    .clone()
                    .ok_or_else(|| LlmError::MissingKey("ANTHROPIC_API_KEY".into()))?;
                Provider::Anthropic(anthropic::Anthropic::new(
                    key,
                    c.model.as_deref(),
                    c.base_url.as_deref(),
                    c.effort.as_deref(),
                    &http,
                )?)
            }
            Some("openai") => {
                let key = c
                    .key
                    .clone()
                    .ok_or_else(|| LlmError::MissingKey("OPENAI_API_KEY".into()))?;
                Provider::OpenAi(openai::OpenAiCompat::new(
                    Some(key),
                    c.model.as_deref().unwrap_or(openai::DEFAULT_MODEL),
                    c.base_url.as_deref().unwrap_or("https://api.openai.com/v1"),
                    c.effort.clone(),
                    &http,
                )?)
            }
            Some("openai-compatible") => {
                let base = c.base_url.as_deref().ok_or_else(|| {
                    LlmError::Config("openai-compatible needs CMS_LLM_BASE_URL".into())
                })?;
                let model = c
                    .model
                    .as_deref()
                    .ok_or_else(|| LlmError::Config("set CMS_LLM_MODEL".into()))?;
                Provider::OpenAi(openai::OpenAiCompat::new(
                    c.key.clone(),
                    model,
                    base,
                    c.effort.clone(),
                    &http,
                )?)
            }
            Some("fixture") => {
                let path = c
                    .fixture
                    .clone()
                    .ok_or_else(|| LlmError::Config("fixture needs CMS_LLM_FIXTURE".into()))?;
                Provider::Fixture(fixture::Fixture::open(&path, c.fixture_mode, None)?)
            }
            Some(other) => {
                return Err(LlmError::Config(format!(
                    "CMS_LLM_PROVIDER={other}: use anthropic, openai, openai-compatible or fixture"
                )));
            }
        }))
    }
}

/// Provider settings, from the environment (compose) or a test.
#[derive(Clone, Default)]
pub struct ProviderConfig {
    /// `anthropic`, `openai`, `openai-compatible`, `fixture`, or none.
    pub kind: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub effort: Option<String>,
    pub key: Option<ApiKey>,
    pub fixture: Option<PathBuf>,
    pub fixture_mode: fixture::Mode,
    pub timeout: Duration,
}

impl std::fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("kind", &self.kind)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("key", &self.key.as_ref().map(|_| "[redacted]"))
            .field("fixture", &self.fixture)
            .finish()
    }
}

impl ProviderConfig {
    /// `CMS_LLM_PROVIDER`, `CMS_LLM_MODEL`, `CMS_LLM_BASE_URL`,
    /// `CMS_LLM_EFFORT`, `CMS_LLM_TIMEOUT_SECS`, `CMS_LLM_FIXTURE`,
    /// `CMS_LLM_FIXTURE_MODE` (replay | rekey). The key comes from
    /// `CMS_LLM_API_KEY_FILE` (a mounted secret), else `CMS_LLM_API_KEY`, else
    /// the provider's conventional variable (`ANTHROPIC_API_KEY`,
    /// `OPENAI_API_KEY`).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, LlmError> {
        // Compose passes unset variables as empty strings.
        let get = |k: &str| lookup(k).filter(|v| !v.trim().is_empty());
        let kind = get("CMS_LLM_PROVIDER");
        let key_file = get("CMS_LLM_API_KEY_FILE");
        let key = match key_file {
            Some(path) => Some(
                std::fs::read_to_string(&path)
                    .map_err(|e| LlmError::Config(format!("reading CMS_LLM_API_KEY_FILE: {e}")))?,
            ),
            None => get("CMS_LLM_API_KEY").or_else(|| match kind.as_deref() {
                Some("anthropic") => get("ANTHROPIC_API_KEY"),
                Some("openai") => get("OPENAI_API_KEY"),
                _ => None,
            }),
        };
        let fixture_mode = match get("CMS_LLM_FIXTURE_MODE").as_deref() {
            None | Some("replay") => fixture::Mode::Replay,
            Some("rekey") => fixture::Mode::Rekey,
            Some(other) => {
                return Err(LlmError::Config(format!(
                    "CMS_LLM_FIXTURE_MODE={other}: use replay or rekey"
                )));
            }
        };
        Ok(Self {
            kind,
            model: get("CMS_LLM_MODEL"),
            base_url: get("CMS_LLM_BASE_URL"),
            effort: get("CMS_LLM_EFFORT"),
            key: key.and_then(ApiKey::new),
            fixture: get("CMS_LLM_FIXTURE").map(PathBuf::from),
            fixture_mode,
            timeout: Duration::from_secs(
                get("CMS_LLM_TIMEOUT_SECS")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(600),
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_reads_keys_without_showing_them() {
        let c = ProviderConfig::from_lookup(|k| match k {
            "CMS_LLM_PROVIDER" => Some("anthropic".into()),
            "ANTHROPIC_API_KEY" => Some("sk-ant-secret-value".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(c.key.as_ref().unwrap().expose(), "sk-ant-secret-value");
        assert!(!format!("{c:?}").contains("secret-value"));
        let p = Provider::from_config(&c).unwrap().unwrap();
        assert_eq!(p.model(), anthropic::DEFAULT_MODEL);
        assert!(!format!("{p:?}").contains("secret-value"));

        let none = ProviderConfig::from_lookup(|_| None).unwrap();
        let empty = ProviderConfig::from_lookup(|_| Some(String::new())).unwrap();
        assert!(Provider::from_config(&empty).unwrap().is_none());
        assert!(Provider::from_config(&none).unwrap().is_none());
        let missing = ProviderConfig::from_lookup(|k| {
            (k == "CMS_LLM_PROVIDER").then(|| "openai".to_string())
        })
        .unwrap();
        assert!(matches!(
            Provider::from_config(&missing),
            Err(LlmError::MissingKey(_))
        ));
    }

    #[test]
    fn prices() {
        let u = Usage {
            input_tokens: 1_000_000,
            output_tokens: 100_000,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
        };
        assert_eq!(
            price_for("claude-opus-5-5").unwrap().cost_micros(&u),
            6_000_000
        );
        assert!(price_for("qwen3-coder").is_none());
    }
}
