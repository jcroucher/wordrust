//! The deployer pipeline (E10-03, E10-04) and rollback.

use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use axum::http::StatusCode;
use chrono::Utc;
use serde_json::json;
use uuid::Uuid;

use super::approval;
use super::monitor::{self, MonitorConfig};
use super::{ReleaseRef, artifact_error, change_requests, dir, metered, release_types};
use crate::audit;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::extension::codec::json_to_cbor;
use crate::extension::registry::{CoreContracts, Registry};
use crate::extension::{Invocation, InvocationKind, Outcome};
use crate::secrets;
use crate::state::{AppState, Extensions};
use crate::types::TypeRegistry;

/// The advisory lock that serialises deploys across processes: one per schema,
/// so sites sharing a database (and parallel tests) don't block each other.
pub(crate) const LOCK_DEPLOY: &str =
    "SELECT pg_advisory_lock(1668113520, hashtext(current_schema()))";
pub(crate) const TRY_LOCK_DEPLOY: &str =
    "SELECT pg_try_advisory_lock(1668113520, hashtext(current_schema()))";
pub(crate) const UNLOCK_DEPLOY: &str =
    "SELECT pg_advisory_unlock(1668113520, hashtext(current_schema()))";

/// Points where a test can stop the deployer as if the process were killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// After the release is recorded, before migrations.
    Migrating,
    /// Part-way through a backfill: set by [`DeployOptions::backfill`]'s
    /// `stop_after_batches`, not by `crash_at`.
    Backfilling,
    /// After migrations, before compiling.
    Compiling,
    /// After compiling, before verification.
    Verifying,
    /// After verification, before the pointer moves.
    Swap,
    /// After the pointer moved in the database, before the in-memory swap.
    AfterCommit,
}

#[derive(Debug, Clone, Default)]
pub struct DeployOptions {
    /// Health monitoring after activation; `None` reads the environment
    /// ([`MonitorConfig::from_env`]).
    pub monitor: Option<MonitorConfig>,
    /// Test hook: stop at this stage without recording a failure, as a crash would.
    #[doc(hidden)]
    pub crash_at: Option<Stage>,
    /// Backfill batch size, and a test hook that stops a backfill part-way
    /// as a crash would (E10-08).
    pub backfill: crate::backfill::BackfillOptions,
}

