//! The builder service (E11-01): consumes `builder.*` jobs from the core job
//! queue, one at a time (change requests queue FIFO; Rust builds are
//! memory-hungry), and records results in `builder_worktrees` and
//! `builder_checks` for `cms` to show.
//!
//! `cms` never writes the site repo and has no Docker socket; it enqueues these
//! jobs (see [`enqueue`]) and reads the results.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cms_core::jobs::{self, BuilderJobQueue, ClaimedJob, JobQueue, NewJob};
use cms_core::remote::RemoteSpec;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use tokio::sync::watch;
use uuid::Uuid;

use crate::agent::AgentService;
use crate::checks::{self, ChecksConfig, ChecksReport};
use crate::merge::{self, Trailers};
use crate::sandbox::SandboxBackend;
use crate::worktree::{Author, SiteRepo};
use crate::{db, preview, release};

pub const OPEN: &str = "builder.cr.open";
pub const CHECKS: &str = "builder.checks.run";
pub const PREVIEW: &str = "builder.preview.build";
pub const MERGE: &str = "builder.cr.merge";
pub const DISCARD: &str = "builder.cr.discard";
pub const AGENT: &str = "builder.agent.run";
pub const THEME: &str = "builder.theme.commit";
pub const DRAFT: &str = cms_core::agent::JOB_DRAFT;
pub const THEME_IMPORT: &str = cms_core::agent::JOB_THEME_IMPORT;
pub const SCHEMAS: &str = cms_core::agent::JOB_SCHEMAS;
pub const WARM: &str = "builder.cache.warm";
pub const MIRROR_SYNC: &str = "builder.mirror.sync";
pub const PUSH: &str = cms_core::remote::JOB_PUSH;
pub const PULL: &str = cms_core::remote::JOB_PULL;
pub const REVIEW: &str = cms_core::remote::JOB_REVIEW;

/// A builder job's payload (JSON in `jobs.payload`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "job", rename_all = "snake_case")]
pub enum BuilderJob {
    /// Create the worktree and branch.
    Open { change_request: String },
    /// Commit pending edits and run the checks gate on the branch head.
    Checks { change_request: String },
    /// Provision the preview schema and write the preview build (needs green
    /// checks for the branch head).
    Preview { change_request: String },
    /// Merge the approved commit into main and assemble the release artifact.
    /// Enqueued by `cms` after it has verified the approval token.
    Merge {
        change_request: String,
        approved_sha: String,
        summary: String,
        agent: String,
        model: String,
    },
    /// Throw the change request away: worktree, branch, preview.
    Discard { change_request: String },
    /// Advance the AI agent on this change request (E12). Enqueued by `cms`
    /// for chat, plan approval, answers, request changes and resume.
    Agent { change_request: String },
    /// Record a theme switch `cms` has deployed: `site.toml [theme] active`
    /// on `main` (and the theme's files when the repo lacks them), so later
    /// releases keep it ([`crate::theme`]).
    Theme {
        change_request: String,
        theme: String,
        /// The deployed release's commit id (its theme is the source).
        release: String,
        /// A visual-editor publish (E16a-09): the theme files (relative to
        /// the theme) to copy from the release into `themes/<theme>/`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
    },
    /// Convert an uploaded WordPress theme into the change request's
    /// worktree, then review it like an outside change (E16b-06).
    ThemeImport { change_request: String },
    /// Write a WordPress migration's CPT UI schemas (`schemas/site.*.toml`)
    /// into the change request's worktree, then review it like an outside
    /// change (E16c-03). Only new files at those paths are written.
    Schemas {
        change_request: String,
        files: std::collections::BTreeMap<String, String>,
    },
    /// Bring `drafts/<user>` up to date with the user's visual-editor
    /// draft, or delete it when there's none (E16a-08, [`crate::drafts`]).
    Draft { user: Uuid },
    /// Push `main` to the site's Git remote (E09c-03); `run` is the
    /// `builder_remote_runs` row to fill in.
    Push { run: Uuid, remote: RemoteSpec },
    /// Fetch the remote branch; if it has commits `main` doesn't, open the
    /// external change request `change_request` for them (never a release).
    Pull {
        run: Uuid,
        change_request: String,
        #[serde(default)]
        requested_by: Option<Uuid>,
        remote: RemoteSpec,
    },
    /// Run the checks gate on an external change request and, when green,
    /// build its review and artifact so a human can approve it (E09c-04).
    Review { change_request: String },
    /// Build `main`'s modules into the base target directory new change
    /// requests start from (E11-04). Enqueued at startup and after merges.
    Warm,
    /// Bring the crate mirror up to date with the allow-list and upstream
    /// (E11-09). At startup, daily, and after a crate is approved.
    MirrorSync,
}

impl BuilderJob {
    pub fn name(&self) -> &'static str {
        match self {
            BuilderJob::Open { .. } => OPEN,
            BuilderJob::Checks { .. } => CHECKS,
            BuilderJob::Preview { .. } => PREVIEW,
            BuilderJob::Merge { .. } => MERGE,
            BuilderJob::Discard { .. } => DISCARD,
            BuilderJob::Agent { .. } => AGENT,
            BuilderJob::Theme { .. } => THEME,
            BuilderJob::Draft { .. } => DRAFT,
            BuilderJob::ThemeImport { .. } => THEME_IMPORT,
            BuilderJob::Schemas { .. } => SCHEMAS,
            BuilderJob::Push { .. } => PUSH,
            BuilderJob::Pull { .. } => PULL,
            BuilderJob::Review { .. } => REVIEW,
            BuilderJob::Warm => WARM,
            BuilderJob::MirrorSync => MIRROR_SYNC,
        }
    }

    /// The change request the job is about (a push isn't about one).
    pub fn change_request(&self) -> Option<&str> {
        match self {
            BuilderJob::Open { change_request }
            | BuilderJob::Checks { change_request }
            | BuilderJob::Preview { change_request }
            | BuilderJob::Merge { change_request, .. }
            | BuilderJob::Discard { change_request }
            | BuilderJob::Agent { change_request }
            | BuilderJob::Theme { change_request, .. }
            | BuilderJob::ThemeImport { change_request }
            | BuilderJob::Schemas { change_request, .. }
            | BuilderJob::Pull { change_request, .. }
            | BuilderJob::Review { change_request } => Some(change_request),
            BuilderJob::Push { .. }
            | BuilderJob::Draft { .. }
            | BuilderJob::Warm
            | BuilderJob::MirrorSync => None,
        }
    }
}

/// What a pull did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pulled {
    /// The commit fetched.
    pub commit: String,
    /// The external change request opened for it, if it had anything new.
    pub change_request: Option<String>,
    pub detail: String,
}

/// Enqueues a builder job. Builder jobs aren't retried automatically: a failed
/// build is a result for the change request, not a transient error.
pub async fn enqueue<'e>(
    db: impl sqlx::PgExecutor<'e>,
    job: &BuilderJob,
) -> anyhow::Result<Option<Uuid>> {
    let mut new = NewJob::new(job.name(), serde_json::to_vec(job)?);
    new.max_attempts = 1;
    Ok(jobs::enqueue(db, new).await?)
}

