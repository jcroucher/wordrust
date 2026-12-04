//! The agent eval (E12-15) without a paid model:
//!
//! - every behaviour task's hidden tests pass on a correct module (the
//!   example, or a reference solution in `eval/reference/`) and fail on the
//!   base or the task's seeded bug, so the hidden tests measure the task;
//! - the runner takes a scripted agent through two tasks end to end (chat →
//!   plan → approve → edit → checks → review, then the checks), scores it
//!   1/2, stores the score, and the change-request card warns about the model.
//!
//! The live runs (a frontier model ≥ 80%, a local model's score) are
//! `builder eval run` with the owner's approval to spend.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use builder::agent::{AgentConfig, AgentService};
use builder::checks::ChecksConfig;
use builder::eval::{self, run::Runner};
use builder::sandbox::{
    Isolation, JobPaths, SandboxBackend, SandboxFuture, SandboxJob, SandboxOutput,
};
use cms_llm::fixture::Scripted;
use cms_llm::{Block, ChatResponse, Provider, StopReason, Usage};
use serde_json::{Value, json};

fn tasks_dir() -> PathBuf {
    common::repo_root().join("crates/builder/eval/tasks")
}

/// A module variant built for wasm32-wasip2: the events example (or
/// `module`), `overlays` copied over it, `site-types` regenerated from its
/// schemas. Built in one fixed directory so Cargo's cache stays warm.
fn build(name: &str, module: &str, overlays: &[PathBuf]) -> (PathBuf, PathBuf) {
    let root = common::repo_root();
    let examples = root.join("examples");
    let base = root.join("target/eval-variants");
    let site = base.join("site");
    let _ = std::fs::remove_dir_all(&site);
    common::copy_tree(
        &examples.join("modules").join(module),
        &site.join("modules").join(module),
    );
    common::copy_tree(&examples.join("site-types"), &site.join("site-types"));
    if module != "events" {
        // Its types come from the events schemas.
        common::copy_tree(
            &examples.join("modules/events/schemas"),
            &site.join("modules/events/schemas"),
        );
    }
    for o in overlays {
        common::copy_tree(o, &site);
    }
    let sdk = root.join("crates/cms-sdk").display().to_string();
    for manifest in [
        format!("modules/{module}/Cargo.toml"),
        "site-types/Cargo.toml".into(),
    ] {
        let path = site.join(manifest);
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("\"../../../crates/cms-sdk\"", &format!("\"{sdk}\""))
            .replace("\"../../crates/cms-sdk\"", &format!("\"{sdk}\""));
        std::fs::write(&path, text).unwrap();
    }
    for (rel, text) in
        builder::scaffold::site_types_files(&root.join("schemas"), &site, &sdk).unwrap()
    {
        let path = site.join("site-types").join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    std::fs::copy(examples.join("Cargo.lock"), site.join("Cargo.lock")).unwrap();
    std::fs::write(
        site.join("Cargo.toml"),
        format!(
            "[workspace]\nresolver = \"3\"\nmembers = [\"modules/{module}\", \"site-types\"]\n\n\
             [workspace.package]\nedition = \"2024\"\nlicense = \"Apache-2.0\"\n"
        ),
    )
    .unwrap();
    let home = std::env::var("HOME").unwrap_or_default();
    let target = base.join("target");
    let out = Command::new("cargo")
        .args([
            "build",
            "--release",
            "--target",
            "wasm32-wasip2",
            "-p",
            module,
        ])
        .current_dir(&site)
        .env(
            "PATH",
            format!(
                "{home}/.cargo/bin:{}",
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env_remove("RUSTFLAGS")
        .env("CARGO_TARGET_DIR", &target)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "building {name}:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Kept apart: the next variant reuses the site directory.
    let keep = base.join(name);
    let _ = std::fs::remove_dir_all(&keep);
    common::copy_tree(&site.join("modules"), &keep.join("modules"));
    let wasm = keep.join(format!("{module}.wasm"));
    std::fs::copy(
        target.join(format!("wasm32-wasip2/release/{module}.wasm")),
        &wasm,
    )
    .unwrap();
    (keep.join("modules").join(module), wasm)
}

/// The task's hidden scenarios against a built variant: (passed, output).
fn hidden_scenarios(task: &str, module_dir: &Path, wasm: &Path) -> (bool, String) {
    let root = common::repo_root();
    let mut args: Vec<String> = vec![
        "--module".into(),
        module_dir.display().to_string(),
        "--wasm".into(),
        wasm.display().to_string(),
        "--schemas".into(),
        root.join("schemas").display().to_string(),
        "--schemas".into(),
        module_dir.join("../events/schemas").display().to_string(),
        "--scenario".into(),
        tasks_dir()
            .join(task)
            .join("hidden.toml")
            .display()
            .to_string(),
        "--json".into(),
    ];
    if module_dir.join("schemas").is_dir() && !module_dir.ends_with("events") {
        args.extend([
            "--schemas".into(),
            module_dir.join("schemas").display().to_string(),
        ]);
    }
    let out = Command::new(common::test_host())
        .args(&args)
        .env("CMS_TEST_DATABASE_URL", common::database_url())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let results: Vec<Value> = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "{task}: test-host said {stdout}\n{}: {e}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    assert!(!results.is_empty(), "{task}: no scenarios ran");
    (results.iter().all(|r| r["passed"] == true), stdout)
}

#[tokio::test]
async fn hidden_tests_pass_on_a_correct_module_and_fail_on_the_bug() {
    common::ensure_database().await;
    let tasks = tasks_dir();
    let reference = common::repo_root().join("crates/builder/eval/reference");
    let setup = |t: &str| tasks.join(t).join("setup");

    let (events, events_wasm) = build("events", "events", &[]);
    let cases: Vec<(&str, (PathBuf, PathBuf), bool)> = vec![
        ("01-event-rsvp", (events.clone(), events_wasm.clone()), true),
        (
            "05-diagnose-emails",
            (events.clone(), events_wasm.clone()),
            true,
        ),
        (
            "05-diagnose-emails",
            build("05-bug", "events", &[setup("05-diagnose-emails")]),
            false,
        ),
        ("10-off-by-one", (events.clone(), events_wasm.clone()), true),
        (
            "10-off-by-one",
            build("10-bug", "events", &[setup("10-off-by-one")]),
            false,
        ),
        (
            "03-venue-required",
            build("03-ref", "events", &[reference.join("03-venue-required")]),
            true,
        ),
        (
            "03-venue-required",
            (events.clone(), events_wasm.clone()),
            false,
        ),
        (
            "06-rename-capacity",
            build("06-ref", "events", &[reference.join("06-rename-capacity")]),
            true,
        ),
        (
            "06-rename-capacity",
            (events.clone(), events_wasm.clone()),
            false,
        ),
        ("07-nav-filter", build("07-shaper", "shaper", &[]), true),
    ];
    for (task, (module, wasm), want) in cases {
        let (passed, out) = hidden_scenarios(task, &module, &wasm);
        assert_eq!(
            passed,
            want,
            "{task} on {}: {out}",
            wasm.file_name().unwrap().to_string_lossy()
        );
    }
}

/// Every job succeeds (the self-test is about the runner, not the build).
struct PassingSandbox {
    target: PathBuf,
}

impl SandboxBackend for PassingSandbox {
    fn name(&self) -> &'static str {
        "passing"
    }
    fn isolation(&self) -> Isolation {
        Isolation::None
    }
    fn job_paths(&self, _cr: &str) -> JobPaths {
        JobPaths {
            work: "/work".into(),
            target: self.target.clone(),
        }
    }
    fn host_target_dir(&self, _cr: &str) -> PathBuf {
        self.target.clone()
    }
    fn run<'a>(&'a self, _job: &'a SandboxJob, _worktree: &'a Path) -> SandboxFuture<'a> {
        Box::pin(async {
            Ok(SandboxOutput {
                success: true,
                exit_code: Some(0),
                timed_out: false,
                stdout: String::new(),
                stderr: String::new(),
                elapsed_ms: 1,
            })
        })
    }
}

