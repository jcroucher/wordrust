//! Runs eval tasks: a fresh site repo and database per task, the real
//! builder and agent, a scripted "human" that approves plans and answers
//! questions, then the checks.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use cms_core::agent as cra;
use cms_core::auth::{AuthUser, Role};
use cms_core::jobs::{BuilderJobQueue, JobQueue};
use cms_core::{AppState, Config, users};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::{Base, Check, DEFAULT_ANSWER, EvalReport, Finished, Source, Task, TaskResult};
use crate::agent::AgentService;
use crate::checks::ChecksConfig;
use crate::sandbox::SandboxBackend;
use crate::service::{Builder, BuilderJob};
use crate::worktree::{Author, SiteRepo};

/// Human rounds (approvals, answers) before the runner gives up on a task.
const MAX_ROUNDS: usize = 12;

pub struct Runner {
    /// A wordrust checkout: `templates/site`, `themes/default`, `schemas`,
    /// `examples/` and `crates/cms-sdk`.
    pub repo: PathBuf,
    /// A database the runner may create (and drop) schemas in, one per task:
    /// each task's "production".
    pub database_url: String,
    pub backend: Arc<dyn SandboxBackend>,
    /// The gate's settings; each task gets its own artifacts and base site.
    pub checks: ChecksConfig,
    pub agent: AgentService,
    /// Scratch space for the tasks' sites.
    pub work: PathBuf,
    /// Keep each task's site and schema for a look afterwards.
    pub keep: bool,
}

impl Runner {
    pub async fn run(&self, tasks: &[Task]) -> EvalReport {
        let started_at = chrono::Utc::now();
        let started = Instant::now();
        let mut results = Vec::new();
        for task in tasks {
            tracing::info!(task = %task.id, "eval task");
            let r = self.run_task(task).await;
            tracing::info!(task = %task.id, passed = r.passed, "eval task done");
            results.push(r);
        }
        EvalReport::new(
            self.agent.llm.name(),
            &self.agent.llm.model(),
            started_at,
            started.elapsed().as_millis() as u64,
            results,
        )
    }

    pub async fn run_task(&self, task: &Task) -> TaskResult {
        let started = Instant::now();
        let mut result = TaskResult {
            id: task.id.clone(),
            title: task.title.clone(),
            passed: false,
            checks: Vec::new(),
            status: String::new(),
            failure: None,
            error: None,
            turns: 0,
            iterations: 0,
            tool_calls: 0,
            input_tokens: 0,
            output_tokens: 0,
            cost_micros: None,
            duration_ms: 0,
        };
        let tag = uuid::Uuid::now_v7().simple().to_string();
        let dir = self.work.join(format!("{}-{tag}", task.id));
        let schema = format!("eval_{tag}");
        if let Err(e) = self.attempt(task, &dir, &schema, &mut result).await {
            result.error = Some(format!("{e:#}"));
            result.passed = false;
        }
        if !self.keep {
            let _ = std::fs::remove_dir_all(&dir);
            if let Err(e) = self.drop_schema(&schema).await {
                tracing::warn!(%schema, error = %e, "couldn't drop the eval schema");
            }
        }
        result.duration_ms = started.elapsed().as_millis() as u64;
        result
    }