/// Verifies `token` and the artifact it approves, consumes the token and
/// records the release as `pending` (step 1). Nothing else changes, and on any
/// error no row is written. `expect_commit`, when given, must be the commit the
/// token approves.
pub async fn begin(state: &AppState, token: &str, expect_commit: Option<&str>) -> ApiResult<Uuid> {
    let root = state.config.data_root();
    let approval_key = secrets::approval_key(&root).map_err(ApiError::internal)?;
    let claims = approval::verify(&approval_key, token, Utc::now())?;
    if let Some(commit) = expect_commit
        && commit != claims.commit
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "approval_invalid",
            format!(
                "This approval is for commit {}, not {commit}.",
                short(&claims.commit)
            ),
        ));
    }
    let release_key = secrets::release_key(&root).map_err(ApiError::internal)?;
    let release_dir = dir(state, &claims.commit);
    let manifest = cms_release::verify(&release_dir, &release_key).map_err(artifact_error)?;
    if manifest.commit != claims.commit || manifest.artifact_hash() != claims.artifact {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "approval_invalid",
            "The artifact on disk isn't the one that was approved.",
        ));
    }
    let cr = change_requests::get(&state.pool, &claims.cr)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::FORBIDDEN,
                "approval_invalid",
                "The approved change request no longer exists.",
            )
        })?;
    crate::agent::check_deployable(&state.pool, &cr.id).await?;
    if cr.commit_sha.as_deref() != Some(&claims.commit)
        || cr.artifact_hash.as_deref() != Some(&claims.artifact)
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "approval_invalid",
            "The change request was rebuilt after it was approved. Approve it again.",
        ));
    }
    let modules = serde_json::to_value(&manifest.modules).map_err(ApiError::internal)?;
    let id = Uuid::now_v7();
    let mut tx = state.pool.begin().await?;
    approval::consume(&mut tx, &claims).await?;
    sqlx::query(
        "INSERT INTO releases (id, commit_sha, artifact_hash, change_request_id, approved_by, modules)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(&claims.commit)
    .bind(&claims.artifact)
    .bind(&claims.cr)
    .bind(claims.approver)
    .bind(&modules)
    .execute(&mut *tx)
    .await?;
    audit::record(
        &mut *tx,
        Some(claims.approver),
        "release.deploy",
        Some(&id.to_string()),
        json!({ "change_request": claims.cr, "commit": claims.commit }),
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// Runs a `pending` release through migrations, compilation, verification and
/// activation (steps 2–6). On failure the release is marked `failed` with the
/// reason, and the previous release stays live.
pub async fn run(state: &AppState, id: Uuid, opts: &DeployOptions) -> ApiResult<()> {
    run_inner(state, id, opts, false).await
}

/// Finishes a release that a crash stopped part-way through a backfill
/// (E10-08): its journalled backfills first, then the rest of its migrations
/// and steps 3–6, as [`run`] would have. Approval was checked and consumed by
/// [`begin`]; the artifact is verified again here. A release that is no longer
/// `migrating` (another process finished or failed it) is left alone.
pub async fn resume(state: &AppState, id: Uuid, opts: &DeployOptions) -> ApiResult<()> {
    run_inner(state, id, opts, true).await
}

async fn run_inner(
    state: &AppState,
    id: Uuid,
    opts: &DeployOptions,
    resume: bool,
) -> ApiResult<()> {
    let _local = state.deploy_lock.lock().await;
    let mut lock = state.pool.acquire().await?;
    sqlx::query(LOCK_DEPLOY).execute(&mut *lock).await?;
    if resume {
        let status = super::get(&state.pool, id).await?.map(|r| r.status);
        if status.as_deref() != Some("migrating") {
            let _ = sqlx::query(UNLOCK_DEPLOY).execute(&mut *lock).await;
            return Ok(());
        }
        tracing::info!(release = %id, "resuming a release interrupted during its backfill");
    }
    let result = pipeline(state, id, opts, resume).await;
    let _ = sqlx::query(UNLOCK_DEPLOY).execute(&mut *lock).await;
    match result {
        Ok(()) => Ok(()),
        Err(Failure::Crashed(stage)) => Err(ApiError::internal(format!(
            "deploy stopped at {stage:?} (test hook)"
        ))),
        Err(Failure::Failed(reason)) => {
            tracing::warn!(release = %id, %reason, "release failed");
            let reason: String = reason.chars().take(4000).collect();
            sqlx::query(
                "UPDATE releases SET status = 'failed', failure = $2, updated_at = now()
                  WHERE id = $1 AND status NOT IN ('active', 'superseded', 'rolled_back')",
            )
            .bind(id)
            .bind(&reason)
            .execute(&state.pool)
            .await?;
            audit::record(
                &state.pool,
                None,
                "release.failed",
                Some(&id.to_string()),
                json!({ "reason": reason }),
            )
            .await?;
            crate::agent::release_failed(&state.pool, id, &reason).await?;
            Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "release_failed",
                reason,
            ))
        }
    }
}

/// [`begin`] then [`run`].
pub async fn deploy(
    state: &AppState,
    token: &str,
    expect_commit: Option<&str>,
    opts: &DeployOptions,
) -> ApiResult<Uuid> {
    let id = begin(state, token, expect_commit).await?;
    run(state, id, opts).await?;
    Ok(id)
}

enum Failure {
    Crashed(Stage),
    Failed(String),
}

impl<E: std::fmt::Display> From<E> for Failure {
    fn from(e: E) -> Self {
        Failure::Failed(format!("{e:#}"))
    }
}

fn crash(opts: &DeployOptions, stage: Stage) -> Result<(), Failure> {
    match opts.crash_at {
        Some(s) if s == stage => Err(Failure::Crashed(stage)),
        _ => Ok(()),
    }
}

