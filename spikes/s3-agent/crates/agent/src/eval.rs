//! E00-10 eval: one run = fresh worktree from the template → agent → hidden checks.
//!
//! Hidden checks (the agent never sees them):
//! 1. native: `eval/hidden/hidden_rsvp.rs` copied into the module's `tests/` and run
//!    in the sandbox (RSVP record + confirmation job; full event rejected and nothing
//!    written; anonymous and missing event rejected);
//! 2. wasm: the module is built in the sandbox and the trusted `s3-host rsvp-check`
//!    runs it in Wasmtime against Postgres: 50 concurrent RSVPs vs capacity 10.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::sandbox::{Job, JobKind, Sandbox, mirror};
use crate::transcript::{Status, Transcript};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResult {
    pub run: String,
    pub provider: String,
    pub model: String,
    pub status: Status,
    pub pass: bool,
    pub failure: Option<String>,
    pub iterations: u32,
    pub turns: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_usd: Option<f64>,
    pub agent_seconds: f64,
    pub warm_build_seconds: Option<f64>,
    pub hidden_native: bool,
    pub hidden_wasm: bool,
    pub hidden_wasm_report: serde_json::Value,
}

/// Fresh copy of the template (no `target/`).
pub fn prepare_worktree(template: &Path, run_dir: &Path) -> std::io::Result<PathBuf> {
    let wt = run_dir.join("worktree");
    if wt.exists() {
        std::fs::remove_dir_all(&wt)?;
    }
    mirror(template, &wt)?;
    Ok(wt)
}

pub struct Hidden {
    pub tests: PathBuf,
    pub host_bin: PathBuf,
}

pub async fn hidden_checks<S: Sandbox>(
    sandbox: &S,
    worktree: &Path,
    hidden: &Hidden,
) -> (bool, String, bool, serde_json::Value, Option<f64>) {
    let module = "events".to_string();
    let tests_dir = worktree.join("modules/events/tests");
    std::fs::create_dir_all(&tests_dir).ok();
    std::fs::copy(&hidden.tests, tests_dir.join("hidden_rsvp.rs")).ok();
    let native = sandbox
        .run(&Job {
            worktree: worktree.to_path_buf(),
            kind: JobKind::Test {
                module: module.clone(),
            },
            timeout: Duration::from_secs(600),
        })
        .await;
    let (native_ok, native_out) = match native {
        Ok(o) => (o.success, o.output),
        Err(e) => (false, e.to_string()),
    };
    std::fs::remove_file(tests_dir.join("hidden_rsvp.rs")).ok();

    let build = sandbox
        .run(&Job {
            worktree: worktree.to_path_buf(),
            kind: JobKind::Build {
                module: module.clone(),
            },
            timeout: Duration::from_secs(600),
        })
        .await;
    let wasm = sandbox
        .target_dir()
        .join("wasm32-wasip2/release/events.wasm");
    let (wasm_ok, report) = match build {
        Ok(o) if o.success => {
            let out = tokio::process::Command::new(&hidden.host_bin)
                .args(["rsvp-check", "--wasm"])
                .arg(&wasm)
                .arg("--module-toml")
                .arg(worktree.join("modules/events/module.toml"))
                .output()
                .await;
            match out {
                Ok(o) => {
                    let r: serde_json::Value = serde_json::from_slice(&o.stdout)
                        .unwrap_or_else(|_| serde_json::json!({"pass": false, "raw": String::from_utf8_lossy(&o.stdout)}));
                    (o.status.success(), r)
                }
                Err(e) => (
                    false,
                    serde_json::json!({"pass": false, "error": e.to_string()}),
                ),
            }
        }
        Ok(o) => (
            false,
            serde_json::json!({"pass": false, "build_failed": o.output}),
        ),
        Err(e) => (
            false,
            serde_json::json!({"pass": false, "error": e.to_string()}),
        ),
    };

    // Warm incremental build: touch the module and rebuild (S3 gate ≤ 10 s).
    let warm = if wasm_ok {
        let lib = worktree.join("modules/events/src/lib.rs");
        if let Ok(f) = std::fs::File::options().append(true).open(&lib) {
            f.set_modified(std::time::SystemTime::now()).ok();
        }
        let t = Instant::now();
        let r = sandbox
            .run(&Job {
                worktree: worktree.to_path_buf(),
                kind: JobKind::Build { module },
                timeout: Duration::from_secs(600),
            })
            .await;
        r.ok()
            .filter(|o| o.success)
            .map(|_| t.elapsed().as_secs_f64())
    } else {
        None
    };
    (native_ok, native_out, wasm_ok, report, warm)
}