    async fn attempt(
        &self,
        task: &Task,
        dir: &Path,
        schema: &str,
        result: &mut TaskResult,
    ) -> anyhow::Result<()> {
        std::fs::create_dir_all(dir)?;
        let site = self.site(task, dir)?;
        let base = SiteRepo::open(&site)?.main_head()?;
        let pool = self.scratch_pool(schema).await?;
        let types = cms_core::types::TypeRegistry::load(&self.repo.join("schemas"))?;
        cms_core::db::migrate(&pool, &types).await?;
        {
            let mut conn = pool.acquire().await?;
            cms_core::remote::set_trusted_main(&mut conn, &base, None, "eval setup").await?;
        }
        let config = Config {
            data_dir: dir.to_path_buf(),
            base_url: "http://eval.invalid".into(),
            schemas_dir: self.repo.join("schemas"),
            admin_dir: dir.join("no-admin"),
            ..Config::default()
        };
        let state = AppState::new(config, pool.clone(), types);
        let admin = users::create(
            &pool,
            users::NewUser {
                email: "owner@eval.invalid",
                display_name: "Site Owner",
                role: Role::Admin,
                password: None,
            },
        )
        .await?;
        let human = AuthUser {
            id: admin.id,
            email: admin.email.clone(),
            display_name: admin.display_name.clone(),
            role: Role::Admin,
            csrf_token: String::new(),
            session_id: String::new(),
            stepped_up_at: None,
        };
        if let Some(sql) = &task.seed_sql {
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()))
                .execute(&pool)
                .await
                .context("the task's seed SQL")?;
        }
        let mut checks = self.checks.clone();
        checks.artifacts_dir = dir.join("artifacts");
        if let Some(m) = &mut checks.migrations {
            m.base_site = site.clone();
            m.clone = None;
        }
        let builder = Builder {
            pool: pool.clone(),
            site: site.clone(),
            releases: state.config.data_root().releases(),
            core_schemas: self.repo.join("schemas"),
            preview_database_url: self.database_url.clone(),
            backend: self.backend.clone(),
            checks,
            masked_preview: None,
        };

        let cr = match task.source {
            Source::Chat => cra::create_from_chat(&state, &human, &task.prompt).await,
            Source::Mcp => cra::create_from_mcp(&state, human.id, Role::Admin, &task.prompt).await,
        }
        .map_err(|e| anyhow::anyhow!("creating the change request: {e}"))?
        .id;
        self.drive(task, &state, &builder, &human, &cr).await?;

        let row = cra::get(&pool, &cr).await?.context("the change request")?;
        result.status = row.status.clone();
        result.failure = row.failure.clone();
        let mut finished = Finished {
            status: row.status,
            ..Finished::default()
        };
        if let Some(run) = cra::run_for(&pool, &cr).await? {
            result.turns = run.turns;
            result.iterations = run.iterations;
            finished.tools = super::tool_calls(&serde_json::json!([run.messages.0, run.partial.0]));
            result.tool_calls = finished.tools.len();
        }
        let usage: (Option<i64>, Option<i64>, Option<i64>, i64, i64) = sqlx::query_as(
            "SELECT sum(input_tokens + cache_read_tokens + cache_write_tokens)::bigint,
                    sum(output_tokens)::bigint, sum(cost_micros)::bigint,
                    count(*), count(cost_micros)
               FROM ai_usage WHERE change_request_id = $1",
        )
        .bind(&cr)
        .fetch_one(&pool)
        .await?;
        result.input_tokens = usage.0.unwrap_or(0);
        result.output_tokens = usage.1.unwrap_or(0);
        // Unknown when any call had no price.
        result.cost_micros = (usage.3 == usage.4).then(|| usage.2.unwrap_or(0));

        let repo = SiteRepo::open(&site)?;
        if let Ok(wt) = repo.worktree(&cr) {
            if wt.is_dirty()? {
                wt.commit("Eval: what the agent left", &Author::builder())?;
            }
            let head = wt.head()?;
            finished.gate_green = builder.green_report(&cr, &head).await?.is_some();
            finished.changed = wt
                .changed_files(&base)?
                .into_iter()
                .map(|c| c.path)
                .collect();
            finished.diff_lines = super::diff_lines(&wt.patch(&base)?);
            if task.checks.iter().any(|c| matches!(c, Check::Hidden)) {
                finished.hidden = Some(self.hidden(task, &builder, &wt.path, dir).await?);
            }
            finished.worktree = Some(wt.path.clone());
        }
        result.checks = super::evaluate(&task.checks, &finished);
        result.passed = result.checks.iter().all(|c| c.passed);
        Ok(())
    }

    /// Plays the human: runs the builder's queue (agent turns, checks,
    /// previews), approves each plan, answers each question, and stops when
    /// the change waits for review, fails, or stalls.
    async fn drive(
        &self,
        task: &Task,
        state: &AppState,
        builder: &Builder,
        human: &AuthUser,
        cr: &str,
    ) -> anyhow::Result<()> {
        let mut answers = task.answers.iter();
        for _ in 0..MAX_ROUNDS {
            self.drain(builder).await?;
            let row = cra::get(&state.pool, cr)
                .await?
                .context("the change request")?;
            if matches!(row.status.as_str(), "failed" | "discarded" | "ready") {
                return Ok(());
            }
            let pending = cra::run_for(&state.pool, cr)
                .await?
                .and_then(|r| r.pending)
                .map(|p| p.0)
                .filter(|p| p.answer.is_none());
            let Some(p) = pending else {
                return Ok(());
            };
            let done = match p.kind.as_str() {
                "plan" => cra::approve_plan(state, human, cr, None).await,
                "questions" | "message" => {
                    let text = answers.next().map_or(DEFAULT_ANSWER, String::as_str);
                    cra::send_message(state, human, cr, text).await
                }
                // `review` (the change is `ready`), `budget_reached`: the run is over.
                _ => return Ok(()),
            };
            done.map_err(|e| anyhow::anyhow!("answering {}: {e}", p.kind))?;
        }
        Ok(())
    }

    /// Runs queued builder jobs until the queue is empty, as `builder serve`
    /// would.
    async fn drain(&self, builder: &Builder) -> anyhow::Result<()> {
        let queue = BuilderJobQueue {
            pool: builder.pool.clone(),
        };
        loop {
            let Some(job) = queue
                .claim("eval", Duration::from_secs(3600), 1)
                .await?
                .into_iter()
                .next()
            else {
                return Ok(());
            };
            let payload: BuilderJob = serde_json::from_slice(&job.payload)?;
            let outcome = match &payload {
                BuilderJob::Agent { change_request } => self
                    .agent
                    .advance(builder, change_request)
                    .await
                    .map(|o| tracing::debug!(?o, "agent")),
                other => builder.handle(other).await,
            };
            match outcome {
                Ok(()) => queue.complete(job.id, "eval").await?,
                Err(e) => {
                    tracing::warn!(job = %job.name, error = %e, "eval builder job failed");
                    // Not retried within the eval.
                    queue
                        .fail(&job, "eval", &format!("{e:#}"), Duration::from_secs(3600))
                        .await?
                }
            }
        }
    }

    /// The gate on a copy of the worktree with the task's hidden files.
    async fn hidden(
        &self,
        task: &Task,
        builder: &Builder,
        worktree: &Path,
        dir: &Path,
    ) -> anyhow::Result<(bool, String)> {
        let copy = dir.join("hidden");
        copy_tree(worktree, &copy)?;
        for h in &task.hidden {
            let content = std::fs::read_to_string(task.dir.join(&h.from))?;
            let modules = match &h.module_with {
                Some(text) => modules_with(&copy, text),
                None => vec!["events".to_string()],
            };
            if modules.is_empty() {
                return Ok((false, format!("no module declares {:?}", h.module_with)));
            }
            for m in modules {
                let to = copy.join(h.to.replace("{module}", &m));
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let text = match (h.append, std::fs::read_to_string(&to)) {
                    (true, Ok(existing)) => format!("{existing}\n{content}"),
                    _ => content.clone(),
                };
                std::fs::write(&to, text)?;
            }
        }
        let mut config = builder.checks.clone();
        config.artifacts_dir = dir.join("hidden-artifacts");
        // What the hidden tests add is behaviour; the agent's own run had the
        // supply-chain and perf steps.
        config.gitleaks = false;
        config.cargo_deny = false;
        config.perf = None;
        config.warm_base = false;
        let id = cms_core::releases::change_requests::new_id();
        let report =
            crate::checks::run(builder.backend.as_ref(), &id, &copy, "hidden", &config).await;
        let failed: Vec<String> = report
            .steps
            .iter()
            .filter(|s| s.status == crate::checks::StepStatus::Failed)
            .map(|s| {
                let what = match &s.module {
                    Some(m) => format!("{} ({m})", s.name),
                    None => s.name.clone(),
                };
                let first = s
                    .diagnostics
                    .iter()
                    .find(|d| d.level == "error")
                    .map(|d| d.message.clone())
                    .unwrap_or_else(|| s.summary.clone());
                format!("{what}: {}", first.chars().take(300).collect::<String>())
            })
            .collect();
        Ok((report.ok, failed.join("; ")))
    }

    /// The task's site repo: the base, the task's `setup/` over it, with
    /// `cms-sdk` where the sandbox's jobs find it, committed as the owner.
    fn site(&self, task: &Task, dir: &Path) -> anyhow::Result<PathBuf> {
        let site = dir.join("site");
        cms_core::site_repo::init(
            &site,
            &self.repo.join("templates/site"),
            &self.repo.join("themes/default"),
        )?;
        if task.base == Base::Events {
            let examples = self.repo.join("examples");
            copy_tree(
                &examples.join("modules/events"),
                &site.join("modules/events"),
            )?;
            copy_tree(&examples.join("site-types"), &site.join("site-types"))?;
            std::fs::copy(examples.join("Cargo.lock"), site.join("Cargo.lock"))?;
            std::fs::write(site.join("Cargo.toml"), WORKSPACE)?;
        }
        let setup = task.dir.join("setup");
        if setup.is_dir() {
            copy_tree(&setup, &site)?;
        }
        let sdk = &self.agent.config.sdk_path;
        for manifest in ["modules/events/Cargo.toml", "site-types/Cargo.toml"] {
            let path = site.join(manifest);
            if let Ok(text) = std::fs::read_to_string(&path) {
                let text = text
                    .replace("\"../../../crates/cms-sdk\"", &format!("\"{sdk}\""))
                    .replace("\"../../crates/cms-sdk\"", &format!("\"{sdk}\""));
                std::fs::write(&path, text)?;
            }
        }
        commit_all(&site, &format!("Eval task {}", task.id))?;
        Ok(site)
    }

    async fn scratch_pool(&self, schema: &str) -> anyhow::Result<PgPool> {
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(connect_options(&self.database_url)?)
            .await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}")))
            .execute(&admin)
            .await?;
        Ok(PgPoolOptions::new()
            .max_connections(8)
            .connect_with(connect_options(&self.database_url)?.options([("search_path", schema)]))
            .await?)
    }

    async fn drop_schema(&self, schema: &str) -> anyhow::Result<()> {
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(connect_options(&self.database_url)?)
            .await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP SCHEMA IF EXISTS {schema} CASCADE"
        )))
        .execute(&admin)
        .await?;
        Ok(())
    }
}

