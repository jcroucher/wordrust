//! Change requests as the AI agent drives them (E12-03, `docs/ai-agent.md` §2).
//!
//! `cms` and the `builder` share this module: `cms` records what humans do
//! (chat, plan approval, approve & deploy, request changes, resume, discard)
//! and enqueues `builder.agent.run`; the builder runs the agent loop and moves
//! the change request through the agent's states. Both go through
//! [`transition`], which rejects illegal moves and writes an event and an
//! audit row for every legal one.
//!
//! ```text
//! intake → planned → plan_approved → implementing ⇄ checks → ready → approved
//!        → merged → released → monitored
//!                            ↘ rolled_back
//! any working state → failed | interrupted | discarded
//! ```
//!
//! `open` is a manual change request (`cms release activate`):
//! `open → approved → released`. External commits (source `external`, pulled
//! from the remote or found on `main`, E09c-04) start `open` too, but only the
//! checks gate moves them on: `open → checks → ready → approved → merged →
//! released`; red checks leave them `failed`. Approval refuses an `open`
//! change that isn't manual.
//!
//! The agent's conversation lives in `agent_runs` ([`Run`]); a run that waits
//! for a human has a [`Pending`] tool call whose answer a human action fills.

mod actions;
pub mod status;

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::audit;
use crate::error::{ApiError, ApiResult};
use crate::jobs::{self, NewJob};

pub use actions::*;

pub const OPEN: &str = "open";
pub const INTAKE: &str = "intake";
pub const PLANNED: &str = "planned";
pub const PLAN_APPROVED: &str = "plan_approved";
pub const IMPLEMENTING: &str = "implementing";
pub const CHECKS: &str = "checks";
pub const READY: &str = "ready";
pub const APPROVED: &str = "approved";
pub const MERGED: &str = "merged";
pub const RELEASED: &str = "released";
pub const MONITORED: &str = "monitored";
pub const FAILED: &str = "failed";
pub const INTERRUPTED: &str = "interrupted";
pub const DISCARDED: &str = "discarded";
pub const ROLLED_BACK: &str = "rolled_back";

/// Every state.
pub const STATES: &[&str] = &[
    OPEN,
    INTAKE,
    PLANNED,
    PLAN_APPROVED,
    IMPLEMENTING,
    CHECKS,
    READY,
    APPROVED,
    MERGED,
    RELEASED,
    MONITORED,
    FAILED,
    INTERRUPTED,
    DISCARDED,
    ROLLED_BACK,
];

/// States in which the builder is (or should be) working on the change
/// request. A builder that starts and finds one with a running agent marks it
/// `interrupted` (E09d-04).
pub const WORKING: &[&str] = &[INTAKE, PLAN_APPROVED, IMPLEMENTING, CHECKS];

/// States a change request never leaves.
pub const TERMINAL: &[&str] = &[DISCARDED, ROLLED_BACK];

/// Whether `from → to` is a legal move. `interrupted` may only go back to the
/// state it interrupted (checked in [`transition`]) or be discarded.
pub fn allowed(from: &str, to: &str) -> bool {
    let next: &[&str] = match from {
        // `checks`: an external change request going through the gate.
        OPEN => &[APPROVED, CHECKS, DISCARDED],
        INTAKE => &[PLANNED, FAILED, INTERRUPTED, DISCARDED],
        PLANNED => &[PLAN_APPROVED, INTAKE, DISCARDED],
        PLAN_APPROVED => &[IMPLEMENTING, FAILED, INTERRUPTED, DISCARDED],
        IMPLEMENTING => &[CHECKS, FAILED, INTERRUPTED, DISCARDED],
        CHECKS => &[READY, IMPLEMENTING, FAILED, INTERRUPTED, DISCARDED],
        READY => &[APPROVED, IMPLEMENTING, DISCARDED],
        // `ready`: the approval was withdrawn before anything was minted.
        APPROVED => &[MERGED, RELEASED, READY, FAILED],
        MERGED => &[RELEASED, FAILED],
        RELEASED => &[MONITORED, ROLLED_BACK],
        MONITORED => &[ROLLED_BACK],
        // `intake`: it failed before a plan was approved (a retry plans again).
        FAILED => &[INTAKE, IMPLEMENTING, DISCARDED],
        INTERRUPTED => &[INTAKE, PLAN_APPROVED, IMPLEMENTING, CHECKS, DISCARDED],
        _ => &[],
    };
    next.contains(&to)
}