pub fn classify(
    t: &Transcript,
    native_ok: bool,
    wasm_ok: bool,
    report: &serde_json::Value,
) -> Option<String> {
    let f = match t.status {
        Status::Refused => "refused",
        Status::LlmError => "llm_error",
        Status::SandboxError => "sandbox_error",
        Status::IterationCap if !(native_ok && wasm_ok) => "iteration_cap",
        Status::TurnCap if !(native_ok && wasm_ok) => "turn_cap",
        _ if report.get("build_failed").is_some() => "compile_error",
        _ if !native_ok => "hidden_native_failed",
        _ if !wasm_ok && report["rsvps_stored"].as_i64().is_some_and(|n| n > 10) => {
            "overbooked_under_concurrency"
        }
        _ if !wasm_ok => "hidden_wasm_failed",
        _ if t.iterations > 8 => "over_iteration_budget",
        _ => return None,
    };
    Some(f.into())
}

pub fn report(results: &[RunResult]) -> String {
    let n = results.len();
    let passed = results.iter().filter(|r| r.pass).count();
    let mut s = String::new();
    s.push_str(&format!(
        "## S3 eval: {passed}/{n} passed ({:.0}%)\n\n",
        100.0 * passed as f64 / n.max(1) as f64
    ));
    s.push_str("| Run | Model | Pass | Failure | Iterations | Turns | Input tok | Cache read | Output tok | Cost $ | Agent s | Warm build s |\n");
    s.push_str("|---|---|---|---|---|---|---|---|---|---|---|---|\n");
    for r in results {
        s.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {:.0} | {} |\n",
            r.run,
            r.model,
            if r.pass { "yes" } else { "no" },
            r.failure.as_deref().unwrap_or("-"),
            r.iterations,
            r.turns,
            r.input_tokens,
            r.cache_read_tokens,
            r.output_tokens,
            r.cost_usd.map(|c| format!("{c:.2}")).unwrap_or("-".into()),
            r.agent_seconds,
            r.warm_build_seconds
                .map(|w| format!("{w:.1}"))
                .unwrap_or("-".into()),
        ));
    }
    let mut tax: std::collections::BTreeMap<&str, usize> = Default::default();
    for r in results {
        *tax.entry(r.failure.as_deref().unwrap_or("pass"))
            .or_default() += 1;
    }
    s.push_str("\n**Failure taxonomy:** ");
    s.push_str(
        &tax.iter()
            .map(|(k, v)| format!("{k} {v}"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    let total: f64 = results.iter().filter_map(|r| r.cost_usd).sum::<f64>() + 0.0;
    let iters: Vec<u32> = results
        .iter()
        .filter(|r| r.pass)
        .map(|r| r.iterations)
        .collect();
    s.push_str(&format!(
        "\n\n**Total cost:** ${total:.2}. **Iterations on passing runs:** {iters:?}.\n"
    ));
    s.push_str(&format!(
        "\n**Gate (≥ 70% of runs pass within 8 iterations; warm build ≤ 10 s):** {}\n",
        if passed * 10 >= n * 7
            && results
                .iter()
                .filter(|r| r.pass)
                .all(|r| r.iterations <= 8 && r.warm_build_seconds.is_some_and(|w| w <= 10.0))
        {
            "PASS"
        } else {
            "FAIL"
        }
    ));
    s
}