/// The site workspace for the events base, as an owner would set it up.
const WORKSPACE: &str = r#"[workspace]
resolver = "3"
members = ["modules/*", "site-types"]

[workspace.package]
edition = "2024"
license = "Apache-2.0"

[profile.release]
opt-level = "z"
lto = "thin"
codegen-units = 16
strip = true
"#;

fn connect_options(url: &str) -> anyhow::Result<PgConnectOptions> {
    use std::str::FromStr;
    let options = PgConnectOptions::from_str(url)?;
    let has_user = url
        .split_once("://")
        .is_some_and(|(_, rest)| rest.split(['/', '?']).next().unwrap_or("").contains('@'));
    Ok(if has_user {
        options
    } else {
        options.username(&std::env::var("USER").unwrap_or_else(|_| "postgres".into()))
    })
}

/// Module directories whose `module.toml` contains `text`. Only used on the
/// hidden copy, which [`copy_tree`] made without symlinks.
fn modules_with(site: &Path, text: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(site.join("modules"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            std::fs::read_to_string(e.path().join("module.toml")).is_ok_and(|m| m.contains(text))
        })
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

/// Copies `from` into `to`, without `target/` or `.git`, and no symlinks.
fn copy_tree(from: &Path, to: &Path) -> anyhow::Result<()> {
    for entry in walkdir::WalkDir::new(from)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.file_name() != "target" && e.file_name() != ".git")
    {
        let entry = entry?;
        let rel = entry.path().strip_prefix(from)?;
        let dst = to.join(rel);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&dst)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(entry.path(), &dst)?;
        }
    }
    Ok(())
}

fn commit_all(site: &Path, message: &str) -> anyhow::Result<String> {
    let repo = git2::Repository::open(site)?;
    let mut index = repo.index()?;
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None)?;
    index.update_all(["*"], None)?;
    index.write()?;
    let tree = repo.find_tree(index.write_tree()?)?;
    let parent = repo.head()?.peel_to_commit()?;
    let sig = git2::Signature::now("Site Owner", "owner@eval.invalid")?;
    Ok(repo
        .commit(Some("HEAD"), &sig, &sig, message, &tree, &[&parent])?
        .to_string())
}
