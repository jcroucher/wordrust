//! Change requests, minimal: what an approval binds (E10-02). Group G (the
//! agent) adds the plan, transcript, checks and its state machine.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ChangeRequest {
    pub id: String,
    pub title: String,
    pub status: String,
    pub branch: Option<String>,
    pub commit_sha: Option<String>,
    pub artifact_hash: Option<String>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The selected columns, as a macro so queries stay `&'static str` (sqlx 0.9
/// refuses dynamic SQL strings).
macro_rules! columns {
    () => {
        "id, title, status, branch, commit_sha, artifact_hash, created_by, created_at, updated_at"
    };
}

/// A new change request id: `cr_` + a UUID v7 in hex (time-ordered).
pub fn new_id() -> String {
    format!("cr_{}", Uuid::now_v7().simple())
}

pub async fn create(
    pool: &PgPool,
    title: &str,
    created_by: Option<Uuid>,
) -> ApiResult<ChangeRequest> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(ApiError::field(
            "title",
            "Give the change a title of up to 200 characters.",
        ));
    }
    let id = new_id();
    Ok(sqlx::query_as(concat!(
        "INSERT INTO change_requests (id, title, branch, created_by) VALUES ($1, $2, $3, $4)
         RETURNING ",
        columns!()
    ))
    .bind(&id)
    .bind(title)
    .bind(format!("cr/{id}"))
    .bind(created_by)
    .fetch_one(pool)
    .await?)
}

pub async fn get(pool: &PgPool, id: &str) -> ApiResult<Option<ChangeRequest>> {
    Ok(sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM change_requests WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

/// Records the commit and artifact a change request would release. Changing
/// either invalidates earlier approvals, because tokens bind both.
pub async fn set_artifact(
    pool: &PgPool,
    id: &str,
    commit_sha: &str,
    artifact_hash: &str,
) -> ApiResult<ChangeRequest> {
    sqlx::query_as(concat!(
        "UPDATE change_requests SET commit_sha = $2, artifact_hash = $3, updated_at = now()
          WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(id)
    .bind(commit_sha)
    .bind(artifact_hash)
    .fetch_optional(pool)
    .await?
    .ok_or_else(ApiError::not_found)
}

pub(crate) async fn set_status(
    conn: &mut sqlx::PgConnection,
    id: &str,
    status: &str,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE change_requests SET status = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(status)
        .execute(conn)
        .await?;
    Ok(())
}
