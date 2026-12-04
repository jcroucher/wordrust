//! The recorded-LLM providers (E12-02).
//!
//! [`Fixture`] replays responses from a JSONL file, one recording per line:
//!
//! ```json
//! {"key":"<sha256>","note":"plan","response":{"model":"…","content":[…],"stop":"tool_use","usage":{…}}}
//! ```
//!
//! A response is found by the **request key** ([`request_key`]): the SHA-256
//! of the request's canonical JSON with tool-result *contents* left out. The
//! system prompt (and the context in it), the tool definitions, every user
//! message, every assistant turn and every tool call's input are in the key,
//! so a prompt, tool or flow change is a loud [`LlmError::FixtureMiss`].
//! Tool-result bodies are left out because they carry timings, commit hashes
//! and temp paths that differ on every run; whether each result was an error
//! is kept, so a run that diverges (a red build where the recording had a
//! green one) misses too.
//!
//! Keyed lookup makes replays order-independent: a builder that restarts and
//! re-sends a request it sent before gets the same answer (E09d-04).
//!
//! Modes:
//! - [`Mode::Replay`] (CI): lookup only; a miss fails the run.
//! - [`Mode::Rekey`]: after a deliberate prompt change, replays the file in
//!   order and rewrites each line's key to the request it now answers. No
//!   provider is called. Review the diff of the fixture before committing.
//! - [`Mode::Record`]: forwards misses to a real provider and appends them.
//!   Manual only; it spends money.
//!
//! [`Scripted`] is the plain in-order variant for unit tests.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{Block, ChatRequest, ChatResponse, LlmError, Provider};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Replay,
    Rekey,
    Record,
}

/// One line of a fixture file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recording {
    pub key: String,
    /// What this turn is, for humans reading the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub response: ChatResponse,
}

fn canonical_string(v: &Value) -> String {
    // serde_json writes maps in insertion order with `preserve_order` and in
    // key order without; write sorted entries by hand so both agree.
    fn write(v: &Value, out: &mut String) {
        match v {
            Value::Object(m) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                out.push('{');
                for (i, k) in keys.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&Value::String((*k).clone()).to_string());
                    out.push(':');
                    write(&m[*k], out);
                }
                out.push('}');
            }
            Value::Array(a) => {
                out.push('[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write(x, out);
                }
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut s = String::new();
    write(v, &mut s);
    s
}

/// The request as the key sees it (tool-result bodies left out).
pub fn key_material(req: &ChatRequest) -> Value {
    let messages: Vec<Value> = req
        .messages
        .iter()
        .map(|m| {
            let blocks: Vec<Value> = m
                .content
                .iter()
                .map(|b| match b {
                    Block::Text { text } => json!({ "text": text }),
                    Block::ToolUse { id, name, input } => {
                        json!({ "tool_use": { "id": id, "name": name, "input": input } })
                    }
                    Block::ToolResult {
                        tool_use_id,
                        is_error,
                        ..
                    } => json!({ "tool_result": { "id": tool_use_id, "is_error": is_error } }),
                    Block::Opaque { provider, block } => {
                        json!({ "opaque": { "provider": provider, "block": block } })
                    }
                })
                .collect();
            json!({ "role": m.role, "content": blocks })
        })
        .collect();
    json!({
        "system": req.system,
        "tools": req.tools,
        "max_tokens": req.max_tokens,
        "messages": messages,
    })
}

/// The fixture key of a request.
pub fn request_key(req: &ChatRequest) -> String {
    hex::encode(Sha256::digest(
        canonical_string(&key_material(req)).as_bytes(),
    ))
}