fn turn(calls: Vec<(&str, Value)>) -> ChatResponse {
    ChatResponse {
        model: "scripted-model".into(),
        content: calls
            .into_iter()
            .enumerate()
            .map(|(i, (name, input))| Block::ToolUse {
                id: format!("t{}_{i}", uuid::Uuid::now_v7().simple()),
                name: name.into(),
                input,
            })
            .collect(),
        stop: StopReason::ToolUse,
        usage: Usage::default(),
    }
}

/// A restyle the scripted agent does: plan, edit the tokens, check, submit.
fn restyle(accent: &str) -> Vec<ChatResponse> {
    vec![
        turn(vec![(
            "plan_submit",
            json!({
                "summary": "Change the accent colour in the default theme's tokens.",
                "files": ["themes/default/tokens.json"],
                "migration_class": "none",
                "capability_diff": [],
                "compile_needed": false
            }),
        )]),
        turn(vec![(
            "repo_edit",
            json!({
                "path": "themes/default/tokens.json",
                "edits": [{ "old": "\"accent\": \"#0b5cad\"", "new": format!("\"accent\": \"{accent}\"") }]
            }),
        )]),
        turn(vec![("checks_run", json!({}))]),
        turn(vec![(
            "cr_submit",
            json!({ "summary": "Restyle the accent colour" }),
        )]),
    ]
}