pub struct Builder {
    pub pool: PgPool,
    pub site: PathBuf,
    pub releases: PathBuf,
    pub core_schemas: PathBuf,
    pub preview_database_url: String,
    pub backend: Arc<dyn SandboxBackend>,
    pub checks: ChecksConfig,
    /// Newest production rows per type copied, masked, into previews
    /// (E11-10); `None` seeds synthetic rows only.
    pub masked_preview: Option<i64>,
}

/// Tells `cms` the builder is running, in its own task so a long checks run
/// doesn't look like a stopped builder.
async fn heartbeat(pool: PgPool, mut stop: watch::Receiver<bool>) {
    loop {
        tokio::select! {
            _ = tokio::time::sleep(cms_core::agent::status::HEARTBEAT) => {}
            _ = stop.changed() => {}
        }
        if *stop.borrow() {
            break;
        }
        if let Err(e) = cms_core::agent::status::heartbeat(&pool).await {
            tracing::warn!(error = %e, "recording the builder heartbeat failed");
        }
    }
}

impl Builder {
    /// Runs until `stop` becomes true, without an AI agent.
    pub async fn run(self, stop: watch::Receiver<bool>) {
        self.run_with_agent(None, stop).await
    }

    /// Runs until `stop` becomes true. With an agent, change requests whose
    /// agent was running when the builder last stopped are marked
    /// `interrupted` first (E09d-04).
    pub async fn run_with_agent(
        self,
        agent: Option<Arc<AgentService>>,
        mut stop: watch::Receiver<bool>,
    ) {
        let queue = BuilderJobQueue {
            pool: self.pool.clone(),
        };
        let worker = format!("builder-{}", Uuid::now_v7());
        tracing::info!(%worker, sandbox = self.backend.name(), agent = agent.is_some(), "builder started");
        // On a fresh install the builder can start before `cms` has applied
        // the schema; the startup steps below run once, so they wait for it.
        if !wait_for_schema(&self.pool, &mut stop).await {
            return;
        }
        // What the admin's AI panel shows (`cms_core::agent::status`).
        let model = agent.as_ref().map(|a| (a.llm.name(), a.llm.model()));
        if let Err(e) = cms_core::agent::status::started(
            &self.pool,
            model.as_ref().map(|(p, m)| (*p, m.as_str())),
        )
        .await
        {
            tracing::warn!(error = %e, "recording the agent status failed");
        }
        tokio::spawn(heartbeat(self.pool.clone(), stop.clone()));
        // `cms` seals the remote's credential with this key for push and pull
        // jobs; it mounts the repo read-only, so the builder makes it.
        if let Err(e) = cms_core::remote::handoff_key(&self.site) {
            tracing::warn!(error = %e, "creating the Git remote handoff key failed");
        }
        // Commits made on main while the builder was down (E09c-04).
        if let Err(e) = self.adopt_external_main().await {
            tracing::error!(error = %format!("{e:#}"), "checking main for commits the builder didn't make failed");
        }
        // The sandbox trusts no target directory it didn't seal itself, so
        // after a restart the base is rebuilt before change requests need it.
        if self.checks.mirror.is_some()
            && let Err(e) = enqueue(&self.pool, &BuilderJob::MirrorSync).await
        {
            tracing::warn!(error = %format!("{e:#}"), "queueing the crate mirror sync failed");
        }
        if self.checks.warm_base
            && let Err(e) = enqueue_warm(&self.pool, "startup").await
        {
            tracing::warn!(error = %format!("{e:#}"), "queueing the warm build failed");
        }
        if agent.is_some() {
            match crate::agent::recover(&self).await {
                Ok(ids) if !ids.is_empty() => {
                    tracing::warn!(
                        count = ids.len(),
                        "change requests interrupted by the restart"
                    )
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::error!(error = %format!("{e:#}"), "recovering change requests failed")
                }
            }
        }
        loop {
            if *stop.borrow() {
                break;
            }
            // Long lease: a checks run can take many minutes.
            let claimed = match queue.claim(&worker, Duration::from_secs(3600), 1).await {
                Ok(c) => c,
                Err(e) => {
                    tracing::error!(error = %e, "claiming builder jobs failed");
                    Vec::new()
                }
            };
            if claimed.is_empty() {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                    _ = stop.changed() => {}
                }
                continue;
            }
            for job in claimed {
                let result = self.execute(&job, agent.as_deref()).await;
                let done = match &result {
                    Ok(()) => queue.complete(job.id, &worker).await,
                    Err(e) => {
                        tracing::warn!(job = %job.id, name = %job.name, error = %e, "builder job failed");
                        queue.fail(&job, &worker, e, Duration::from_secs(60)).await
                    }
                };
                if let Err(e) = done {
                    tracing::error!(job = %job.id, error = %e, "recording the builder job result failed");
                }
            }
        }
        tracing::info!(%worker, "builder stopped");
    }

    async fn execute(&self, job: &ClaimedJob, agent: Option<&AgentService>) -> Result<(), String> {
        let payload: BuilderJob = serde_json::from_slice(&job.payload)
            .map_err(|e| format!("bad builder job payload: {e}"))?;
        if payload.name() != job.name {
            return Err(format!("job {} has a {} payload", job.name, payload.name()));
        }
        match (&payload, agent) {
            (BuilderJob::Agent { change_request }, Some(agent)) => agent
                .advance(self, change_request)
                .await
                .map(|outcome| tracing::info!(change_request, ?outcome, "agent step done"))
                .map_err(|e| format!("{e:#}")),
            _ => self.handle(&payload).await.map_err(|e| format!("{e:#}")),
        }
    }

    /// Runs one job. Public so tests and the CLI can drive the builder directly.
    pub async fn handle(&self, job: &BuilderJob) -> anyhow::Result<()> {
        let cr = job.change_request().unwrap_or_default();
        anyhow::ensure!(
            job.change_request().is_none() || cms_core::preview::valid_change_request_id(cr),
            "“{cr}” isn't a valid change request id"
        );
        match job {
            BuilderJob::Push { run, remote } => {
                let result = self.push(remote).await;
                let row = result
                    .as_ref()
                    .map(|c| (Some(c.clone()), None, "pushed".to_string()));
                finish_run(&self.pool, *run, &row).await?;
                result.map(|_| ())
            }
            BuilderJob::Pull {
                run,
                change_request,
                requested_by,
                remote,
            } => {
                let result = self.pull(change_request, *requested_by, remote).await;
                let row = result.as_ref().map(|p| {
                    (
                        Some(p.commit.clone()),
                        p.change_request.clone(),
                        p.detail.clone(),
                    )
                });
                finish_run(&self.pool, *run, &row).await?;
                result.map(|_| ())
            }
            BuilderJob::Open { .. } => self.open(cr).await,
            BuilderJob::Checks { .. } => self.run_checks(cr).await.map(|_| ()),
            BuilderJob::Preview { .. } => self.preview(cr).await,
            BuilderJob::Merge {
                approved_sha,
                summary,
                agent,
                model,
                ..
            } => match self.merge(cr, approved_sha, summary, agent, model).await {
                Ok(merged) => mark_merged(&self.pool, cr, &merged).await,
                Err(e) => {
                    // An approved agent change that can't merge has failed;
                    // nothing was deployed.
                    let reason = format!("merging failed: {e:#}");
                    if cms_core::agent::get(&self.pool, cr)
                        .await?
                        .is_some_and(|c| c.status == cms_core::agent::APPROVED)
                    {
                        cms_core::agent::fail(&self.pool, cr, &reason)
                            .await
                            .map_err(|e| anyhow::anyhow!(e.message))?;
                    }
                    Err(e)
                }
            },
            BuilderJob::Discard { .. } => self.discard(cr).await,
            BuilderJob::Theme {
                theme,
                release,
                files,
                ..
            } => self.commit_theme(cr, theme, release, files).await,
            BuilderJob::Draft { user } => self.commit_draft(*user).await.map(|_| ()),
            BuilderJob::ThemeImport { .. } => self.import_theme(cr).await,
            BuilderJob::Schemas { files, .. } => self.add_schemas(cr, files).await,
            BuilderJob::Review { .. } => self.review_external(cr).await,
            BuilderJob::Warm => self.warm().await.map(|_| ()),
            BuilderJob::MirrorSync => self.sync_mirror().await.map(|_| ()),
            BuilderJob::Agent { .. } => {
                anyhow::bail!("this builder has no AI provider configured (CMS_LLM_PROVIDER)")
            }
        }
    }

    fn site(&self) -> anyhow::Result<SiteRepo> {
        Ok(SiteRepo::open(&self.site)?)
    }

    /// Pushes `main` to the remote (E09c-03). Returns the commit pushed.
    pub async fn push(&self, spec: &RemoteSpec) -> anyhow::Result<String> {
        // Never publish commits the builder didn't make.
        self.adopt_external_main().await?;
        let site = self.site()?;
        let commit = crate::remote::push(&site, spec)?;
        tracing::info!(branch = %spec.branch, %commit, "pushed main to the remote");
        Ok(commit)
    }

    /// Fetches the remote branch. If it has commits `main` doesn't, opens the
    /// external change request `cr` for them on branch `cr/<cr>`: `main` isn't
    /// touched and nothing is deployed.
    pub async fn pull(
        &self,
        cr: &str,
        requested_by: Option<Uuid>,
        spec: &RemoteSpec,
    ) -> anyhow::Result<Pulled> {
        self.adopt_external_main().await?;
        // The repo handle isn't `Sync`: it's opened again for each step rather
        // than held across awaits.
        let (fetched, main, up_to_date, (summary, author)) = {
            let site = self.site()?;
            let fetched = crate::remote::fetch(&site, spec)?;
            let main = site.main_head()?;
            let up_to_date = site.contains(&main, &fetched)?;
            let info = site.commit_info(&fetched)?;
            (fetched, main, up_to_date, info)
        };
        if up_to_date {
            return Ok(Pulled {
                commit: fetched,
                change_request: None,
                detail: "up to date: main already has the remote's commits".into(),
            });
        }
        let existing: Option<String> = sqlx::query_scalar(
            "SELECT r.change_request FROM builder_remote_runs r
               JOIN change_requests c ON c.id = r.change_request
              WHERE r.kind = 'pull' AND r.commit_sha = $1
                AND c.status NOT IN ('discarded', 'failed', 'rolled_back')
              ORDER BY r.created_at DESC LIMIT 1",
        )
        .bind(&fetched)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(existing) = existing {
            return Ok(Pulled {
                commit: fetched,
                change_request: Some(existing.clone()),
                detail: format!("already open as {existing}"),
            });
        }
        let title: String = format!("From the remote's {}: {summary}", spec.branch)
            .chars()
            .take(200)
            .collect();
        sqlx::query(
            "INSERT INTO change_requests (id, title, branch, created_by, source, agent, model, request)
             VALUES ($1, $2, $3, $4, 'external', $5, 'none', $6)",
        )
        .bind(cr)
        .bind(&title)
        .bind(crate::worktree::branch_name(cr))
        .bind(requested_by)
        .bind(format!("external ({author})"))
        .bind(format!("Pulled {fetched} from {} ({})", spec.url, spec.branch))
        .execute(&self.pool)
        .await?;
        let opened = async {
            self.site()?.create_branch_at(cr, &fetched)?;
            self.open(cr).await?;
            // Diverged: bring main in, so what's checked is what would merge.
            let merged_head = {
                let site = self.site()?;
                if site.contains(&fetched, &main)? {
                    None
                } else {
                    site.update_from_main(cr)?;
                    Some(site.worktree(cr)?.head()?)
                }
            };
            if let Some(head) = merged_head {
                sqlx::query(
                    "UPDATE builder_worktrees SET head_sha = $2, updated_at = now() WHERE change_request = $1",
                )
                .bind(cr)
                .bind(&head)
                .execute(&self.pool)
                .await?;
            }
            anyhow::Ok(())
        }
        .await;
        if let Err(e) = opened {
            // Nothing to review: leave no half-made change request behind.
            if let Ok(site) = self.site() {
                let _ = site.discard(cr);
            }
            sqlx::query("DELETE FROM builder_worktrees WHERE change_request = $1")
                .bind(cr)
                .execute(&self.pool)
                .await?;
            sqlx::query("DELETE FROM change_requests WHERE id = $1")
                .bind(cr)
                .execute(&self.pool)
                .await?;
            return Err(e.context("the remote's commits can't be opened as a change request"));
        }
        let mut tx = self.pool.begin().await?;
        let data =
            serde_json::json!({ "commit": fetched, "branch": spec.branch, "author": author });
        cms_core::agent::record_event(
            &mut tx,
            cr,
            requested_by,
            "external",
            None,
            Some("open"),
            data.clone(),
        )
        .await?;
        cms_core::audit::record(
            &mut *tx,
            requested_by,
            "change_request.external",
            Some(cr),
            data,
        )
        .await?;
        // The checks gate and the review (E09c-04).
        enqueue(
            &mut *tx,
            &BuilderJob::Review {
                change_request: cr.to_string(),
            },
        )
        .await?;
        tx.commit().await?;
        tracing::info!(change_request = cr, commit = %fetched, "remote commits opened as an external change request");
        Ok(Pulled {
            commit: fetched,
            change_request: Some(cr.to_string()),
            detail: format!("opened {cr}"),
        })
    }

    /// Records `sha` (a commit the builder just wrote to `main`) as trusted.
    async fn trust(&self, sha: &str, reason: &str) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        cms_core::remote::set_trusted_main(&mut tx, sha, None, reason).await?;
        tx.commit().await?;
        Ok(())
    }

    /// The trusted `main` from the database. Without a row it fails closed:
    ///
    /// - a **fresh** site (the builder has never recorded a commit: no change
    ///   request has a `merged_sha`, no worktree was merged) trusts `main` as
    ///   it is: it was made by `cms init`, the import or the wizard;
    /// - otherwise the last commit the builder is known to have made (the
    ///   latest `merged_sha`, else the active release's commit), if the repo
    ///   has it on `main`: everything after it counts as external;
    /// - otherwise it refuses until an admin re-trusts `main` with a step-up
    ///   (`POST /api/v1/site/trusted-main`, audited).
    async fn trusted_main(&self, main: &str) -> anyhow::Result<String> {
        if let Some(sha) = cms_core::remote::trusted_main(&self.pool).await? {
            return Ok(sha);
        }
        let merged: Vec<String> = sqlx::query_scalar(
            "SELECT merged_sha FROM change_requests WHERE merged_sha IS NOT NULL
             UNION ALL
             SELECT merged_sha FROM builder_worktrees WHERE status = 'merged' AND merged_sha IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await?;
        let fresh = merged.is_empty();
        if fresh {
            self.trust(
                main,
                "fresh site: the builder hasn't committed anything yet",
            )
            .await?;
            return Ok(main.to_string());
        }
        let candidates: Vec<String> = sqlx::query_scalar(
            "(SELECT merged_sha FROM change_requests WHERE merged_sha IS NOT NULL
               ORDER BY updated_at DESC LIMIT 1)
             UNION ALL
             (SELECT commit_sha FROM releases WHERE status = 'active')",
        )
        .fetch_all(&self.pool)
        .await?;
        let anchor = {
            let site = self.site()?;
            candidates
                .into_iter()
                .find(|c| site.commit_exists(c) && site.contains(main, c).unwrap_or(false))
        };
        match anchor {
            Some(sha) => {
                self.trust(
                    &sha,
                    "no trusted commit recorded: the builder's last known commit, anything after it is external",
                )
                .await?;
                Ok(sha)
            }
            None => anyhow::bail!(
                "the builder has no record of which commits on main it made; an admin must check main and re-trust it (POST /api/v1/site/trusted-main)"
            ),
        }
    }

    /// Commits on `main` the builder didn't make (someone committed to the
    /// site repo directly) become an external change request on their own
    /// branch, and `main` goes back to the last commit the builder made or
    /// accepted (E09c-04): nothing unreviewed rides along with the next merge
    /// or push. The trusted commit is in the database
    /// (`builder_trusted_main`), never the repo, so writing to the repo can't
    /// grant trust; see [`Self::trusted_main`] for what happens when there's
    /// no row. Returns the change request opened, if any.
    pub async fn adopt_external_main(&self) -> anyhow::Result<Option<String>> {
        let main = self.site()?.main_head()?;
        let trusted = self.trusted_main(&main).await?;
        if trusted == main {
            return Ok(None);
        }
        let (summary, author) = {
            let site = self.site()?;
            anyhow::ensure!(
                site.commit_exists(&trusted),
                "the builder's last trusted commit {trusted} isn't in the site repo; an admin must check main and re-trust it (POST /api/v1/site/trusted-main)"
            );
            site.commit_info(&main)?
        };
        let cr = cms_core::releases::change_requests::new_id();
        let title: String = format!("Committed to the site repo directly: {summary}")
            .chars()
            .take(200)
            .collect();
        sqlx::query(
            "INSERT INTO change_requests (id, title, branch, source, agent, model, request)
             VALUES ($1, $2, $3, 'external', $4, 'none', $5)",
        )
        .bind(&cr)
        .bind(&title)
        .bind(crate::worktree::branch_name(&cr))
        .bind(format!("external ({author})"))
        .bind(format!(
            "Found on main ({main}) after the builder's last commit {trusted}"
        ))
        .execute(&self.pool)
        .await?;
        let moved = (|| {
            let site = self.site()?;
            site.create_branch_at(&cr, &main)?;
            // Compare-and-swap: if main moved again, nothing is reset.
            site.move_main(
                &trusted,
                &main,
                "builder: commits not made by the builder moved to a change request",
            )?;
            anyhow::Ok(())
        })();
        if let Err(e) = moved {
            if let Ok(site) = self.site() {
                let _ = site.discard(&cr);
            }
            sqlx::query("DELETE FROM change_requests WHERE id = $1")
                .bind(&cr)
                .execute(&self.pool)
                .await?;
            return Err(e.context("moving commits the builder didn't make off main"));
        }
        self.open_worktree(&cr).await?;
        // History rewritten under the builder: check what would merge.
        let rewritten = {
            let site = self.site()?;
            if site.contains(&main, &trusted)? {
                None
            } else {
                site.update_from_main(&cr)?;
                Some(site.worktree(&cr)?.head()?)
            }
        };
        if let Some(head) = rewritten {
            sqlx::query(
                "UPDATE builder_worktrees SET head_sha = $2, updated_at = now() WHERE change_request = $1",
            )
            .bind(&cr)
            .bind(&head)
            .execute(&self.pool)
            .await?;
        }
        let data = serde_json::json!({ "commit": main, "trusted": trusted, "author": author, "found": "main" });
        let mut tx = self.pool.begin().await?;
        cms_core::agent::record_event(
            &mut tx,
            &cr,
            None,
            "external",
            None,
            Some("open"),
            data.clone(),
        )
        .await?;
        cms_core::audit::record(&mut *tx, None, "change_request.external", Some(&cr), data).await?;
        enqueue(
            &mut *tx,
            &BuilderJob::Review {
                change_request: cr.clone(),
            },
        )
        .await?;
        tx.commit().await?;
        tracing::warn!(change_request = %cr, commit = %main, "commits the builder didn't make were moved off main into an external change request");
        Ok(Some(cr))
    }

    /// Creates the change request's worktree and branch (from `main`, unless
    /// the branch exists), after moving any commits the builder didn't make
    /// off `main` ([`Self::adopt_external_main`]).
    pub async fn open(&self, cr: &str) -> anyhow::Result<()> {
        self.adopt_external_main().await?;
        self.open_worktree(cr).await
    }

    async fn open_worktree(&self, cr: &str) -> anyhow::Result<()> {
        let site = self.site()?;
        let base = site.main_head()?;
        let wt = site.create_worktree(cr)?;
        let head = wt.head()?;
        sqlx::query(
            "INSERT INTO builder_worktrees (change_request, branch, path, base_sha, head_sha)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (change_request) DO UPDATE
               SET status = 'open', head_sha = EXCLUDED.head_sha, updated_at = now()",
        )
        .bind(cr)
        .bind(&wt.branch)
        .bind(wt.path.display().to_string())
        .bind(&base)
        .bind(&head)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The external-commit gate (E09c-04): the full checks gate on the
    /// change request's head; red leaves it `failed` with the report on its
    /// card; green builds the preview, the artifact and the review (with the
    /// capability diff) and moves it to `ready`, where only a step-up
    /// approval can take it further. The builder never runs the commits'
    /// code itself: the gate runs in the sandbox.
    pub async fn review_external(&self, cr: &str) -> anyhow::Result<()> {
        let row: Option<(String, String, String)> =
            sqlx::query_as("SELECT status, source, title FROM change_requests WHERE id = $1")
                .bind(cr)
                .fetch_optional(&self.pool)
                .await?;
        let Some((status, source, title)) = row else {
            anyhow::bail!("change request {cr} doesn't exist");
        };
        anyhow::ensure!(
            source == "external",
            "{cr} isn't an external change request"
        );
        match status.as_str() {
            cms_core::agent::OPEN => {
                cms_core::agent::transition_pool(
                    &self.pool,
                    cr,
                    cms_core::agent::CHECKS,
                    None,
                    serde_json::json!({ "gate": "external" }),
                )
                .await
                .map_err(|e| anyhow::anyhow!(e.message))?;
            }
            // Picked up again after a builder restart.
            cms_core::agent::CHECKS => {}
            other => anyhow::bail!("{cr} is {other}; there's nothing to review"),
        }
        let report = self.run_checks(cr).await?;
        if !report.ok {
            let failed: Vec<String> = report
                .failed_steps()
                .map(|s| match &s.module {
                    Some(m) => format!("{} ({m})", s.name),
                    None => s.name.clone(),
                })
                .collect();
            cms_core::agent::fail(
                &self.pool,
                cr,
                &format!(
                    "The checks failed: {}. Fix it in a new commit and pull again.",
                    failed.join(", ")
                ),
            )
            .await
            .map_err(|e| anyhow::anyhow!(e.message))?;
            return Ok(());
        }
        self.preview(cr).await?;
        let base: String =
            sqlx::query_scalar("SELECT base_sha FROM builder_worktrees WHERE change_request = $1")
                .bind(cr)
                .fetch_one(&self.pool)
                .await?;
        let (artifact_hash, review) = {
            let site = self.site()?;
            let wt = site.worktree(cr)?;
            let (_, manifest) =
                release::build_artifact(&self.releases, &wt.path, &report.sha, &report)?;
            let review = crate::review::build(&wt, &base, &report.sha, &report, &manifest, None)?;
            (manifest.artifact_hash(), review)
        };
        sqlx::query(
            "UPDATE change_requests SET commit_sha = $2, artifact_hash = $3, summary = $4,
                    review = $5, updated_at = now()
              WHERE id = $1",
        )
        .bind(cr)
        .bind(&report.sha)
        .bind(&artifact_hash)
        .bind(&title)
        .bind(&review)
        .execute(&self.pool)
        .await?;
        cms_core::agent::transition_pool(
            &self.pool,
            cr,
            cms_core::agent::READY,
            None,
            serde_json::json!({ "sha": report.sha }),
        )
        .await
        .map_err(|e| anyhow::anyhow!(e.message))?;
        tracing::info!(change_request = cr, sha = %report.sha, "external change request ready for review");
        Ok(())
    }

    /// Commits pending edits, runs the gate on the head and stores the report.
    pub async fn run_checks(&self, cr: &str) -> anyhow::Result<ChecksReport> {
        let site = self.site()?;
        let wt = site.worktree(cr)?;
        let sha = wt.commit(
            &format!("Change request {cr}: work in progress"),
            &Author::builder(),
        )?;
        self.fetch_locked(&wt.path).await;
        let mut report = checks::run(self.backend.as_ref(), cr, &wt.path, &sha, &self.checks).await;
        // "Ask AI about this" (E16a-11): only the selection's files may change.
        let scope: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT scope FROM change_requests WHERE id = $1")
                .bind(cr)
                .fetch_optional(&self.pool)
                .await?
                .flatten();
        if let Some(scope) = scope {
            let step = match crate::scope::changed_paths(site.path(), &sha) {
                Ok(changed) => crate::scope::step(&scope, &changed),
                Err(e) => checks::StepReport {
                    name: "scope".into(),
                    module: None,
                    status: checks::StepStatus::Failed,
                    duration_ms: 0,
                    summary: format!("The changed files couldn't be listed: {e:#}"),
                    diagnostics: Vec::new(),
                    log: String::new(),
                },
            };
            report.ok &= step.status != checks::StepStatus::Failed;
            report.steps.push(step);
        }
        // A plugin conversion (E16c-12): its report, and for a spec-only one,
        // no line of the plugin's code in the change.
        if let Some(conv) = crate::conversion::for_cr(&self.pool, cr).await? {
            let step = match crate::scope::changed_paths(site.path(), &sha) {
                Ok(changed) => crate::conversion::step(&conv, &wt.path, &changed),
                Err(e) => checks::StepReport {
                    name: "conversion".into(),
                    module: None,
                    status: checks::StepStatus::Failed,
                    duration_ms: 0,
                    summary: format!("The changed files couldn't be listed: {e:#}"),
                    diagnostics: Vec::new(),
                    log: String::new(),
                },
            };
            report.ok &= step.status != checks::StepStatus::Failed;
            report.steps.push(step);
        }
        sqlx::query(
            "INSERT INTO builder_checks (id, change_request, sha, ok, report) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(Uuid::now_v7())
        .bind(cr)
        .bind(&sha)
        .bind(report.ok)
        .bind(serde_json::to_value(&report)?)
        .execute(&self.pool)
        .await?;
        sqlx::query("UPDATE builder_worktrees SET head_sha = $2, updated_at = now() WHERE change_request = $1")
            .bind(cr)
            .bind(&sha)
            .execute(&self.pool)
            .await?;
        Ok(report)
    }

    /// Before checks: versions the change request locks that the mirror
    /// never fetched (main's lockfile didn't pin them, or the mirror synced
    /// before the site existed) are synced, by the usual rules, so the gate
    /// judges them rather than calling them missing.
    async fn fetch_locked(&self, worktree: &Path) {
        let Some(mirror) = &self.checks.mirror else {
            return;
        };
        let Ok(lock) = std::fs::read_to_string(worktree.join("Cargo.lock")) else {
            return;
        };
        let missing = match crate::mirror::allow_list(&self.pool).await {
            Ok(allowed) => {
                let state = crate::mirror::MirrorState::load(&mirror.dir).ok().flatten();
                crate::mirror::unfetched_locks(&lock, state.as_ref(), &allowed)
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "reading the crate allow-list failed");
                return;
            }
        };
        if missing.is_empty() {
            return;
        }
        tracing::info!(
            versions = missing.len(),
            "syncing locked versions the mirror hasn't fetched"
        );
        if let Err(e) = self.sync_mirror_with(&missing).await {
            tracing::warn!(error = %format!("{e:#}"), "syncing the crate mirror failed");
        }
    }

    /// The latest green report for `sha`, if any.
    pub async fn green_report(&self, cr: &str, sha: &str) -> anyhow::Result<Option<ChecksReport>> {
        let report: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT report FROM builder_checks
              WHERE change_request = $1 AND sha = $2 AND ok
              ORDER BY created_at DESC LIMIT 1",
        )
        .bind(cr)
        .bind(sha)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(report) = report {
            return Ok(Some(serde_json::from_value(report)?));
        }
        // Red only on `perf`, and an admin accepted the slowdown for exactly
        // this commit (E11-11): green, with the acceptance on the report.
        let accepted: Option<(uuid::Uuid, String, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
            "SELECT approved_by, reason, created_at FROM perf_overrides
              WHERE change_request = $1 AND sha = $2",
        )
        .bind(cr)
        .bind(sha)
        .fetch_optional(&self.pool)
        .await?;
        let Some((by, reason, at)) = accepted else {
            return Ok(None);
        };
        let latest: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT report FROM builder_checks WHERE change_request = $1 AND sha = $2
              ORDER BY created_at DESC LIMIT 1",
        )
        .bind(cr)
        .bind(sha)
        .fetch_optional(&self.pool)
        .await?;
        let Some(latest) = latest else {
            return Ok(None);
        };
        let mut report: ChecksReport = serde_json::from_value(latest)?;
        if !report.failed_steps().all(|s| s.name == "perf") {
            return Ok(None);
        }
        report.ok = true;
        report.perf_accepted = Some(checks::PerfAccepted { by, reason, at });
        Ok(Some(report))
    }

    pub async fn preview(&self, cr: &str) -> anyhow::Result<()> {
        let site = self.site()?;
        let wt = site.worktree(cr)?;
        let head = wt.head()?;
        let report = self.green_report(cr, &head).await?.ok_or_else(|| {
            anyhow::anyhow!("run the checks on {head} first; previews need a green build")
        })?;
        let types = db::load_types(&self.core_schemas, &wt.path)?;
        // Production as `main` defines it, read through the builder's own pool.
        let source = match self.masked_preview {
            Some(rows) => Some((
                cms_core::AppState::new(
                    cms_core::Config::default(),
                    self.pool.clone(),
                    db::load_types(&self.core_schemas, &self.site)?,
                ),
                rows,
            )),
            None => None,
        };
        let seeded = preview::provision(
            &self.preview_database_url,
            cr,
            types,
            source.as_ref().map(|(s, rows)| (s, *rows)),
        )
        .await?;
        preview::write_bundle(&self.releases, cr, &wt.path, &report)?;
        sqlx::query(
            "UPDATE builder_worktrees SET preview_schema = $2, updated_at = now() WHERE change_request = $1",
        )
        .bind(cr)
        .bind(&seeded.schema)
        .execute(&self.pool)
        .await?;
        tracing::info!(change_request = cr, rows = ?seeded.rows, skipped = ?seeded.skipped, masked = ?seeded.masked.as_ref().map(|m| &m.rows), "preview ready");
        Ok(())
    }

    /// Merges the approved commit and assembles the release artifact. Returns
    /// the merge commit.
    pub async fn merge(
        &self,
        cr: &str,
        approved_sha: &str,
        summary: &str,
        agent: &str,
        model: &str,
    ) -> anyhow::Result<String> {
        let report = self
            .green_report(cr, approved_sha)
            .await?
            .ok_or_else(|| merge::MergeError::ChecksNotGreen(approved_sha.to_string()))?;
        // Only merge onto a `main` the builder made: anything else becomes
        // its own change request first.
        self.adopt_external_main().await?;
        let site = self.site()?;
        let wt = site.worktree(cr)?;
        let passed = report
            .steps
            .iter()
            .filter(|s| s.status == checks::StepStatus::Passed)
            .count();
        let trailers = Trailers {
            change_request: cr.to_string(),
            agent: agent.to_string(),
            model: model.to_string(),
            tests: format!(
                "checks green ({passed} steps passed, sandbox {}) at {}",
                report.sandbox,
                &approved_sha[..approved_sha.len().min(12)]
            ),
        };
        // Refuse before touching main if a checked component has changed since.
        for a in &report.artifacts {
            checks::verified_bytes(a)?;
        }
        let merged = match merge::merge(&site, cr, approved_sha, &report, summary, &trailers) {
            Ok(merged) => merged,
            // Someone committed to main mid-merge: nothing was merged, and
            // their commits become an external change request.
            Err(e @ merge::MergeError::MainMoved { .. }) => {
                self.adopt_external_main().await?;
                return Err(e.into());
            }
            Err(e) => return Err(e.into()),
        };
        // Trust exactly the commit the builder wrote, not whatever main is now.
        self.trust(&merged, &format!("merged change request {cr}"))
            .await?;
        let (artifact, manifest) =
            release::build_artifact(&self.releases, &wt.path, &merged, &report)?;
        sqlx::query(
            "UPDATE builder_worktrees SET status = 'merged', merged_sha = $2, updated_at = now()
              WHERE change_request = $1",
        )
        .bind(cr)
        .bind(&merged)
        .execute(&self.pool)
        .await?;
        tracing::info!(
            change_request = cr,
            commit = %merged,
            artifact = %artifact.display(),
            hash = %manifest.artifact_hash(),
            "merged"
        );
        self.cleanup(cr).await;
        // The branch's commits are in main now; the worktree is no longer needed.
        site.discard(cr)?;
        if self.checks.warm_base
            && let Err(e) = enqueue_warm(&self.pool, &merged).await
        {
            tracing::warn!(error = %format!("{e:#}"), "queueing the warm build failed");
        }
        Ok(merged)
    }

    /// Syncs the crate mirror with the allow-list (E11-09) and queues the
    /// next daily sync, so cooled-down versions and new advisories arrive.
    pub async fn sync_mirror(&self) -> anyhow::Result<crate::mirror::SyncReport> {
        self.sync_mirror_with(&BTreeSet::new()).await
    }

    /// [`Self::sync_mirror`], also keeping `extra` pinned versions.
    async fn sync_mirror_with(
        &self,
        extra: &BTreeSet<(String, String)>,
    ) -> anyhow::Result<crate::mirror::SyncReport> {
        let mirror = self
            .checks
            .mirror
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("this builder has no crate mirror configured"))?;
        let allowed = crate::mirror::allow_list(&self.pool).await?;
        let mut pinned = std::fs::read_to_string(self.site.join("Cargo.lock"))
            .map(|lock| crate::mirror::locked_versions(&lock))
            .unwrap_or_default();
        pinned.extend(extra.iter().cloned());
        let report = crate::mirror::sync(
            &mirror.dir,
            &mirror.upstream,
            &allowed,
            &pinned,
            chrono::Utc::now(),
        )
        .await?;
        tracing::info!(
            crates = report.crates,
            available = report.available,
            held_back = report.held_back,
            downloaded = report.downloaded,
            errors = report.errors.len(),
            "synced the crate mirror"
        );
        for e in &report.errors {
            tracing::warn!(error = %e, "crate mirror");
        }
        let tomorrow = chrono::Utc::now() + chrono::Duration::days(1);
        let mut next = NewJob::new(MIRROR_SYNC, serde_json::to_vec(&BuilderJob::MirrorSync)?);
        next.max_attempts = 1;
        next.run_at = Some(tomorrow);
        next.dedupe_key = Some(format!("{MIRROR_SYNC}:{}", tomorrow.format("%Y-%m-%d")));
        jobs::enqueue(&self.pool, next).await?;
        Ok(report)
    }

    /// Builds `main`'s modules into the base target directory
    /// ([`crate::sandbox::cache::BASE`]) with exactly the gate's cargo
    /// invocations, so a change request starting from a copy rebuilds only
    /// what it changed (E11-04). Runs in the sandbox like every build; the
    /// checkout is a throwaway export of `main` (no branch, no worktree).
    pub async fn warm(&self) -> anyhow::Result<checks::Warmed> {
        let base = crate::sandbox::cache::BASE;
        let site = self.site()?;
        let dir = site.export_main(base)?;
        let warmed = checks::warm(self.backend.as_ref(), base, &dir, &self.checks).await;
        site.remove_export(base)?;
        tracing::info!(
            modules = warmed.modules,
            failed = warmed.failed,
            error = warmed.error.as_deref().unwrap_or_default(),
            ms = warmed.duration_ms,
            "warmed main's build"
        );
        Ok(warmed)
    }

    /// Commits a deployed theme switch (or a visual-editor publish's
    /// `files`) to `main` and records the commit on its change request
    /// (`merged_sha`).
    pub async fn commit_theme(
        &self,
        cr: &str,
        theme: &str,
        release: &str,
        files: &[String],
    ) -> anyhow::Result<()> {
        self.adopt_external_main().await?;
        let site = self.site()?;
        let outcome = crate::theme::commit(&site, &self.releases, cr, theme, release, files)?;
        if let crate::theme::Committed::Commit(sha) = &outcome {
            self.trust(sha, &format!("theme switch {cr}")).await?;
        }
        let sha = match &outcome {
            crate::theme::Committed::Commit(sha) => sha.clone(),
            crate::theme::Committed::Unchanged => site.main_head()?,
        };
        sqlx::query("UPDATE change_requests SET merged_sha = $2 WHERE id = $1")
            .bind(cr)
            .bind(&sha)
            .execute(&self.pool)
            .await?;
        tracing::info!(change_request = cr, theme, commit = %sha, ?outcome, "theme switch recorded in the site repo");
        Ok(())
    }

    /// Converts the WordPress theme uploaded for `cr` into `themes/<id>/` in
    /// its worktree (`cms_themeconv`; nothing in the theme runs), puts the
    /// report's summary in the change request, and reviews it like an outside
    /// change: checks, preview, artifact, then `ready` for a human. A theme
    /// that can't be converted fails the change request with the reason.
    pub async fn import_theme(&self, cr: &str) -> anyhow::Result<()> {
        let upload: Option<(String, Vec<u8>)> =
            sqlx::query_as("SELECT filename, bytes FROM theme_uploads WHERE change_request = $1")
                .bind(cr)
                .fetch_optional(&self.pool)
                .await?;
        let Some((filename, bytes)) = upload else {
            anyhow::bail!("change request {cr} has no uploaded theme");
        };
        self.open(cr).await?;
        let scratch = self.releases.join(format!(".import-{cr}"));
        let _ = std::fs::remove_dir_all(&scratch);
        let converted = (|| -> anyhow::Result<cms_themeconv::report::Report> {
            // Fresh: create_dir fails if anything is (still) there.
            std::fs::create_dir_all(&self.releases)?;
            std::fs::create_dir(&scratch)?;
            let zip = scratch.join("upload.zip");
            std::fs::write(&zip, &bytes)?;
            let src = cms_themeconv::archive::extract(&zip, &scratch.join("theme"))?;
            let site = self.site()?;
            let wt = site.worktree(cr)?;
            let name = cms_themeconv::style_header(
                &std::fs::read_to_string(src.join("style.css")).unwrap_or_default(),
            )
            .get("Theme Name")
            .cloned()
            .unwrap_or_else(|| "imported".into());
            let mut id = cms_themeconv::slugify(&name);
            if id.is_empty() {
                id = "imported".into();
            }
            let mut target = wt.path.join("themes").join(&id);
            let mut n = 2;
            while target.exists() {
                id = format!("{}-{n}", cms_themeconv::slugify(&name));
                target = wt.path.join("themes").join(&id);
                n += 1;
            }
            let opts = cms_themeconv::Options {
                id: Some(id),
                ..Default::default()
            };
            cms_themeconv::convert_block_theme(&src, &target, &opts)
        })();
        let _ = std::fs::remove_dir_all(&scratch);
        sqlx::query("DELETE FROM theme_uploads WHERE change_request = $1")
            .bind(cr)
            .execute(&self.pool)
            .await?;
        let report = match converted {
            Ok(r) => r,
            Err(e) => {
                // `open` can't go straight to `failed`: through `checks`.
                cms_core::agent::transition_pool(
                    &self.pool,
                    cr,
                    cms_core::agent::CHECKS,
                    None,
                    serde_json::json!({ "gate": "theme import" }),
                )
                .await
                .map_err(|e| anyhow::anyhow!(e.message))?;
                cms_core::agent::fail(
                    &self.pool,
                    cr,
                    &format!("{filename} couldn't be converted: {e:#}"),
                )
                .await
                .map_err(|e| anyhow::anyhow!(e.message))?;
                return Ok(());
            }
        };
        let s = &report.summary;
        let summary = format!(
            "Converted {filename}: {} templates, {}% mapped ({} fully, {} with notes, {} unmapped). The full report is conversion-report.json in the theme. After approving, switch to it in Appearance.",
            s.templates, s.mapped_pct, s.mapped, s.partial, s.unmapped
        );
        sqlx::query("UPDATE change_requests SET request = $2, updated_at = now() WHERE id = $1")
            .bind(cr)
            .bind(&summary)
            .execute(&self.pool)
            .await?;
        self.review_external(cr).await
    }

    /// Writes a migration's schema files into `cr`'s worktree and reviews
    /// it. A path must be `schemas/site.<name>.toml` and not exist yet: the
    /// files come from a WordPress site, so they never replace anything.
    pub async fn add_schemas(
        &self,
        cr: &str,
        files: &std::collections::BTreeMap<String, String>,
    ) -> anyhow::Result<()> {
        self.open(cr).await?;
        let site = self.site()?;
        let wt = site.worktree(cr)?;
        let written = (|| -> anyhow::Result<()> {
            for (path, toml) in files {
                anyhow::ensure!(
                    crate::service::schema_path_ok(path),
                    "{path} isn't a site schema path"
                );
                anyhow::ensure!(toml.len() <= 64 * 1024, "{path} is larger than 64 KB");
                let target = wt.path.join(path);
                std::fs::create_dir_all(wt.path.join("schemas"))?;
                use std::io::Write;
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)
                    .map_err(|e| anyhow::anyhow!("{path}: {e}"))?;
                f.write_all(toml.as_bytes())?;
            }
            Ok(())
        })();
        if let Err(e) = written {
            cms_core::agent::transition_pool(
                &self.pool,
                cr,
                cms_core::agent::CHECKS,
                None,
                serde_json::json!({ "gate": "schemas" }),
            )
            .await
            .map_err(|e| anyhow::anyhow!(e.message))?;
            cms_core::agent::fail(
                &self.pool,
                cr,
                &format!("The schemas couldn't be added: {e:#}"),
            )
            .await
            .map_err(|e| anyhow::anyhow!(e.message))?;
            return Ok(());
        }
        self.review_external(cr).await
    }

    /// Writes `user`'s visual-editor draft to `drafts/<user>` (or deletes
    /// the branch when there's no draft).
    pub async fn commit_draft(&self, user: Uuid) -> anyhow::Result<crate::drafts::Outcome> {
        let rows: Vec<(
            String,
            sqlx::types::Json<std::collections::BTreeMap<String, String>>,
        )> = sqlx::query_as(
            "SELECT theme, files FROM theme_drafts WHERE user_id = $1 ORDER BY theme",
        )
        .bind(user)
        .fetch_all(&self.pool)
        .await?;
        let drafts: Vec<(String, std::collections::BTreeMap<String, String>)> =
            rows.into_iter().map(|(t, f)| (t, f.0)).collect();
        let site = self.site()?;
        let outcome = crate::drafts::commit(&site, user, &drafts)?;
        tracing::info!(%user, ?outcome, "visual-editor draft recorded");
        Ok(outcome)
    }

    pub async fn discard(&self, cr: &str) -> anyhow::Result<()> {
        let site = self.site()?;
        self.cleanup(cr).await;
        site.discard(cr)?;
        sqlx::query(
            "UPDATE builder_worktrees SET status = 'discarded', updated_at = now() WHERE change_request = $1",
        )
        .bind(cr)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Drops the preview (schema and build), the stored components and the
    /// change request's own target directory (hundreds of MB each, never
    /// reused: the next change request seeds from the shared base). Failures
    /// are logged, not fatal.
    async fn cleanup(&self, cr: &str) {
        if let Err(e) = preview::teardown(&self.preview_database_url, cr).await {
            tracing::warn!(change_request = cr, error = %format!("{e:#}"), "dropping the preview schema failed");
        }
        if let Err(e) = preview::remove_bundle(&self.releases, cr) {
            tracing::warn!(change_request = cr, error = %e, "removing the preview build failed");
        }
        let stored = self.checks.artifacts_dir.join(cr);
        if let Err(e) = std::fs::remove_dir_all(&stored)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(change_request = cr, error = %e, "removing the stored components failed");
        }
        if cr != crate::sandbox::cache::BASE {
            let target = self.backend.host_target_dir(cr);
            if let Err(e) = std::fs::remove_dir_all(&target)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(change_request = cr, error = %e, "removing the target directory failed");
            }
        }
    }
}

