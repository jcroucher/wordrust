//! Manual rollback to any release in the rollback window (E10-06).
//!
//! The window is the last [`window_size`] releases that were live (default 10,
//! `CMS_ROLLBACK_WINDOW`), newest activation first. An admin with a fresh
//! step-up can repoint the site to any of them, not only the previous one
//! ([`super::rollback`]). Data is never rolled back; because migrations are
//! expand-only, the database still has every column an older release reads.
//! The one prerequisite checked is that each object type the target's
//! `migrations.lock` expects is applied at that version or newer (it can only
//! be missing after restoring an older database).

use axum::http::StatusCode;
use serde_json::json;
use uuid::Uuid;

use super::deploy::{set_for, short};
use super::{Release, dir};
use crate::audit;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub const DEFAULT_WINDOW: i64 = 10;

/// How many recently live releases can be rolled back to.
pub fn window_size() -> i64 {
    std::env::var("CMS_ROLLBACK_WINDOW")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|n| (1..=1000).contains(n))
        .unwrap_or(DEFAULT_WINDOW)
}

/// Ids of the releases in the window, newest activation first.
pub async fn window(pool: &sqlx::PgPool) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT id FROM releases WHERE activated_at IS NOT NULL
          ORDER BY activated_at DESC, id DESC LIMIT $1",
    )
    .bind(window_size())
    .fetch_all(pool)
    .await
}

/// Makes release `target` live again, from any release in the window. The
/// release live now is marked `rolled_back` with `reason`. Returns the id of
/// the release it replaced, if any.
pub async fn rollback_to(
    state: &AppState,
    target: Uuid,
    reason: &str,
    by: Option<Uuid>,
) -> ApiResult<Option<Uuid>> {
    let _local = state.deploy_lock.lock().await;
    let row = super::get(&state.pool, target)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if row.status == "active" {
        return Err(ApiError::conflict(
            "already_active",
            "That release is already live.",
        ));
    }
    if !window(&state.pool).await?.contains(&target) {
        return Err(ApiError::conflict(
            "outside_window",
            format!(
                "Release {} is outside the rollback window (the last {} live releases).",
                short(&row.commit_sha),
                window_size()
            ),
        ));
    }
    check_schema(state, &row).await?;
    let set = set_for(state, &row).await.map_err(|e| {
        ApiError::new(
            StatusCode::CONFLICT,
            "rollback_unavailable",
            format!("Release {} can't be loaded: {e:#}", short(&row.commit_sha)),
        )
    })?;
    let current = super::active(&state.pool).await?;
    let mut tx = state.pool.begin().await?;
    if let Some(cur) = &current {
        let moved = sqlx::query(
            "UPDATE releases SET status = 'rolled_back', rollback_reason = $2, rolled_back_by = $3,
                    deactivated_at = now(), updated_at = now()
              WHERE id = $1 AND status = 'active'",
        )
        .bind(cur.id)
        .bind(reason)
        .bind(by)
        .execute(&mut *tx)
        .await?;
        if moved.rows_affected() != 1 {
            return Err(ApiError::conflict(
                "not_active",
                "The live release changed meanwhile. Reload and try again.",
            ));
        }
    }
    let activated = sqlx::query(
        "UPDATE releases SET status = 'active', activated_at = now(), deactivated_at = NULL,
                updated_at = now()
          WHERE id = $1 AND status IN ('superseded', 'rolled_back')",
    )
    .bind(target)
    .execute(&mut *tx)
    .await?;
    if activated.rows_affected() != 1 {
        return Err(ApiError::conflict(
            "not_reactivatable",
            format!("That release is {}; it can't be made live.", row.status),
        ));
    }
    audit::record(
        &mut *tx,
        by,
        "release.rollback",
        current.as_ref().map(|c| c.id.to_string()).as_deref(),
        json!({ "reason": reason, "to": target, "automatic": by.is_none(), "manual_target": true }),
    )
    .await?;
    sqlx::query("SELECT pg_notify('cms_release', $1)")
        .bind(target.to_string())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    crate::extension::lifecycle::switch(state, set).await;
    tracing::warn!(to = %target, from = ?current.as_ref().map(|c| c.id), %reason, "rolled back to an earlier release");
    if let Some(cur) = &current {
        crate::agent::release_rolled_back(&state.pool, cur.id, reason).await?;
    }
    Ok(current.map(|c| c.id))
}

/// Refuses when the database lacks an object type (or version) the release
/// expects. Expand-only migrations make newer versions safe for older code.
async fn check_schema(state: &AppState, row: &Release) -> ApiResult<()> {
    let lock = match cms_release::read_lock(&dir(state, &row.commit_sha)) {
        Ok(lock) => lock,
        // A missing artifact is reported by the load that follows.
        Err(_) => return Ok(()),
    };
    let mut missing = Vec::new();
    for t in &lock.types {
        let applied: Option<i32> =
            sqlx::query_scalar("SELECT version FROM object_types WHERE id = $1")
                .bind(&t.id)
                .fetch_optional(&state.pool)
                .await?;
        if applied.is_none_or(|v| i64::from(v) < i64::from(t.version)) {
            missing.push(format!("{} v{}", t.id, t.version));
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(ApiError::conflict(
            "schema_missing",
            format!(
                "The database lacks what release {} expects: {}. Deploy it again instead.",
                short(&row.commit_sha),
                missing.join(", ")
            ),
        ))
    }
}