async fn set_status(state: &AppState, id: Uuid, status: &str) -> Result<(), Failure> {
    sqlx::query("UPDATE releases SET status = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(status)
        .execute(&state.pool)
        .await
        .map_err(|e| Failure::Failed(e.to_string()))?;
    Ok(())
}

async fn pipeline(
    state: &AppState,
    id: Uuid,
    opts: &DeployOptions,
    resume: bool,
) -> Result<(), Failure> {
    let row = super::get(&state.pool, id)
        .await?
        .ok_or_else(|| Failure::Failed("the release doesn't exist".into()))?;
    if row.status != "pending" && !(resume && row.status == "migrating") {
        return Err(Failure::Failed(format!(
            "the release is {}, not pending",
            row.status
        )));
    }
    let release_dir = dir(state, &row.commit_sha);
    let release_ref = ReleaseRef {
        id,
        commit: row.commit_sha.clone(),
    };

    // 2. Expand-only migrations.
    crash(opts, Stage::Migrating)?;
    set_status(state, id, "migrating").await?;
    // Re-verify: the artifact could have changed since `begin`.
    verify_on_disk(state, &release_dir, &row.artifact_hash)?;
    let types =
        release_types(&state.config, &release_dir).context("loading the release's object types")?;
    check_lock(&release_dir, &types)?;
    let pool = state.pool.clone();
    db::with_schema_lock(&state.pool, async {
        // A resumed release finishes the backfills it journalled first.
        crate::backfill::resume(&pool, Some(id), &opts.backfill).await?;
        let plan = db::plan_types(&pool, &types).await?;
        db::apply_plan_with(&pool, &plan, Some(id), &opts.backfill).await
    })
    .await
    .map_err(|e| match e.downcast_ref::<crate::backfill::Stopped>() {
        Some(_) => Failure::Crashed(Stage::Backfilling),
        None => Failure::from(e),
    })?;

    // 3. Compile and link.
    crash(opts, Stage::Compiling)?;
    set_status(state, id, "compiling").await?;
    let set = load_set(state, &release_dir, release_ref.clone(), types).await?;

    // 4. Verify in shadow mode.
    crash(opts, Stage::Verifying)?;
    set_status(state, id, "verifying").await?;
    smoke(state, &set).await?;

    // 5. Swap the live set in this process, run the modules' install /
    // migrate on it (E08-06), then move the pointer so other nodes follow.
    crash(opts, Stage::Swap)?;
    let set = Arc::new(set);
    let baseline = state.active().metrics.snapshot();
    let previous_set = state.previous.load_full();
    let old = state.swap_extensions(set.clone());
    if let Err(why) = crate::extension::lifecycle::install_or_migrate(state, &set).await {
        state.unswap_extensions(old, previous_set);
        return Err(Failure::Failed(why));
    }
    // Removed modules run `uninstall` with their own code and types live, so
    // the old set is put back for it; nothing is marked or purged yet.
    let removed = if old
        .runtime
        .manifests()
        .iter()
        .any(|m| !set.runtime.manifests().iter().any(|n| n.id == m.id))
    {
        state.unswap_extensions(old.clone(), previous_set.clone());
        let removed = crate::extension::lifecycle::uninstall_hooks(state, &old, &set).await;
        state.swap_extensions(set.clone());
        removed
    } else {
        Vec::new()
    };
    if let Err(e) = move_pointer(state, id, row.change_request_id.as_deref(), &removed).await {
        state.unswap_extensions(old, previous_set);
        return Err(Failure::from(e));
    }
    if let Err(crashed) = crash(opts, Stage::AfterCommit) {
        // A process killed here had nothing live afterwards; this one goes
        // back to the old set so recovery has something to do, as on restart.
        state.unswap_extensions(old, previous_set);
        return Err(crashed);
    }
    // Committed: now the removed modules' retention choice applies.
    crate::extension::lifecycle::finish_uninstalls(state, &old.types, &removed).await;
    crate::extension::lifecycle::stop_and_start(state, &old, &set).await;
    tracing::info!(release = %id, commit = %row.commit_sha, "release active");

    // 6. Watch it.
    let config = opts.monitor.clone().unwrap_or_else(MonitorConfig::from_env);
    monitor::spawn(state.clone(), id, baseline, config);
    // 7. Push main to the site's Git remote when it asks for that (E09c-03).
    crate::remote::after_release(state).await;
    Ok(())
}

/// Makes release `id` the active one in the database (the previous active
/// one is superseded), marks the modules it removed uninstalled, and tells
/// the other nodes.
async fn move_pointer(
    state: &AppState,
    id: Uuid,
    change_request: Option<&str>,
    removed: &[crate::extension::lifecycle::Removed],
) -> ApiResult<()> {
    let mut tx = state.pool.begin().await?;
    crate::extension::lifecycle::mark_uninstalled(&mut tx, removed).await?;
    let previous: Option<Uuid> = sqlx::query_scalar(
        "UPDATE releases SET status = 'superseded', deactivated_at = now(), updated_at = now()
          WHERE status = 'active' RETURNING id",
    )
    .fetch_optional(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE releases SET status = 'active', previous_id = $2, activated_at = now(),
                deactivated_at = NULL, updated_at = now()
          WHERE id = $1",
    )
    .bind(id)
    .bind(previous)
    .execute(&mut *tx)
    .await?;
    if let Some(cr) = change_request {
        crate::agent::release_activated(&mut tx, cr, id).await?;
    }
    sqlx::query("SELECT pg_notify('cms_release', $1)")
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

fn verify_on_disk(
    state: &AppState,
    release_dir: &Path,
    artifact_hash: &str,
) -> Result<(), Failure> {
    let key = secrets::release_key(&state.config.data_root())?;
    let manifest = cms_release::verify(release_dir, &key)?;
    if manifest.artifact_hash() != artifact_hash {
        return Err(Failure::Failed(
            "the artifact on disk isn't the one that was approved".into(),
        ));
    }
    Ok(())
}

/// The types the artifact ships must be the ones `migrations.lock` names: what
/// was built is what gets migrated.
fn check_lock(release_dir: &Path, types: &TypeRegistry) -> Result<(), Failure> {
    let lock = cms_release::read_lock(release_dir)?;
    for locked in &lock.types {
        let loaded = types
            .all()
            .iter()
            .find(|t| t.id == locked.id)
            .ok_or_else(|| {
                Failure::Failed(format!(
                    "{} is in migrations.lock but wasn't loaded",
                    locked.id
                ))
            })?;
        if loaded.version != locked.version {
            return Err(Failure::Failed(format!(
                "{} is v{} in migrations.lock but v{} in {}",
                locked.id, locked.version, loaded.version, locked.file
            )));
        }
    }
    Ok(())
}

/// Builds the live set of a verified release whose schema is already applied:
/// modules and theme through the loader, then the registry.
pub(crate) async fn load_set(
    state: &AppState,
    release_dir: &Path,
    release: ReleaseRef,
    types: TypeRegistry,
) -> anyhow::Result<Extensions> {
    let loader = state
        .release_loader()
        .context("this process can't load releases (no release loader is configured)")?;
    let release_id = release.id.to_string();
    let loaded = loader
        .load(state, release_dir, &release_id)
        .await
        .context("compiling the release")?;
    let registry = Registry::build(
        &CoreContracts::for_types(&types),
        &loaded.runtime.manifests(),
    )
    .map_err(|errors| {
        anyhow::anyhow!(
            "the release's registry is invalid:\n{}",
            errors
                .iter()
                .map(|e| format!("- {e}"))
                .collect::<Vec<_>>()
                .join("\n")
        )
    })?;
    let metrics = Arc::new(super::ReleaseMetrics::default());
    // Email templates follow the public theme: the release's when it ships
    // one, else the boot theme's.
    let (renderer, theme_dir) = match loaded.renderer {
        Some(r) => (r, Some(release_dir.join("theme"))),
        None => boot_theme(state),
    };
    Ok(Extensions {
        runtime: metered(loaded.runtime, metrics.clone()),
        registry: Arc::new(registry),
        types: Arc::new(types),
        renderer,
        theme_dir,
        release: Some(release),
        metrics,
    })
}

/// The theme the process booted with (and its directory, when it isn't the
/// configured one), for releases that ship none.
fn boot_theme(state: &AppState) -> (Arc<dyn crate::public::Renderer>, Option<std::path::PathBuf>) {
    let base = state.base.load_full().unwrap_or_else(|| state.active());
    (base.renderer.clone(), base.theme_dir.clone())
}

/// Shadow-mode checks: every module answers its `<id>.health@1` query, when
/// it declares one. (Linking already instantiated nothing; compiling and
/// `instantiate_pre` happened in the loader.)
async fn smoke(state: &AppState, set: &Extensions) -> Result<(), Failure> {
    for manifest in set.runtime.manifests() {
        let health = format!("{}.health@1", manifest.id);
        if !manifest.provides.queries.contains(&health) {
            continue;
        }
        let out = set
            .runtime
            .invoke(
                state,
                Invocation {
                    module: manifest.id.clone(),
                    kind: InvocationKind::Query,
                    name: health.clone(),
                    input: json_to_cbor(&json!({})),
                    caller: None,
                    key: None,
                    request_id: Uuid::now_v7(),
                },
            )
            .await?;
        match out {
            Outcome::Ok(_) => {}
            Outcome::GuestError { code, message } => {
                return Err(Failure::Failed(format!(
                    "{health} failed: {code}: {message}"
                )));
            }
            Outcome::Trap { message } => {
                return Err(Failure::Failed(format!("{health} trapped: {message}")));
            }
        }
    }
    Ok(())
}

/// Rolls the active release `id` back to the release it replaced (or to the
/// boot configuration for the first release), recording `reason`. `by` is
/// `None` for the automatic rollback. Only the code pointer moves; data stays.
/// Returns the release that is active afterwards.
pub async fn rollback(
    state: &AppState,
    id: Uuid,
    reason: &str,
    by: Option<Uuid>,
) -> ApiResult<Option<Uuid>> {
    let _local = state.deploy_lock.lock().await;
    let row = super::get(&state.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if row.status != "active" {
        return Err(ApiError::conflict(
            "not_active",
            format!("That release is {}, not active.", row.status),
        ));
    }
    let target = match row.previous_id {
        Some(prev) => Some(
            super::get(&state.pool, prev)
                .await?
                .ok_or_else(|| ApiError::internal("the previous release row is missing"))?,
        ),
        None => None,
    };
    let set = match &target {
        Some(t) => set_for(state, t).await.map_err(|e| {
            ApiError::new(
                StatusCode::CONFLICT,
                "rollback_unavailable",
                format!("The previous release can't be loaded: {e:#}"),
            )
        })?,
        None => boot_set(state),
    };
    let mut tx = state.pool.begin().await?;
    let moved = sqlx::query(
        "UPDATE releases SET status = 'rolled_back', rollback_reason = $2, rolled_back_by = $3,
                deactivated_at = now(), updated_at = now()
          WHERE id = $1 AND status = 'active'",
    )
    .bind(id)
    .bind(reason)
    .bind(by)
    .execute(&mut *tx)
    .await?;
    if moved.rows_affected() != 1 {
        return Err(ApiError::conflict(
            "not_active",
            "That release is no longer active.",
        ));
    }
    if let Some(t) = &target {
        sqlx::query(
            "UPDATE releases SET status = 'active', activated_at = now(), deactivated_at = NULL,
                    updated_at = now()
              WHERE id = $1",
        )
        .bind(t.id)
        .execute(&mut *tx)
        .await?;
    }
    audit::record(
        &mut *tx,
        by,
        "release.rollback",
        Some(&id.to_string()),
        json!({ "reason": reason, "to": target.as_ref().map(|t| t.id), "automatic": by.is_none() }),
    )
    .await?;
    sqlx::query("SELECT pg_notify('cms_release', $1)")
        .bind(
            target
                .as_ref()
                .map(|t| t.id.to_string())
                .unwrap_or_default(),
        )
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    crate::extension::lifecycle::switch(state, set).await;
    tracing::warn!(release = %id, to = ?target.as_ref().map(|t| t.id), %reason, "release rolled back");
    crate::agent::release_rolled_back(&state.pool, id, reason).await?;
    Ok(target.map(|t| t.id))
}

/// The live set for release row `r`: the one kept in memory (N-1) when it
/// matches, otherwise loaded from its artifact (no migrations: they ran when it
/// was first deployed).
pub(crate) async fn set_for(
    state: &AppState,
    r: &super::Release,
) -> anyhow::Result<Arc<Extensions>> {
    if let Some(prev) = state.previous.load_full()
        && prev.release.as_ref().map(|x| x.id) == Some(r.id)
    {
        return Ok(prev);
    }
    if let Some(cur) = state.active().release.as_ref()
        && cur.id == r.id
    {
        return Ok(state.active());
    }
    let release_dir = dir(state, &r.commit_sha);
    let key = secrets::release_key(&state.config.data_root())?;
    let manifest = cms_release::verify(&release_dir, &key)?;
    anyhow::ensure!(
        manifest.artifact_hash() == r.artifact_hash,
        "the artifact on disk for {} isn't the one that was released",
        short(&r.commit_sha)
    );
    let types = release_types(&state.config, &release_dir)?;
    let release = ReleaseRef {
        id: r.id,
        commit: r.commit_sha.clone(),
    };
    Ok(Arc::new(
        load_set(state, &release_dir, release, types).await?,
    ))
}

/// The boot configuration (no release).
pub(crate) fn boot_set(state: &AppState) -> Arc<Extensions> {
    match state.base.load_full() {
        Some(base) => base,
        // Never replaced yet: the active set is the boot set.
        None => state.active(),
    }
}

pub(crate) fn short(commit: &str) -> &str {
    &commit[..commit.len().min(12)]
}