/// Waits until the tables the builder uses exist (`cms` creates them), or
/// `stop` becomes true. Returns whether they exist.
pub async fn wait_for_schema(pool: &PgPool, stop: &mut watch::Receiver<bool>) -> bool {
    let mut logged = false;
    loop {
        let ready: Result<bool, _> = sqlx::query_scalar(
            "SELECT to_regclass('jobs') IS NOT NULL AND to_regclass('change_requests') IS NOT NULL",
        )
        .fetch_one(pool)
        .await;
        match ready {
            Ok(true) => return true,
            Ok(false) if !logged => {
                tracing::info!("waiting for cms to apply the database schema");
                logged = true;
            }
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "checking the database schema failed"),
        }
        if *stop.borrow() {
            return false;
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            _ = stop.changed() => {}
        }
    }
}

/// Queues one warm build per `key` (a merge commit, or `startup`).
async fn enqueue_warm(pool: &PgPool, key: &str) -> anyhow::Result<()> {
    let mut new = NewJob::new(WARM, serde_json::to_vec(&BuilderJob::Warm)?);
    new.max_attempts = 1;
    new.dedupe_key = (key != "startup").then(|| format!("{WARM}:{key}"));
    jobs::enqueue(pool, new).await?;
    Ok(())
}

/// Records how a push or pull went in its `builder_remote_runs` row.
async fn finish_run(
    pool: &PgPool,
    run: Uuid,
    result: &Result<(Option<String>, Option<String>, String), &anyhow::Error>,
) -> anyhow::Result<()> {
    let (status, commit, cr, detail) = match result {
        Ok((commit, cr, detail)) => ("done", commit.clone(), cr.clone(), detail.clone()),
        Err(e) => ("failed", None, None, format!("{e:#}")),
    };
    sqlx::query(
        "UPDATE builder_remote_runs
            SET status = $2, commit_sha = $3, change_request = $4, detail = $5, finished_at = now()
          WHERE id = $1",
    )
    .bind(run)
    .bind(status)
    .bind(commit)
    .bind(cr)
    .bind(detail.chars().take(2000).collect::<String>())
    .execute(pool)
    .await?;
    Ok(())
}

