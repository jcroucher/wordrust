//! `builder`: the builder service, a checks CLI, and the sandbox agent.

use std::process::ExitCode;

use anyhow::Context;
use builder::config::BuilderConfig;
use builder::sandbox::agent::{self, AgentConfig};
use builder::service::Builder;
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    version,
    about = "The wordrust builder: site repo, sandbox jobs, checks, previews, merges"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Consume builder jobs from the queue (the `builder` service).
    Serve,
    /// Run the checks gate for an open change request and print the report.
    Checks { change_request: String },
    /// Sync the crate mirror with the allow-list now and print what changed.
    MirrorSync,
    /// The agent eval (E12-15).
    Eval {
        #[command(subcommand)]
        command: EvalCommand,
    },
    /// Run the sandbox agent (inside the `sandbox` container).
    SandboxAgent {
        #[arg(long, env = "SANDBOX_BIND", default_value = "0.0.0.0:7070")]
        bind: String,
    },
}

#[derive(Debug, Subcommand)]
enum EvalCommand {
    /// Run the eval tasks against a model, print the score and store it in
    /// `ai_eval_runs`. The provider, key and base URL come from `CMS_LLM_*`
    /// unless given here.
    Run {
        /// The model to score (`CMS_LLM_MODEL` otherwise).
        #[arg(long)]
        model: Option<String>,
        /// `anthropic`, `openai` or `openai-compatible` (`CMS_LLM_PROVIDER` otherwise).
        #[arg(long)]
        provider: Option<String>,
        /// For `openai-compatible`: the server, e.g. `http://localhost:11434/v1`.
        #[arg(long)]
        base_url: Option<String>,
        /// Run only these tasks (directory names, or their `NN` prefixes).
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// The task directory.
        #[arg(long, default_value = "crates/builder/eval/tasks")]
        tasks: std::path::PathBuf,
        /// The wordrust checkout (templates, themes, schemas, examples, SDK).
        #[arg(long, default_value = ".")]
        repo: std::path::PathBuf,
        /// A database the eval may create a schema per task in
        /// (`BUILDER_EVAL_DATABASE_URL`, else the preview database).
        #[arg(long, env = "BUILDER_EVAL_DATABASE_URL")]
        database_url: Option<String>,
        /// Hosted providers bill every task (a run is tens of model calls per
        /// task); this says the owner approved the spend.
        #[arg(long)]
        i_approve_spend: bool,
        /// Keep each task's site and database schema.
        #[arg(long)]
        keep: bool,
        /// Print the score without storing it.
        #[arg(long)]
        no_store: bool,
        /// Also write the full report (JSON) here.
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("builder: {e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    match cli.command {
        Command::SandboxAgent { bind } => {
            let config = AgentConfig::default();
            let seeded = tokio::task::spawn_blocking({
                let config = config.clone();
                move || agent::seed_registry(&config)
            })
            .await??;
            tracing::info!(files = seeded, "seeded the crate cache");
            let listener = tokio::net::TcpListener::bind(&bind)
                .await
                .with_context(|| format!("binding {bind}"))?;
            tracing::info!(%bind, "sandbox agent listening");
            axum::serve(listener, agent::router(config))
                .with_graceful_shutdown(cms_core::server::shutdown_signal())
                .await?;
            Ok(())
        }
        Command::Serve => {
            let builder = open().await?;
            let mut agent = builder::agent::AgentService::from_env()?;
            if let Some(a) = &mut agent {
                local_sdk_docs(a)?;
            }
            let agent = agent.map(std::sync::Arc::new);
            match &agent {
                Some(a) => {
                    tracing::info!(provider = a.llm.name(), model = %a.llm.model(), "AI agent on")
                }
                None => tracing::info!("AI agent off (set CMS_LLM_PROVIDER)"),
            }
            let (stop, rx) = tokio::sync::watch::channel(false);
            let handle = tokio::spawn(builder.run_with_agent(agent, rx));
            cms_core::server::shutdown_signal().await;
            let _ = stop.send(true);
            let _ = handle.await;
            Ok(())
        }
        Command::Eval {
            command:
                EvalCommand::Run {
                    model,
                    provider,
                    base_url,
                    only,
                    tasks,
                    repo,
                    database_url,
                    i_approve_spend,
                    keep,
                    no_store,
                    out,
                },
        } => {
            let overrides = [
                ("CMS_LLM_MODEL", model),
                ("CMS_LLM_PROVIDER", provider),
                ("CMS_LLM_BASE_URL", base_url),
            ];
            let get = |k: &str| {
                overrides
                    .iter()
                    .find(|(name, v)| *name == k && v.is_some())
                    .and_then(|(_, v)| v.clone())
                    .or_else(|| std::env::var(k).ok())
            };
            let llm_config = cms_llm::ProviderConfig::from_lookup(get)?;
            if builder::eval::spends_money(&llm_config) && !i_approve_spend {
                anyhow::bail!(
                    "{} is a paid provider: the eval makes tens of model calls per task. \
                     Pass --i-approve-spend once the owner has approved the cost.",
                    llm_config.kind.as_deref().unwrap_or("this")
                );
            }
            let repo = repo.canonicalize().context("--repo")?;
            let mut agent = builder::agent::AgentService::from_lookup(get)?
                .context("no provider: set --provider or CMS_LLM_PROVIDER")?;
            let config = BuilderConfig::from_env()?;
            if get("BUILDER_SANDBOX_SDK_PATH").is_none()
                && matches!(config.sandbox, builder::config::SandboxKind::LocalUnsafeDev)
            {
                agent.config.sdk_path = repo.join("crates/cms-sdk").display().to_string();
            }
            let mut all = builder::eval::load_tasks(&repo.join(&tasks))?;
            if !only.is_empty() {
                all.retain(|t| {
                    only.iter()
                        .any(|o| t.id == *o || t.id.split('-').next() == Some(o.as_str()))
                });
                anyhow::ensure!(!all.is_empty(), "--only matched no task");
            }
            let work = config.data_root().root().join("cache/eval");
            std::fs::create_dir_all(&work)?;
            if get("BUILDER_SDK_DOCS").is_none() {
                agent.config.sdk_docs = Some(sdk_bundle(&repo, &work)?);
            }
            let runner = builder::eval::run::Runner {
                repo,
                database_url: database_url.unwrap_or_else(|| config.preview_database_url.clone()),
                backend: config.backend()?,
                checks: config.checks(),
                agent,
                work,
                keep,
            };
            let report = runner.run(&all).await;
            print!("{}", report.summary());
            if let Some(path) = out {
                std::fs::write(&path, serde_json::to_vec_pretty(&report)?)?;
            }
            if !no_store {
                let pool = cms_core::db::connect(&config.database_url).await?;
                let id = builder::eval::store(&pool, &report).await?;
                println!("stored as eval run {id}");
            }
            Ok(())
        }
        Command::MirrorSync => {
            let builder = open().await?;
            let report = builder.sync_mirror().await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Command::Checks { change_request } => {
            let builder = open().await?;
            let report = builder.run_checks(&change_request).await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            if report.ok {
                Ok(())
            } else {
                anyhow::bail!("the checks failed")
            }
        }
    }
}

/// The SDK docs bundle from a checkout (`SDK.md` and the guest WIT), as the
/// builder image ships it: in a new directory under the eval's own `work`
/// (not the shared temp dir, where a guessable name could be planted first).
/// The SDK reference the agent writes modules from lives in the image
/// (`/opt/wordrust/sdk`). On the local backend, run from a checkout, it comes
/// from the repo instead, as for `eval run`; without it the agent would plan
/// and write modules with no SDK reference at all.
fn local_sdk_docs(agent: &mut builder::agent::AgentService) -> anyhow::Result<()> {
    let has_docs = |a: &builder::agent::AgentService| {
        a.config
            .sdk_docs
            .as_ref()
            .is_some_and(|d| d.join("SDK.md").is_file())
    };
    if has_docs(agent) {
        return Ok(());
    }
    let config = BuilderConfig::from_env()?;
    let repo = std::env::current_dir()?;
    if std::env::var_os("BUILDER_SDK_DOCS").is_none()
        && matches!(config.sandbox, builder::config::SandboxKind::LocalUnsafeDev)
        && repo.join("crates/cms-sdk/SDK.md").is_file()
    {
        // Rebuilt at every start, so it's the checkout's current SDK.
        let work = config.data_root().root().join("cache/sdk-docs");
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work)?;
        agent.config.sdk_docs = Some(sdk_bundle(&repo, &work)?);
        if std::env::var_os("BUILDER_SANDBOX_SDK_PATH").is_none() {
            agent.config.sdk_path = repo.join("crates/cms-sdk").display().to_string();
        }
        tracing::info!(docs = ?agent.config.sdk_docs, "SDK reference from the checkout");
        return Ok(());
    }
    tracing::warn!(
        docs = ?agent.config.sdk_docs,
        "no SDK reference (SDK.md) there: the agent can't write module code; set BUILDER_SDK_DOCS"
    );
    Ok(())
}

fn sdk_bundle(
    repo: &std::path::Path,
    work: &std::path::Path,
) -> anyhow::Result<std::path::PathBuf> {
    let dir = work.join(format!("sdk-{}", uuid::Uuid::now_v7().simple()));
    // `create_dir` fails if it exists: never reuse one.
    std::fs::create_dir(&dir)?;
    std::fs::copy(repo.join("crates/cms-sdk/SDK.md"), dir.join("SDK.md"))?;
    std::fs::copy(repo.join("wit/guest.wit"), dir.join("guest.wit"))?;
    Ok(dir)
}

async fn open() -> anyhow::Result<Builder> {
    let config = BuilderConfig::from_env()?;
    let pool = cms_core::db::connect(&config.database_url).await?;
    let root = config.data_root();
    Ok(Builder {
        pool,
        site: root.site(),
        releases: root.releases(),
        core_schemas: config.core_schemas.clone(),
        preview_database_url: config.preview_database_url.clone(),
        backend: config.backend()?,
        checks: config.checks(),
        masked_preview: config.masked_preview_rows,
    })
}
