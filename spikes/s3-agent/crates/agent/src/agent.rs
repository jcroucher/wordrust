//! The loop: send the conversation, run the requested tools, append results,
//! repeat until `finish`, an end turn, the build-fix iteration cap, or the turn cap.

use std::path::Path;
use std::time::{Duration, Instant};

use cms_llm::{Block, ChatRequest, Message, Provider, Role, StopReason, Usage, price_for};
use serde_json::Value;

use crate::sandbox::{Job, JobKind, Sandbox};
use crate::tools;
use crate::transcript::{Status, ToolCall, Transcript, Turn};

pub struct Config {
    /// Build-fix iterations (`build_run` + `checks_run`). S3 gate: 8.
    pub max_iterations: u32,
    /// Hard stop on model turns, so a model that never builds can't loop forever.
    pub max_turns: usize,
    pub max_tokens: u32,
    pub job_timeout: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_iterations: 8,
            max_turns: 60,
            max_tokens: 32_000,
            job_timeout: Duration::from_secs(600),
        }
    }
}

pub fn system_prompt(sdk_docs: &str, repo_map: &str) -> String {
    format!(
        "You are the wordrust site engineer. You change one site's modules, in a git worktree, \
         through the tools provided. There is no shell.\n\n\
         Rules:\n\
         - Write synchronous Rust against `cms-sdk` only (documented below). No async, threads, filesystem or network.\n\
         - You may edit files under modules/<module>/ except Cargo.toml and module.toml.\n\
         - Use checks_run to run clippy and the module's tests, and build_run to build the wasm component. \
           You have a budget of {{max_iterations}} build/check runs in total, so read the code and SDK docs before building.\n\
         - Write unit tests for the behaviour you add (use `cms_sdk::testing::MemSite`).\n\
         - When checks pass and the wasm build succeeds, call finish with a one-paragraph summary.\n\n\
         # Repository\n{repo_map}\n\n# cms-sdk reference\n{sdk_docs}"
    )
}

/// Files a human would look at first: everything outside target/, with sizes.
pub fn repo_map(root: &Path) -> String {
    let mut lines = Vec::new();
    for e in walkdir::WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let rel = e.path().strip_prefix(root).unwrap();
        if rel.as_os_str().is_empty()
            || rel
                .components()
                .any(|c| matches!(c.as_os_str().to_str(), Some("target" | ".git")))
        {
            continue;
        }
        if e.file_type().is_file() {
            let n = e.metadata().map(|m| m.len()).unwrap_or(0);
            lines.push(format!("{} ({n} B)", rel.display()));
        }
    }
    lines.join("\n")
}

fn excerpt(s: &str) -> String {
    s.chars().take(400).collect()
}