/// A change request with the agent's columns.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ChangeRequest {
    pub id: String,
    pub title: String,
    pub status: String,
    pub source: String,
    pub request: Option<String>,
    pub branch: Option<String>,
    pub commit_sha: Option<String>,
    pub artifact_hash: Option<String>,
    pub plan: Option<Value>,
    pub summary: Option<String>,
    pub review: Option<Value>,
    pub failure: Option<String>,
    pub interrupted_from: Option<String>,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub merged_sha: Option<String>,
    pub release_id: Option<Uuid>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Asked from the visual editor about one element (E16a-11): `{theme,
    /// template, cms_id, section, label, files}`. The checks gate fails
    /// changes outside `files` until the scope is widened (cleared).
    pub scope: Option<Value>,
}

macro_rules! cr_columns {
    () => {
        "id, title, status, source, request, branch, commit_sha, artifact_hash, plan, summary,
         review, failure, interrupted_from, agent, model, merged_sha, release_id, created_by,
         created_at, updated_at, scope"
    };
}

pub async fn get(db: &PgPool, id: &str) -> sqlx::Result<Option<ChangeRequest>> {
    sqlx::query_as(concat!(
        "SELECT ",
        cr_columns!(),
        " FROM change_requests WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// The newest change requests first.
pub async fn list(db: &PgPool, limit: i64) -> sqlx::Result<Vec<ChangeRequest>> {
    sqlx::query_as(concat!(
        "SELECT ",
        cr_columns!(),
        " FROM change_requests ORDER BY created_at DESC, id DESC LIMIT $1"
    ))
    .bind(limit)
    .fetch_all(db)
    .await
}

fn illegal(from: &str, to: &str) -> ApiError {
    ApiError::conflict(
        "illegal_transition",
        format!("A change request can't go from {from} to {to}."),
    )
}

/// Moves change request `id` to `to`, if that's legal from where it is.
/// Records a `transition` event (with `data`) and an audit row. Returns the
/// state it left. `actor` is the human, or `None` for the agent and system.
pub async fn transition(
    conn: &mut PgConnection,
    id: &str,
    to: &str,
    actor: Option<Uuid>,
    data: Value,
) -> ApiResult<String> {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT status, interrupted_from FROM change_requests WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let (from, interrupted_from) = row.ok_or_else(ApiError::not_found)?;
    if !allowed(&from, to) {
        return Err(illegal(&from, to));
    }
    if from == INTERRUPTED && to != DISCARDED && interrupted_from.as_deref() != Some(to) {
        return Err(illegal(&from, to));
    }
    sqlx::query(
        "UPDATE change_requests
            SET status = $2,
                interrupted_from = CASE WHEN $2 = 'interrupted' THEN $3 ELSE NULL END,
                failure = CASE WHEN $2 IN ('failed', 'rolled_back') THEN failure ELSE NULL END,
                updated_at = now()
          WHERE id = $1",
    )
    .bind(id)
    .bind(to)
    .bind(&from)
    .execute(&mut *conn)
    .await?;
    record_event(
        &mut *conn,
        id,
        actor,
        "transition",
        Some(&from),
        Some(to),
        data.clone(),
    )
    .await?;
    audit::record(
        &mut *conn,
        actor,
        "change_request.transition",
        Some(id),
        json!({ "from": from, "to": to, "data": data }),
    )
    .await?;
    Ok(from)
}

/// [`transition`] in its own transaction.
pub async fn transition_pool(
    db: &PgPool,
    id: &str,
    to: &str,
    actor: Option<Uuid>,
    data: Value,
) -> ApiResult<String> {
    let mut tx = db.begin().await?;
    let from = transition(&mut tx, id, to, actor, data).await?;
    tx.commit().await?;
    Ok(from)
}

/// Moves to `failed` (when legal) and records why.
pub async fn fail(db: &PgPool, id: &str, reason: &str) -> ApiResult<()> {
    let reason: String = reason.chars().take(4000).collect();
    let mut tx = db.begin().await?;
    transition(&mut tx, id, FAILED, None, json!({ "reason": reason })).await?;
    sqlx::query("UPDATE change_requests SET failure = $2 WHERE id = $1")
        .bind(id)
        .bind(&reason)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn record_event(
    conn: &mut PgConnection,
    id: &str,
    actor: Option<Uuid>,
    kind: &str,
    from: Option<&str>,
    to: Option<&str>,
    data: Value,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO change_request_events (change_request_id, actor, kind, from_status, to_status, data)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(actor)
    .bind(kind)
    .bind(from)
    .bind(to)
    .bind(data)
    .execute(conn)
    .await?;
    Ok(())
}

/// The timeline, oldest first.
pub async fn events(db: &PgPool, id: &str) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<(sqlx::types::Json<Value>,)> = sqlx::query_as(
        "SELECT jsonb_build_object('id', e.id, 'kind', e.kind, 'from', e.from_status,
                  'to', e.to_status, 'data', e.data, 'at', e.created_at,
                  'actor', u.display_name)
           FROM change_request_events e LEFT JOIN users u ON u.id = e.actor
          WHERE e.change_request_id = $1 ORDER BY e.id",
    )
    .bind(id)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|(v,)| v.0).collect())
}

