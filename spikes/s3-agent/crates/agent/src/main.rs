//! `s3-agent`: run the constrained agent on a worktree, or run/report the S3 eval.

use std::path::PathBuf;
use std::time::Instant;

use clap::{Parser, Subcommand, ValueEnum};
use cms_llm::{
    Provider, anthropic::Anthropic, openai::OpenAiCompat, openai_responses::OpenAiResponses,
    replay::Replay,
};
use s3_agent::agent::{self, Config};
use s3_agent::eval::{self, Hidden, RunResult};
use s3_agent::sandbox::{Docker, LocalUnsafeDev, Sandbox};

#[derive(Clone, Copy, ValueEnum)]
enum ProviderKind {
    Anthropic,
    Openai,
    Ollama,
    Replay,
}

#[derive(Clone, Copy, ValueEnum, PartialEq)]
enum SandboxKind {
    Docker,
    LocalUnsafeDev,
}

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args, Clone)]
struct Common {
    #[arg(long, value_enum)]
    provider: ProviderKind,
    #[arg(long)]
    model: Option<String>,
    /// Recorded transcript or response list (provider = replay).
    #[arg(long)]
    replay: Option<PathBuf>,
    /// Base URL for Ollama / vLLM.
    #[arg(long, default_value = "http://localhost:11434/v1")]
    base_url: String,
    #[arg(long, value_enum, default_value_t = SandboxKind::Docker)]
    sandbox: SandboxKind,
    #[arg(long, default_value = "eval/.cache")]
    cache: PathBuf,
    #[arg(long, default_value = "crates/cms-sdk/SDK.md")]
    sdk_docs: PathBuf,
    #[arg(long, default_value_t = 8)]
    max_iterations: u32,
}

#[derive(Subcommand)]
enum Cmd {
    /// One agent run on an existing worktree.
    Run {
        #[command(flatten)]
        c: Common,
        #[arg(long)]
        worktree: PathBuf,
        #[arg(long)]
        task: PathBuf,
        #[arg(long)]
        transcript: PathBuf,
    },
    /// One eval run: fresh worktree, agent, hidden checks, result.json.
    EvalRun {
        #[command(flatten)]
        c: Common,
        #[arg(long)]
        run_dir: PathBuf,
        #[arg(long, default_value = "eval/.cache/template")]
        template: PathBuf,
        #[arg(long, default_value = "eval/task.md")]
        task: PathBuf,
        #[arg(long, default_value = "eval/hidden/hidden_rsvp.rs")]
        hidden_tests: PathBuf,
        #[arg(long, default_value = "target/release/s3-host")]
        host_bin: PathBuf,
    },
    /// Aggregate result.json files under a directory into a Markdown table.
    EvalReport {
        #[arg(long)]
        runs: PathBuf,
    },
}

