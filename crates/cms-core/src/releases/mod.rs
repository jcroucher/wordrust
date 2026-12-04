//! Releases (M0.5 group E, ADR-009, `docs/ops/releases.md`).
//!
//! A release is an immutable artifact under `data/releases/<commit>/`
//! ([`cms_release`]) plus a row in `releases`. The deployer ([`deploy`]):
//!
//! 1. verifies the approval token ([`approval`]) and the artifact's signature
//!    and hashes; consumes the token and records the release (`pending`);
//! 2. applies expand-only schema migrations, journalled (`migrating`);
//! 3. compiles the modules and loads the theme (`compiling`);
//! 4. builds the registry and runs health queries in shadow mode (`verifying`);
//! 5. moves the pointer in one transaction and swaps the live set in memory
//!    (`active`), notifying other processes (`NOTIFY cms_release`);
//! 6. watches error and trap rates and rolls back on a regression ([`monitor`]).
//!
//! At startup [`recover`] fails interrupted deploys and loads the active
//! release. Data is never rolled back: migrations are expand-only.

pub mod approval;
pub mod change_requests;
pub mod cleanup;
mod deploy;
mod loader;
mod metrics;
pub mod monitor;
mod recover;
mod window;

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::secrets;
use crate::state::AppState;

pub use deploy::{DeployOptions, Stage, begin, deploy, resume, rollback, run};
pub use loader::{LoadedRelease, ReleaseLoader, release_types};
pub use metrics::{ReleaseMetrics, Snapshot, count_responses, metered};
pub use monitor::MonitorConfig;
pub use recover::{listen, recover, recover_with, sync_active};
pub use window::{DEFAULT_WINDOW, rollback_to, window, window_size};

/// Which release a live set came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReleaseRef {
    pub id: Uuid,
    pub commit: String,
}

/// A row of `releases`.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Release {
    pub id: Uuid,
    pub commit_sha: String,
    pub artifact_hash: String,
    pub change_request_id: Option<String>,
    pub approved_by: Option<Uuid>,
    pub status: String,
    pub previous_id: Option<Uuid>,
    pub modules: Value,
    pub failure: Option<String>,
    pub rollback_reason: Option<String>,
    pub rolled_back_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub activated_at: Option<DateTime<Utc>>,
    pub deactivated_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

macro_rules! release_columns {
    () => {
        "id, commit_sha, artifact_hash, change_request_id, approved_by, status, previous_id,
         modules, failure, rollback_reason, rolled_back_by, created_at, activated_at,
         deactivated_at, updated_at"
    };
}

pub async fn get(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Release>> {
    sqlx::query_as(concat!(
        "SELECT ",
        release_columns!(),
        " FROM releases WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn active(pool: &PgPool) -> sqlx::Result<Option<Release>> {
    sqlx::query_as(concat!(
        "SELECT ",
        release_columns!(),
        " FROM releases WHERE status = 'active'"
    ))
    .fetch_optional(pool)
    .await
}

/// The newest releases first, with the change request's title and the
/// approver's name for the timeline (E07-07).
pub async fn timeline(pool: &PgPool, limit: i64) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<(sqlx::types::Json<Value>,)> = sqlx::query_as(
        "SELECT jsonb_build_object(
                  'id', r.id, 'commit_sha', r.commit_sha, 'artifact_hash', r.artifact_hash,
                  'status', r.status, 'previous_id', r.previous_id, 'modules', r.modules,
                  'failure', r.failure, 'rollback_reason', r.rollback_reason,
                  'rolled_back_automatically', r.status = 'rolled_back' AND r.rolled_back_by IS NULL,
                  'rolled_back_by', rb.display_name,
                  'created_at', r.created_at, 'activated_at', r.activated_at,
                  'deactivated_at', r.deactivated_at,
                  'change_request', CASE WHEN cr.id IS NULL THEN NULL
                                         ELSE jsonb_build_object('id', cr.id, 'title', cr.title) END,
                  'approved_by', ap.display_name)
           FROM releases r
           LEFT JOIN change_requests cr ON cr.id = r.change_request_id
           LEFT JOIN users ap ON ap.id = r.approved_by
           LEFT JOIN users rb ON rb.id = r.rolled_back_by
          ORDER BY r.created_at DESC, r.id DESC
          LIMIT $1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(v,)| v.0).collect())
}

/// `data/releases/<commit>/`.
pub fn dir(state: &AppState, commit: &str) -> PathBuf {
    state.config.data_root().releases().join(commit)
}

/// Copies an assembled artifact into `data/releases/<commit>/` and seals it
/// with the deployer key (for the builder's hand-off and `cms release
/// activate`). Returns the manifest; its artifact hash is what an approval binds.
pub fn install_artifact(state: &AppState, src: &Path) -> ApiResult<cms_release::Manifest> {
    let root = state.config.data_root();
    let key = secrets::release_key(&root).map_err(ApiError::internal)?;
    let (manifest, _) =
        cms_release::install(src, &root.releases(), &key).map_err(artifact_error)?;
    Ok(manifest)
}

pub(crate) fn artifact_error(e: cms_release::ReleaseError) -> ApiError {
    ApiError::new(
        axum::http::StatusCode::UNPROCESSABLE_ENTITY,
        "artifact_invalid",
        format!("The release artifact is invalid: {e}"),
    )
}