/// After a merge: an approved change request becomes `merged`, so the
/// deployer may release it.
async fn mark_merged(pool: &PgPool, cr: &str, merged: &str) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM change_requests WHERE id = $1 FOR UPDATE")
            .bind(cr)
            .fetch_optional(&mut *tx)
            .await?;
    if status.as_deref() == Some(cms_core::agent::APPROVED) {
        cms_core::agent::transition(
            &mut tx,
            cr,
            cms_core::agent::MERGED,
            None,
            serde_json::json!({ "merge": merged }),
        )
        .await
        .map_err(|e| anyhow::anyhow!(e.message))?;
        sqlx::query("UPDATE change_requests SET merged_sha = $2 WHERE id = $1")
            .bind(cr)
            .bind(merged)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// `schemas/site.<name>.toml`, with a name a type id allows.
pub(crate) fn schema_path_ok(path: &str) -> bool {
    path.strip_prefix("schemas/site.")
        .and_then(|r| r.strip_suffix(".toml"))
        .is_some_and(|n| {
            !n.is_empty()
                && n.len() <= 64
                && n.starts_with(|c: char| c.is_ascii_lowercase())
                && n.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
}

#[cfg(test)]
mod schema_path_tests {
    #[test]
    fn only_site_schema_paths() {
        assert!(super::schema_path_ok("schemas/site.event.toml"));
        for bad in [
            "schemas/core.page.toml",
            "schemas/site.../x.toml",
            "schemas/site.Event.toml",
            "site.event.toml",
            "schemas/site.event.toml/x",
            "schemas/site..toml",
        ] {
            assert!(!super::schema_path_ok(bad), "{bad}");
        }
    }
}