fn provider(c: &Common) -> Result<Provider, String> {
    Ok(match c.provider {
        ProviderKind::Anthropic => {
            Provider::Anthropic(Anthropic::from_env(c.model.as_deref()).map_err(|e| e.to_string())?)
        }
        ProviderKind::Openai => Provider::OpenAi(
            OpenAiResponses::from_env(c.model.as_deref()).map_err(|e| e.to_string())?,
        ),
        ProviderKind::Ollama => Provider::OpenAiCompat(OpenAiCompat::local(
            &c.base_url,
            c.model.as_deref().unwrap_or("qwen3-coder"),
        )),
        ProviderKind::Replay => {
            let p = c
                .replay
                .as_ref()
                .ok_or("--replay is required for provider replay")?;
            Provider::Replay(
                Replay::from_json(&std::fs::read_to_string(p).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?,
            )
        }
    })
}

enum AnySandbox {
    Docker(Docker),
    Local(LocalUnsafeDev),
}

fn sandbox(c: &Common) -> Result<AnySandbox, String> {
    let cache = std::path::absolute(&c.cache).map_err(|e| e.to_string())?;
    Ok(match c.sandbox {
        SandboxKind::Docker => AnySandbox::Docker(Docker {
            image: std::env::var("S3_SANDBOX_IMAGE")
                .unwrap_or_else(|_| "wordrust/s3-sandbox:dev".into()),
            target_cache: cache.join("target"),
            cargo_registry: PathBuf::from(std::env::var("HOME").unwrap_or_default())
                .join(".cargo/registry"),
        }),
        SandboxKind::LocalUnsafeDev => {
            eprintln!(
                "WARNING: local-unsafe-dev runs model-written build scripts and tests on this machine (dev only)."
            );
            AnySandbox::Local(LocalUnsafeDev::new(&cache)?)
        }
    })
}

macro_rules! with_sandbox {
    ($sb:expr, |$s:ident| $body:expr) => {
        match $sb {
            AnySandbox::Docker($s) => $body,
            AnySandbox::Local($s) => $body,
        }
    };
}

async fn run_agent<S: Sandbox>(
    p: &Provider,
    s: &S,
    c: &Common,
    worktree: &std::path::Path,
    task: &str,
) -> s3_agent::transcript::Transcript {
    let docs = std::fs::read_to_string(&c.sdk_docs).unwrap_or_default();
    let system = agent::system_prompt(&docs, &agent::repo_map(worktree));
    let cfg = Config {
        max_iterations: c.max_iterations,
        ..Config::default()
    };
    agent::run(p, s, worktree, &system, task, &cfg, |e| eprintln!("{e}")).await
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match real_main().await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn real_main() -> Result<std::process::ExitCode, String> {
    match Cli::parse().cmd {
        Cmd::Run {
            c,
            worktree,
            task,
            transcript,
        } => {
            let p = provider(&c)?;
            let sb = sandbox(&c)?;
            let task = std::fs::read_to_string(task).map_err(|e| e.to_string())?;
            let t = with_sandbox!(&sb, |s| run_agent(&p, s, &c, &worktree, &task).await);
            t.save(&transcript).map_err(|e| e.to_string())?;
            println!(
                "{:?} after {} iterations, {} turns",
                t.status,
                t.iterations,
                t.turns.len()
            );
            Ok(std::process::ExitCode::SUCCESS)
        }
        Cmd::EvalRun {
            c,
            run_dir,
            template,
            task,
            hidden_tests,
            host_bin,
        } => {
            let p = provider(&c)?;
            let sb = sandbox(&c)?;
            let task_text = std::fs::read_to_string(&task).map_err(|e| e.to_string())?;
            let wt = eval::prepare_worktree(&template, &run_dir).map_err(|e| e.to_string())?;
            let started = Instant::now();
            let t = with_sandbox!(&sb, |s| run_agent(&p, s, &c, &wt, &task_text).await);
            let agent_seconds = started.elapsed().as_secs_f64();
            t.save(&run_dir.join("transcript.json"))
                .map_err(|e| e.to_string())?;
            let hidden = Hidden {
                tests: hidden_tests,
                host_bin: std::path::absolute(host_bin).map_err(|e| e.to_string())?,
            };
            let (native_ok, native_out, wasm_ok, report, warm) =
                with_sandbox!(&sb, |s| eval::hidden_checks(s, &wt, &hidden).await);
            std::fs::write(run_dir.join("hidden_native.txt"), &native_out).ok();
            let failure = eval::classify(&t, native_ok, wasm_ok, &report);
            let r = RunResult {
                run: run_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                provider: t.provider.clone(),
                model: t.model.clone(),
                status: t.status.clone(),
                pass: failure.is_none(),
                failure,
                iterations: t.iterations,
                turns: t.turns.len(),
                input_tokens: t.usage.input_tokens,
                output_tokens: t.usage.output_tokens,
                cache_read_tokens: t.usage.cache_read_tokens,
                cache_write_tokens: t.usage.cache_write_tokens,
                cost_usd: t.cost_usd,
                agent_seconds,
                warm_build_seconds: warm,
                hidden_native: native_ok,
                hidden_wasm: wasm_ok,
                hidden_wasm_report: report,
            };
            std::fs::write(
                run_dir.join("result.json"),
                serde_json::to_vec_pretty(&r).unwrap(),
            )
            .map_err(|e| e.to_string())?;
            println!("{}", serde_json::to_string(&r).unwrap());
            Ok(if r.pass {
                std::process::ExitCode::SUCCESS
            } else {
                std::process::ExitCode::FAILURE
            })
        }
        Cmd::EvalReport { runs } => {
            let mut results = Vec::new();
            for e in walkdir::WalkDir::new(&runs)
                .sort_by_file_name()
                .into_iter()
                .filter_map(|e| e.ok())
            {
                if e.file_name() == "result.json" {
                    let r: RunResult = serde_json::from_slice(
                        &std::fs::read(e.path()).map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?;
                    results.push(r);
                }
            }
            let md = eval::report(&results);
            std::fs::write(runs.join("report.md"), &md).map_err(|e| e.to_string())?;
            println!("{md}");
            Ok(std::process::ExitCode::SUCCESS)
        }
    }
}
