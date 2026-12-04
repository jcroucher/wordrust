//! Confirmations for destructive tool calls (E13-13, ADR-010).
//!
//! A call that changes the public site (publishing, and changing or trashing
//! live content: the calls that need `content:publish`) or runs a command its
//! module marks `destructive` doesn't run until the user confirms it:
//!
//! - **2026-07-28** (MRTR, SEP-2322): the first call gets `input_required`
//!   with one elicitation, `confirm`, and a `requestState`. The client asks
//!   the user and calls again with the answer and the state. The state is a
//!   random handle to a row in `mcp_confirmations` (only its SHA-256 is
//!   stored): single use, five minutes, and bound to the caller, the tool and
//!   the arguments, so it can't be replayed or carried to another call.
//! - **2025-11-25**: the server sends `elicitation/create` on the session and
//!   waits for the answer.
//!
//! A client that can't elicit gets `confirmation_required` and nothing runs.
//! Drafts aren't confirmed: they aren't public and keep revisions.

use chrono::{Duration, Utc};
use rmcp::model::{
    ElicitRequest, ElicitRequestParams, ElicitResult, ElicitationAction, InputRequest,
    InputResponses,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use super::tokens::Principal;
use crate::error::{ApiError, ApiResult};

/// How long a confirmation waits for its answer.
pub const TTL_MINUTES: i64 = 5;
/// The key of the confirmation in `inputRequests` and `inputResponses`.
pub const KEY: &str = "confirm";

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn args_digest(tool: &str, args: &Map<String, Value>) -> String {
    sha256(&serde_json::to_vec(&json!([tool, args])).unwrap_or_default())
}

/// The elicitation the user answers. Its form has no fields: accepting it is
/// the confirmation.
pub fn request(message: &str) -> ElicitRequestParams {
    ElicitRequestParams::FormElicitationParams {
        meta: None,
        message: message.to_string(),
        requested_schema: serde_json::from_value(json!({ "type": "object", "properties": {} }))
            .expect("an empty form is a valid elicitation schema"),
    }
}

pub fn input_request(message: &str) -> InputRequest {
    InputRequest::Elicitation(ElicitRequest::new(request(message)))
}

/// Whether the user accepted, from an elicitation result.
pub fn accepted(result: &ElicitResult) -> bool {
    result.action == ElicitationAction::Accept
}

/// The answer in `inputResponses`, if it's there and well formed.
pub fn answer(responses: Option<&InputResponses>) -> Option<bool> {
    let r: ElicitResult = serde_json::from_value(responses?.get(KEY)?.clone()).ok()?;
    Some(accepted(&r))
}

/// Records a pending confirmation of `tool` with `args` by `p`, returning
/// the `requestState` handle.
pub async fn issue(
    pool: &PgPool,
    p: &Principal,
    tool: &str,
    args: &Map<String, Value>,
) -> ApiResult<String> {
    let state = hex::encode(rand::random::<[u8; 32]>());
    sqlx::query(
        "INSERT INTO mcp_confirmations
           (state_hash, user_id, token_id, client_id, tool, args_sha256, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(sha256(state.as_bytes()))
    .bind(p.user_id)
    .bind(p.token_id)
    .bind(&p.client_id)
    .bind(tool)
    .bind(args_digest(tool, args))
    .bind(Utc::now() + Duration::minutes(TTL_MINUTES))
    .execute(pool)
    .await?;
    Ok(state)
}

/// Spends `state`: true when it was issued to `p` for this very call and
/// hasn't expired. Spent either way, so an answer can't be retried.
pub async fn redeem(
    pool: &PgPool,
    p: &Principal,
    tool: &str,
    args: &Map<String, Value>,
    state: &str,
) -> ApiResult<bool> {
    let row: Option<(bool,)> = sqlx::query_as(
        "DELETE FROM mcp_confirmations WHERE state_hash = $1
         RETURNING user_id = $2
               AND token_id IS NOT DISTINCT FROM $3
               AND client_id IS NOT DISTINCT FROM $4
               AND tool = $5 AND args_sha256 = $6
               AND expires_at > now()",
    )
    .bind(sha256(state.as_bytes()))
    .bind(p.user_id)
    .bind(p.token_id)
    .bind(&p.client_id)
    .bind(tool)
    .bind(args_digest(tool, args))
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some_and(|(ok,)| ok))
}

/// Deletes expired confirmations (the OAuth sweep job runs it).
pub async fn sweep(pool: &PgPool) -> sqlx::Result<u64> {
    Ok(
        sqlx::query("DELETE FROM mcp_confirmations WHERE expires_at <= now()")
            .execute(pool)
            .await?
            .rows_affected(),
    )
}

/// The client can't ask the user, so the call doesn't run.
pub fn unsupported() -> ApiError {
    ApiError::with_code(
        axum::http::StatusCode::PRECONDITION_REQUIRED,
        "confirmation_required".into(),
        "This call needs the user's confirmation, and this client can't ask for it. Make the change in the admin.",
    )
}

pub fn declined() -> ApiError {
    ApiError::with_code(
        axum::http::StatusCode::CONFLICT,
        "confirmation_declined".into(),
        "The user didn't confirm, so nothing changed.",
    )
}

pub fn invalid() -> ApiError {
    ApiError::with_code(
        axum::http::StatusCode::BAD_REQUEST,
        "confirmation_invalid".into(),
        "That confirmation is expired, used or for another call. Call the tool again.",
    )
}