/// Builder job names (the payloads match `builder::service::BuilderJob`).
pub const JOB_AGENT: &str = "builder.agent.run";
pub const JOB_MERGE: &str = "builder.cr.merge";
pub const JOB_DISCARD: &str = "builder.cr.discard";
/// Commit a theme switch to the site repo's `site.toml` (E06-10), or a
/// published visual-editor draft's files (E16a-09).
pub const JOB_THEME: &str = "builder.theme.commit";
/// Convert an uploaded WordPress theme into a change request (E16b-06).
pub const JOB_THEME_IMPORT: &str = "builder.theme.import";
/// Add the schema files a WordPress migration's plugin importers made
/// (CPT UI types, E16c) as a change request.
pub const JOB_SCHEMAS: &str = "builder.schemas.add";
/// Commit a user's visual-editor draft to `drafts/<user>`, or delete the
/// branch when the draft is gone (E16a-08).
pub const JOB_DRAFT: &str = "builder.draft.commit";

/// Enqueues a builder job. Builder jobs aren't retried: a failure is a result.
pub async fn enqueue_builder(
    conn: &mut PgConnection,
    name: &str,
    payload: Value,
) -> sqlx::Result<()> {
    let mut job = NewJob::new(name, payload.to_string().into_bytes());
    job.max_attempts = 1;
    jobs::enqueue(conn, job).await?;
    Ok(())
}

/// Asks the builder to advance the agent of change request `id`.
pub async fn enqueue_agent(conn: &mut PgConnection, id: &str) -> sqlx::Result<()> {
    enqueue_builder(
        conn,
        JOB_AGENT,
        json!({ "job": "agent", "change_request": id }),
    )
    .await
}

/// What a waiting run waits for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    /// `questions` (user_ask), `plan` (plan_submit), `review` (cr_submit) or
    /// `message` (the agent replied in text and waits for the user).
    pub kind: String,
    /// The tool call the answer becomes the result of (none for `message`).
    #[serde(default)]
    pub tool_use_id: Option<String>,
    /// What the agent asked, for the card.
    #[serde(default)]
    pub prompt: Value,
    /// The human's answer, once given.
    #[serde(default)]
    pub answer: Option<Value>,
}

/// One agent conversation (`agent_runs`).
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Run {
    pub id: Uuid,
    pub change_request_id: String,
    pub provider: String,
    pub model: String,
    pub state: String,
    pub system: String,
    pub context: sqlx::types::Json<Value>,
    pub messages: sqlx::types::Json<Value>,
    pub partial: sqlx::types::Json<Value>,
    pub pending: Option<sqlx::types::Json<Pending>>,
    pub iterations: i32,
    pub turns: i32,
    pub questions: i32,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub async fn run_for(db: &PgPool, cr: &str) -> sqlx::Result<Option<Run>> {
    sqlx::query_as("SELECT * FROM agent_runs WHERE change_request_id = $1")
        .bind(cr)
        .fetch_optional(db)
        .await
}

/// Answers the run's pending question. `kinds` are the pending kinds this
/// answer fits.
pub(crate) async fn answer_pending(
    conn: &mut PgConnection,
    cr: &str,
    kinds: &[&str],
    answer: Value,
) -> ApiResult<()> {
    let pending: Option<Option<sqlx::types::Json<Pending>>> = sqlx::query_scalar(
        "SELECT pending FROM agent_runs WHERE change_request_id = $1 FOR UPDATE",
    )
    .bind(cr)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(Some(sqlx::types::Json(mut p))) = pending else {
        return Err(ApiError::conflict(
            "not_waiting",
            "The agent isn't waiting for an answer.",
        ));
    };
    if !kinds.contains(&p.kind.as_str()) {
        return Err(ApiError::conflict(
            "not_waiting",
            format!("The agent is waiting for {}, not this.", p.kind),
        ));
    }
    p.answer = Some(answer);
    sqlx::query(
        "UPDATE agent_runs SET pending = $2, state = 'idle', updated_at = now()
          WHERE change_request_id = $1",
    )
    .bind(cr)
    .bind(sqlx::types::Json(&p))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Whether a change request may be deployed now: agent change requests only
/// once their approved commit is merged into main (so live code is always in
/// the site's history).
pub async fn check_deployable(db: &PgPool, id: &str) -> ApiResult<()> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT status, source FROM change_requests WHERE id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?;
    match row {
        Some((status, source)) if source != "manual" && status != MERGED => Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_merged",
            format!("This change is {status}; it can be deployed once the builder has merged it."),
        )),
        _ => Ok(()),
    }
}

