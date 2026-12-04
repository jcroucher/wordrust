//! JSON record of one agent run. Doubles as a recorded-LLM fixture: `Replay`
//! can play `turns[].response` back.

use cms_llm::{ChatResponse, Usage};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Finished,
    EndedWithoutFinish,
    IterationCap,
    TurnCap,
    Refused,
    LlmError,
    /// The sandbox itself failed (not the model's code): the run is void.
    SandboxError,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Turn {
    pub index: usize,
    pub elapsed_ms: u128,
    pub response: ChatResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub turn: usize,
    pub name: String,
    pub input: Value,
    pub is_error: bool,
    pub output_excerpt: String,
    pub elapsed_ms: u128,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transcript {
    pub provider: String,
    pub model: String,
    pub sandbox: String,
    pub task: String,
    pub status: Status,
    pub error: Option<String>,
    pub summary: Option<String>,
    /// Build-fix iterations used (`build_run` + `checks_run` calls).
    pub iterations: u32,
    pub turns: Vec<Turn>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub elapsed_ms: u128,
}

impl Transcript {
    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(self)?)
    }
}