pub async fn run<S: Sandbox>(
    provider: &Provider,
    sandbox: &S,
    worktree: &Path,
    system: &str,
    task: &str,
    cfg: &Config,
    mut on_event: impl FnMut(&str),
) -> Transcript {
    let started = Instant::now();
    let system = system.replace("{max_iterations}", &cfg.max_iterations.to_string());
    let mut t = Transcript {
        provider: provider.name().into(),
        model: provider.model(),
        sandbox: sandbox.name().into(),
        task: task.into(),
        status: Status::TurnCap,
        error: None,
        summary: None,
        iterations: 0,
        turns: Vec::new(),
        tool_calls: Vec::new(),
        usage: Usage::default(),
        cost_usd: None,
        elapsed_ms: 0,
    };
    let mut messages = vec![Message::user_text(task)];
    let defs = tools::definitions();

    'turns: for turn in 0..cfg.max_turns {
        let req = ChatRequest {
            system: system.clone(),
            messages: messages.clone(),
            tools: defs.clone(),
            max_tokens: cfg.max_tokens,
        };
        let t0 = Instant::now();
        let resp = match provider.complete(&req, &mut |_| {}).await {
            Ok(r) => r,
            Err(e) => {
                t.status = Status::LlmError;
                t.error = Some(e.to_string());
                break;
            }
        };
        t.usage.add(&resp.usage);
        t.turns.push(Turn {
            index: turn,
            elapsed_ms: t0.elapsed().as_millis(),
            response: resp.clone(),
        });
        // Append the assistant turn exactly as received (thinking blocks included).
        messages.push(Message {
            role: Role::Assistant,
            content: resp.content.clone(),
        });

        if resp.stop == StopReason::Refusal {
            t.status = Status::Refused;
            break;
        }
        let calls: Vec<(String, String, Value)> = resp
            .tool_uses()
            .map(|(id, name, input)| (id.to_string(), name.to_string(), input.clone()))
            .collect();
        if calls.is_empty() {
            t.status = Status::EndedWithoutFinish;
            break;
        }

        let mut results = Vec::new();
        let mut stop_after = None;
        for (id, name, input) in calls {
            let t1 = Instant::now();
            on_event(&format!("turn {turn}: {name}"));
            let (content, is_error) = if !input.is_object() {
                // Truncated or invalid JSON from the model: never run the tool.
                (
                    "INVALID_JSON: tool input was not a JSON object; send the call again"
                        .to_string(),
                    true,
                )
            } else if resp.stop == StopReason::MaxTokens {
                (
                    "tool input may be truncated (max_tokens); send the call again".to_string(),
                    true,
                )
            } else {
                match name.as_str() {
                    tools::READ => flip(tools::read(worktree, &input)),
                    tools::SEARCH => flip(tools::search(worktree, &input)),
                    tools::EDIT => flip(tools::edit(worktree, &input)),
                    tools::BUILD | tools::CHECKS => {
                        if t.iterations >= cfg.max_iterations {
                            stop_after = Some(Status::IterationCap);
                            (
                                format!("build-fix iteration cap ({}) reached", cfg.max_iterations),
                                true,
                            )
                        } else {
                            match tools::module_name(worktree, &input) {
                                Err(e) => (e, true),
                                Ok(module) => {
                                    t.iterations += 1;
                                    let kind = if name == tools::BUILD {
                                        JobKind::Build { module }
                                    } else {
                                        JobKind::Checks { module }
                                    };
                                    let job = Job {
                                        worktree: worktree.to_path_buf(),
                                        kind,
                                        timeout: cfg.job_timeout,
                                    };
                                    match sandbox.run(&job).await {
                                        Ok(o) => (
                                            format!(
                                                "{}\n{}",
                                                if o.success { "SUCCESS" } else { "FAILED" },
                                                o.output
                                            ),
                                            !o.success,
                                        ),
                                        Err(e) => {
                                            stop_after = Some(Status::SandboxError);
                                            (format!("sandbox error: {e}"), true)
                                        }
                                    }
                                }
                            }
                        }
                    }
                    tools::FINISH => {
                        t.summary = input["summary"].as_str().map(str::to_string);
                        stop_after = Some(Status::Finished);
                        ("ok".to_string(), false)
                    }
                    other => (format!("unknown tool `{other}`"), true),
                }
            };
            t.tool_calls.push(ToolCall {
                turn,
                name: name.clone(),
                input: input.clone(),
                is_error,
                output_excerpt: excerpt(&content),
                elapsed_ms: t1.elapsed().as_millis(),
            });
            results.push(Block::ToolResult {
                tool_use_id: id,
                content,
                is_error,
            });
        }
        // All results for one turn go back in a single user message.
        messages.push(Message {
            role: Role::User,
            content: results,
        });
        if let Some(s) = stop_after {
            t.status = s;
            break 'turns;
        }
    }
    t.cost_usd = price_for(&t.model).map(|p| p.cost(&t.usage));
    t.elapsed_ms = started.elapsed().as_millis();
    t
}

fn flip(r: Result<String, String>) -> (String, bool) {
    match r {
        Ok(s) => (s, false),
        Err(e) => (e, true),
    }
}