/// The deployer moved the pointer to this change request's release.
pub(crate) async fn release_activated(
    conn: &mut PgConnection,
    id: &str,
    release: Uuid,
) -> ApiResult<()> {
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM change_requests WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    if status.as_deref().is_some_and(|s| allowed(s, RELEASED)) {
        transition(conn, id, RELEASED, None, json!({ "release": release })).await?;
    }
    sqlx::query("UPDATE change_requests SET release_id = $2 WHERE id = $1")
        .bind(id)
        .bind(release)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Moves the change request of `release` to `to` (with `reason` as the
/// failure), when that's legal from its current state.
async fn release_outcome(
    db: &PgPool,
    release: Uuid,
    to: &str,
    reason: Option<&str>,
) -> ApiResult<()> {
    let cr: Option<Option<String>> =
        sqlx::query_scalar("SELECT change_request_id FROM releases WHERE id = $1")
            .bind(release)
            .fetch_optional(db)
            .await?;
    let Some(Some(cr)) = cr else { return Ok(()) };
    let mut tx = db.begin().await?;
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM change_requests WHERE id = $1 FOR UPDATE")
            .bind(&cr)
            .fetch_optional(&mut *tx)
            .await?;
    if status.as_deref().is_some_and(|s| allowed(s, to)) {
        transition(
            &mut tx,
            &cr,
            to,
            None,
            json!({ "release": release, "reason": reason }),
        )
        .await?;
        if let Some(r) = reason {
            sqlx::query("UPDATE change_requests SET failure = $2 WHERE id = $1")
                .bind(&cr)
                .bind(r)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// The release passed its health window.
pub async fn release_watched(db: &PgPool, release: Uuid) -> ApiResult<()> {
    release_outcome(db, release, MONITORED, None).await
}

/// The release was rolled back (automatically or by a human).
pub async fn release_rolled_back(db: &PgPool, release: Uuid, reason: &str) -> ApiResult<()> {
    release_outcome(db, release, ROLLED_BACK, Some(reason)).await
}

/// The release failed before going live.
pub async fn release_failed(db: &PgPool, release: Uuid, reason: &str) -> ApiResult<()> {
    release_outcome(db, release, FAILED, Some(reason)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_happy_path_is_legal() {
        let path = [
            INTAKE,
            PLANNED,
            PLAN_APPROVED,
            IMPLEMENTING,
            CHECKS,
            IMPLEMENTING,
            CHECKS,
            READY,
            APPROVED,
            MERGED,
            RELEASED,
            MONITORED,
            ROLLED_BACK,
        ];
        for w in path.windows(2) {
            assert!(allowed(w[0], w[1]), "{} → {}", w[0], w[1]);
        }
        assert!(allowed(OPEN, APPROVED) && allowed(APPROVED, RELEASED));
        assert!(allowed(READY, IMPLEMENTING), "request changes");
        assert!(allowed(PLANNED, INTAKE), "revise the plan");
    }

    #[test]
    fn illegal_moves_are_refused() {
        for (from, to) in [
            (INTAKE, IMPLEMENTING),  // no work before the plan is approved
            (PLANNED, IMPLEMENTING), // the plan needs approval first
            (IMPLEMENTING, READY),   // only through the checks
            (CHECKS, APPROVED),      // approval needs ready
            (READY, MERGED),         // merging needs approval
            (READY, RELEASED),
            (APPROVED, MONITORED),
            (DISCARDED, INTAKE),     // terminal
            (ROLLED_BACK, RELEASED), // terminal
            (RELEASED, APPROVED),
            (OPEN, MERGED),
            ("bogus", INTAKE),
        ] {
            assert!(!allowed(from, to), "{from} → {to} should be refused");
        }
        for t in TERMINAL {
            assert!(STATES.iter().all(|s| !allowed(t, s)));
        }
    }
}