fn excerpt(req: &ChatRequest) -> String {
    let last = req.messages.last().map(|m| {
        m.content
            .iter()
            .map(|b| match b {
                Block::Text { text } => {
                    format!("text {:?}", text.chars().take(120).collect::<String>())
                }
                Block::ToolUse { name, .. } => format!("tool_use {name}"),
                Block::ToolResult { is_error, .. } => {
                    format!("tool_result{}", if *is_error { " (error)" } else { "" })
                }
                Block::Opaque { .. } => "opaque".into(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    });
    format!(
        "message {} ({:?}): {}",
        req.messages.len(),
        req.messages.last().map(|m| m.role),
        last.unwrap_or_default()
    )
}

#[derive(Default)]
struct State {
    lines: Vec<Recording>,
    by_key: HashMap<String, usize>,
    /// Rekey: the next line to hand out, and keys handed out this session.
    cursor: usize,
    rekeyed: HashMap<String, usize>,
    requests: Vec<ChatRequest>,
}

pub struct Fixture {
    path: PathBuf,
    mode: Mode,
    state: Mutex<State>,
    inner: Option<Box<Provider>>,
}

impl Fixture {
    /// Opens `path` (a missing file is empty). `inner` is the real provider for
    /// [`Mode::Record`].
    pub fn open(path: &Path, mode: Mode, inner: Option<Provider>) -> Result<Self, LlmError> {
        if mode == Mode::Record && inner.is_none() {
            return Err(LlmError::Config(
                "record mode needs a real provider to record from".into(),
            ));
        }
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && mode != Mode::Replay => {
                String::new()
            }
            Err(e) => {
                return Err(LlmError::Config(format!(
                    "reading the LLM fixture {}: {e}",
                    path.display()
                )));
            }
        };
        let mut state = State::default();
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let rec: Recording = serde_json::from_str(line)
                .map_err(|e| LlmError::Config(format!("{}:{}: {e}", path.display(), i + 1)))?;
            state.by_key.insert(rec.key.clone(), state.lines.len());
            state.lines.push(rec);
        }
        Ok(Self {
            path: path.to_path_buf(),
            mode,
            state: Mutex::new(state),
            inner: inner.map(Box::new),
        })
    }

    pub fn model(&self) -> String {
        if let Some(inner) = &self.inner {
            return inner.model();
        }
        self.state
            .lock()
            .unwrap()
            .lines
            .first()
            .map(|l| l.response.model.clone())
            .unwrap_or_else(|| "fixture".into())
    }

    /// Requests seen, for assertions in tests.
    pub fn requests(&self) -> Vec<ChatRequest> {
        self.state.lock().unwrap().requests.clone()
    }

    fn rewrite(&self, lines: &[Recording]) -> Result<(), LlmError> {
        let mut out = String::new();
        for l in lines {
            out.push_str(&serde_json::to_string(l).map_err(|e| LlmError::Protocol(e.to_string()))?);
            out.push('\n');
        }
        std::fs::write(&self.path, out)
            .map_err(|e| LlmError::Config(format!("writing {}: {e}", self.path.display())))
    }

    fn lookup(&self, req: &ChatRequest, key: &str) -> Result<Option<ChatResponse>, LlmError> {
        let mut st = self.state.lock().unwrap();
        st.requests.push(req.clone());
        match self.mode {
            Mode::Replay | Mode::Record => {
                if let Some(&i) = st.by_key.get(key) {
                    return Ok(Some(st.lines[i].response.clone()));
                }
                if self.mode == Mode::Record {
                    return Ok(None);
                }
                Err(LlmError::FixtureMiss(format!(
                    "no recorded response for request {key} in {} ({} recordings); {}. \
                     If the prompt, context or tools changed on purpose, re-key the fixture \
                     with CMS_LLM_FIXTURE_MODE=rekey and review its diff",
                    self.path.display(),
                    st.lines.len(),
                    excerpt(req)
                )))
            }
            Mode::Rekey => {
                if let Some(&i) = st.rekeyed.get(key) {
                    return Ok(Some(st.lines[i].response.clone()));
                }
                let i = st.cursor;
                if i >= st.lines.len() {
                    return Err(LlmError::FixtureMiss(format!(
                        "rekey ran past the end of {} ({} recordings); {}",
                        self.path.display(),
                        st.lines.len(),
                        excerpt(req)
                    )));
                }
                st.cursor += 1;
                st.lines[i].key = key.to_string();
                st.rekeyed.insert(key.to_string(), i);
                let lines = st.lines.clone();
                drop(st);
                self.rewrite(&lines)?;
                Ok(Some(lines[i].response.clone()))
            }
        }
    }

    pub async fn complete(
        &self,
        req: &ChatRequest,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<ChatResponse, LlmError> {
        let key = request_key(req);
        let resp = match self.lookup(req, &key)? {
            Some(r) => r,
            None => {
                let inner = self.inner.as_ref().expect("record mode has a provider");
                let r = inner.complete(req, &mut |_| {}).await?;
                let rec = Recording {
                    key: key.clone(),
                    note: None,
                    response: r.clone(),
                };
                let mut f = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.path)
                    .map_err(|e| LlmError::Config(e.to_string()))?;
                writeln!(
                    f,
                    "{}",
                    serde_json::to_string(&rec).map_err(|e| LlmError::Protocol(e.to_string()))?
                )
                .map_err(|e| LlmError::Config(e.to_string()))?;
                let mut st = self.state.lock().unwrap();
                let n = st.lines.len();
                st.by_key.insert(key, n);
                st.lines.push(rec);
                r
            }
        };
        for b in &resp.content {
            if let Block::Text { text } = b {
                on_text(text);
            }
        }
        Ok(resp)
    }
}

/// Responses in order, regardless of the request.
pub struct Scripted {
    responses: Mutex<std::collections::VecDeque<ChatResponse>>,
    requests: Mutex<Vec<ChatRequest>>,
    model: String,
}

impl Scripted {
    pub fn new(responses: Vec<ChatResponse>) -> Self {
        let model = responses
            .first()
            .map(|r| r.model.clone())
            .unwrap_or_else(|| "scripted".into());
        Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::new(Vec::new()),
            model,
        }
    }

    pub fn model(&self) -> String {
        self.model.clone()
    }

    pub fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }

    pub fn complete(
        &self,
        req: &ChatRequest,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<ChatResponse, LlmError> {
        self.requests.lock().unwrap().push(req.clone());
        let r = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .ok_or(LlmError::Exhausted)?;
        for b in &r.content {
            if let Block::Text { text } = b {
                on_text(text);
            }
        }
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Message, Role, StopReason, ToolDef, Usage};

    fn req(system: &str, msgs: Vec<Message>) -> ChatRequest {
        ChatRequest {
            system: system.into(),
            messages: msgs,
            tools: vec![ToolDef {
                name: "repo_read".into(),
                description: "read".into(),
                input_schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            }],
            max_tokens: 1000,
        }
    }

    fn resp(text: &str) -> ChatResponse {
        ChatResponse {
            model: "claude-opus-5-5".into(),
            content: vec![Block::Text { text: text.into() }],
            stop: StopReason::EndTurn,
            usage: Usage::default(),
        }
    }

    fn tool_turn(content: &str, is_error: bool) -> Vec<Message> {
        vec![
            Message::user_text("hi"),
            Message {
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "t1".into(),
                    name: "repo_read".into(),
                    input: json!({"path": "a"}),
                }],
            },
            Message {
                role: Role::User,
                content: vec![Block::ToolResult {
                    tool_use_id: "t1".into(),
                    content: content.into(),
                    is_error,
                }],
            },
        ]
    }

    #[test]
    fn keys_ignore_tool_output_but_not_prompts_or_outcomes() {
        let a = request_key(&req("sys", tool_turn("took 13 ms", false)));
        assert_eq!(a, request_key(&req("sys", tool_turn("took 99 ms", false))));
        assert_ne!(a, request_key(&req("sys", tool_turn("took 13 ms", true))));
        assert_ne!(a, request_key(&req("sys!", tool_turn("took 13 ms", false))));
        assert_eq!(a.len(), 64);
    }

    #[tokio::test]
    async fn replays_by_key_misses_loudly_and_rekeys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.jsonl");
        let r1 = req("sys", vec![Message::user_text("one")]);
        let line = Recording {
            key: request_key(&r1),
            note: Some("first".into()),
            response: resp("answer one"),
        };
        std::fs::write(&path, serde_json::to_string(&line).unwrap() + "\n").unwrap();

        let f = Fixture::open(&path, Mode::Replay, None).unwrap();
        let mut seen = String::new();
        let got = f.complete(&r1, &mut |t| seen.push_str(t)).await.unwrap();
        assert_eq!(got, resp("answer one"));
        assert_eq!(seen, "answer one");
        // Same request again (a restarted builder): same answer.
        assert_eq!(
            f.complete(&r1, &mut |_| {}).await.unwrap(),
            resp("answer one")
        );
        assert_eq!(f.model(), "claude-opus-5-5");

        // A prompt change is a clear miss.
        let changed = req("sys v2", vec![Message::user_text("one")]);
        let err = f
            .complete(&changed, &mut |_| {})
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("fixture miss: no recorded response"),
            "{err}"
        );
        assert!(err.contains("rekey") && err.contains("\"one\""), "{err}");

        // Rekey adopts the new prompt in order, then replay works again.
        let f = Fixture::open(&path, Mode::Rekey, None).unwrap();
        assert_eq!(
            f.complete(&changed, &mut |_| {}).await.unwrap(),
            resp("answer one")
        );
        let f = Fixture::open(&path, Mode::Replay, None).unwrap();
        assert_eq!(
            f.complete(&changed, &mut |_| {}).await.unwrap(),
            resp("answer one")
        );
        assert!(f.complete(&r1, &mut |_| {}).await.is_err());
    }

    #[test]
    fn a_missing_file_is_an_error_in_replay() {
        assert!(Fixture::open(Path::new("/nonexistent/f.jsonl"), Mode::Replay, None).is_err());
        assert!(Fixture::open(Path::new("/nonexistent/f.jsonl"), Mode::Record, None).is_err());
    }

    #[test]
    fn scripted_plays_in_order() {
        let s = Scripted::new(vec![resp("a"), resp("b")]);
        let r = req("s", vec![]);
        assert_eq!(s.complete(&r, &mut |_| {}).unwrap(), resp("a"));
        assert_eq!(s.complete(&r, &mut |_| {}).unwrap(), resp("b"));
        assert!(matches!(
            s.complete(&r, &mut |_| {}),
            Err(LlmError::Exhausted)
        ));
        assert_eq!(s.requests().len(), 3);
    }
}
