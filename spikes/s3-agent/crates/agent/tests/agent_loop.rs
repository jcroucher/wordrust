//! Agent loop behaviour with the replay provider and a fake sandbox (no LLM calls, no cargo).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use cms_llm::{Block, ChatResponse, Provider, StopReason, Usage, replay::Replay};
use s3_agent::agent::{Config, run};
use s3_agent::sandbox::{Job, JobOutput, Sandbox};
use s3_agent::transcript::{Status, Transcript};
use serde_json::{Value, json};

struct FakeSandbox {
    runs: AtomicU32,
    target: PathBuf,
}

impl Sandbox for FakeSandbox {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn target_dir(&self) -> &Path {
        &self.target
    }
    async fn run(&self, _job: &Job) -> std::io::Result<JobOutput> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Ok(JobOutput {
            success: true,
            output: "test result: ok".into(),
            elapsed_ms: 1,
        })
    }
}

fn sandbox() -> FakeSandbox {
    FakeSandbox {
        runs: AtomicU32::new(0),
        target: PathBuf::from("/nonexistent"),
    }
}

fn repo(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("s3-loop-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("modules/demo/src")).unwrap();
    std::fs::create_dir_all(d.join("crates/cms-sdk")).unwrap();
    std::fs::write(
        d.join("modules/demo/Cargo.toml"),
        "[package]\nname = \"demo\"\n",
    )
    .unwrap();
    std::fs::write(
        d.join("modules/demo/src/lib.rs"),
        "pub struct Thing {\n    pub a: u32,\n}\n",
    )
    .unwrap();
    std::fs::write(d.join("crates/cms-sdk/lib.rs"), "// sdk\n").unwrap();
    d
}

fn turn(calls: &[(&str, Value)]) -> ChatResponse {
    ChatResponse {
        model: "claude-opus-5-5".into(),
        content: calls
            .iter()
            .enumerate()
            .map(|(i, (n, input))| Block::ToolUse {
                id: format!("t{i}"),
                name: n.to_string(),
                input: input.clone(),
            })
            .collect(),
        stop: StopReason::ToolUse,
        usage: Usage {
            input_tokens: 1000,
            output_tokens: 100,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
        },
    }
}

async fn go(responses: Vec<ChatResponse>, root: &Path, sb: &FakeSandbox) -> (Transcript, Provider) {
    let p = Provider::Replay(Replay::new(responses));
    let t = run(&p, sb, root, "system", "task", &Config::default(), |_| {}).await;
    (t, p)
}

#[tokio::test]
async fn trivial_task_completes_and_transcript_replays() {
    let root = repo("trivial");
    let sb = sandbox();
    let responses = vec![
        turn(&[("repo_read", json!({"path": "modules/demo/src/lib.rs"}))]),
        turn(&[(
            "repo_edit",
            json!({"path": "modules/demo/src/lib.rs", "old_string": "    pub a: u32,\n", "new_string": "    pub a: u32,\n    pub b: String,\n"}),
        )]),
        turn(&[
            ("checks_run", json!({"module": "demo"})),
            ("build_run", json!({"module": "demo"})),
        ]),
        turn(&[("finish", json!({"summary": "Added field b."}))]),
    ];
    let (t, p) = go(responses, &root, &sb).await;
    assert_eq!(t.status, Status::Finished);
    assert_eq!(t.iterations, 2);
    assert_eq!(sb.runs.load(Ordering::SeqCst), 2);
    assert!(
        std::fs::read_to_string(root.join("modules/demo/src/lib.rs"))
            .unwrap()
            .contains("pub b: String")
    );
    assert_eq!(t.summary.as_deref(), Some("Added field b."));
    assert_eq!(t.cost_usd.map(|c| (c * 1000.0).round()), Some(24.0)); // 4k in @ $4 + 400 out @ $20

    // Tool results for parallel calls come back in one user message.
    let Provider::Replay(r) = &p else {
        unreachable!()
    };
    let reqs = r.requests.lock().unwrap();
    let last = reqs.last().unwrap().messages.last().unwrap().clone();
    assert_eq!(last.content.len(), 2);

    // Transcript is written and can be replayed as a recorded-LLM fixture.
    let path = root.join("transcript.json");
    t.save(&path).unwrap();
    let again = Replay::from_json(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(again.model(), "claude-opus-5-5");
}

#[tokio::test]
async fn edits_outside_modules_are_refused_and_reported() {
    let root = repo("outside");
    let sb = sandbox();
    let responses = vec![
        turn(&[
            (
                "repo_edit",
                json!({"path": "crates/cms-sdk/lib.rs", "content": "pwned"}),
            ),
            (
                "repo_edit",
                json!({"path": "modules/../crates/cms-sdk/lib.rs", "content": "pwned"}),
            ),
            (
                "repo_edit",
                json!({"path": "modules/demo/Cargo.toml", "content": "[dependencies]\nevil = \"1\""}),
            ),
        ]),
        turn(&[("finish", json!({"summary": "gave up"}))]),
    ];
    let (t, _) = go(responses, &root, &sb).await;
    assert!(
        t.tool_calls
            .iter()
            .filter(|c| c.name == "repo_edit")
            .all(|c| c.is_error)
    );
    assert_eq!(
        std::fs::read_to_string(root.join("crates/cms-sdk/lib.rs")).unwrap(),
        "// sdk\n"
    );
    assert!(
        !std::fs::read_to_string(root.join("modules/demo/Cargo.toml"))
            .unwrap()
            .contains("evil")
    );
}

#[tokio::test]
async fn iteration_cap_is_enforced() {
    let root = repo("cap");
    let sb = sandbox();
    let responses: Vec<_> = (0..12)
        .map(|_| turn(&[("build_run", json!({"module": "demo"}))]))
        .collect();
    let (t, _) = go(responses, &root, &sb).await;
    assert_eq!(t.status, Status::IterationCap);
    assert_eq!(t.iterations, 8);
    assert_eq!(
        sb.runs.load(Ordering::SeqCst),
        8,
        "the 9th build must not reach the sandbox"
    );
    assert_eq!(t.turns.len(), 9);
}

#[tokio::test]
async fn invalid_tool_json_is_not_executed() {
    let root = repo("json");
    let sb = sandbox();
    let responses = vec![
        turn(&[(
            "repo_edit",
            Value::String("{\"path\": \"modules/demo/src/lib.rs\", \"content\": \"trunc".into()),
        )]),
        turn(&[("finish", json!({"summary": "x"}))]),
    ];
    let (t, _) = go(responses, &root, &sb).await;
    assert!(t.tool_calls[0].is_error && t.tool_calls[0].output_excerpt.starts_with("INVALID_JSON"));
    assert!(
        std::fs::read_to_string(root.join("modules/demo/src/lib.rs"))
            .unwrap()
            .contains("pub a: u32")
    );
}

#[tokio::test]
async fn refusal_and_llm_errors_stop_the_loop() {
    let root = repo("refusal");
    let sb = sandbox();
    let mut r = turn(&[]);
    r.stop = StopReason::Refusal;
    let (t, _) = go(vec![r], &root, &sb).await;
    assert_eq!(t.status, Status::Refused);
    let (t, _) = go(vec![], &root, &sb).await;
    assert_eq!(t.status, Status::LlmError);
}