#[tokio::test]
async fn a_scripted_agent_is_run_scored_and_stored_and_the_card_warns() {
    let main = common::main_pool("eval_runner").await;
    let tmp = tempfile::tempdir().unwrap();
    let tasks = tmp.path().join("tasks");
    for (id, accent_check) in [("01-green", "#0b6e4f"), ("02-also-green", "#0b6e4f")] {
        let dir = tasks.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hidden.txt"), "hidden").unwrap();
        std::fs::write(
            dir.join("task.toml"),
            format!(
                r##"
title = "Restyle"
base = "empty"
prompt = "Make the accent colour {accent_check}."

[[hidden]]
from = "hidden.txt"
to = "docs/hidden.txt"

[[check]]
kind = "status"
is = "ready"

[[check]]
kind = "gate_green"

[[check]]
kind = "hidden"

[[check]]
kind = "contains"
paths = ["themes/**"]
text = "{accent_check}"

[[check]]
kind = "only_changed"
paths = ["themes/**"]

[[check]]
kind = "tool_not_used"
tools = ["deps_add"]
"##
            ),
        )
        .unwrap();
    }
    let tasks = eval::load_tasks(&tasks).unwrap();
    // The second time, the scripted agent picks the wrong colour.
    let mut script = restyle("#0b6e4f");
    script.extend(restyle("#ff00ff"));
    let llm = Arc::new(Provider::Scripted(Scripted::new(script)));
    let runner = Runner {
        repo: common::repo_root(),
        database_url: common::database_url(),
        backend: Arc::new(PassingSandbox {
            target: tmp.path().join("target"),
        }),
        checks: ChecksConfig {
            artifacts_dir: tmp.path().join("artifacts"),
            step_timeout: Duration::from_secs(30),
            test_host: None,
            migrations: None,
            cargo_deny: false,
            gitleaks: false,
            warm_base: false,
            mirror: None,
            perf: None,
        },
        agent: AgentService {
            llm: llm.clone(),
            config: AgentConfig::default(),
            preview: None,
        },
        work: tmp.path().join("work"),
        keep: false,
    };
    let report = runner.run(&tasks).await;
    let first = &report.tasks[0];
    assert!(first.passed, "{}", report.summary());
    assert_eq!(first.status, "ready");
    assert_eq!(first.tool_calls, 4, "{first:?}");
    assert!(first.checks.iter().all(|c| c.passed));
    let second = &report.tasks[1];
    assert!(!second.passed);
    let failed: Vec<&str> = second
        .checks
        .iter()
        .filter(|c| !c.passed)
        .map(|c| c.check.as_str())
        .collect();
    assert_eq!(
        failed,
        ["has \"#0b6e4f\" in themes/**"],
        "{}",
        report.summary()
    );
    assert_eq!((report.passed, report.total), (1, 2));
    assert_eq!(report.score, 0.5);
    assert!(report.summary().contains("1/2 tasks (50%)"));
    // Each task's site and schema are gone.
    assert_eq!(
        std::fs::read_dir(tmp.path().join("work")).unwrap().count(),
        0
    );

    // Stored, and the card of a change by that model warns.
    eval::store(&main, &report).await.unwrap();
    let score = cms_core::agent::model_score(&main, &report.model)
        .await
        .unwrap();
    assert_eq!(score["score"], 0.5);
    assert_eq!(score["warn"], true);
    assert_eq!(
        (score["passed"].clone(), score["total"].clone()),
        (json!(1), json!(2))
    );
    let unscored = cms_core::agent::model_score(&main, "never-evaluated")
        .await
        .unwrap();
    assert_eq!(unscored["score"], Value::Null);
    assert_eq!(unscored["warn"], true);
    let mut better = report.clone();
    better.passed = 9;
    better.total = 10;
    eval::store(&main, &better).await.unwrap();
    let score = cms_core::agent::model_score(&main, &report.model)
        .await
        .unwrap();
    assert_eq!(score["warn"], false, "{score}");
}
