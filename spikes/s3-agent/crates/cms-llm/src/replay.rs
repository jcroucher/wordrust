//! Plays back recorded responses in order. The recording is either a plain JSON
//! array of [`ChatResponse`] or an agent transcript (`{"turns": [{"response": ...}]}`),
//! so any saved run can be replayed deterministically.

use std::sync::Mutex;

use serde_json::Value;

use crate::{Block, ChatRequest, ChatResponse, LlmError};

pub struct Replay {
    responses: Mutex<std::collections::VecDeque<ChatResponse>>,
    /// Requests seen, for assertions in tests.
    pub requests: Mutex<Vec<ChatRequest>>,
    model: String,
}

impl Replay {
    pub fn new(responses: Vec<ChatResponse>) -> Self {
        let model = responses
            .first()
            .map(|r| r.model.clone())
            .unwrap_or_else(|| "replay".into());
        Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::new(Vec::new()),
            model,
        }
    }

    pub fn from_json(text: &str) -> Result<Self, LlmError> {
        let v: Value = serde_json::from_str(text).map_err(|e| LlmError::Protocol(e.to_string()))?;
        let list = match &v {
            Value::Array(_) => v.clone(),
            Value::Object(o) if o.contains_key("turns") => Value::Array(
                v["turns"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|t| t["response"].clone())
                    .collect(),
            ),
            _ => {
                return Err(LlmError::Protocol(
                    "expected an array or a transcript".into(),
                ));
            }
        };
        let responses =
            serde_json::from_value(list).map_err(|e| LlmError::Protocol(e.to_string()))?;
        Ok(Self::new(responses))
    }

    pub fn model(&self) -> String {
        self.model.clone()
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
