//! Running registry commands and queries for a caller: the one code path shared
//! by REST (`/api/v1/commands`, `/api/v1/queries`) and MCP tools, so neither can
//! do more than the other.
//!
//! 1. [`command_entry`] / [`query_entry`]: the contract exists (404) and the
//!    caller's role passes its `permission` (401/403), before any guest code runs.
//! 2. [`run_command`] / [`run_query`]: idempotency (commands), the invocation,
//!    and the outcome mapped to a status and JSON body.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::codec::{cbor_to_json, json_to_cbor};
use super::permission::Permission;
use super::registry::{CommandEntry, QueryEntry};
use super::{Invocation, InvocationKind, Outcome};
use crate::error::{ApiError, ApiResult};
use crate::objects::Actor;
use crate::state::AppState;

/// A command or query result.
#[derive(Debug, Clone)]
pub struct CallResult {
    /// 200, or 422 for a module's domain error (`{"error": {code, message}}`).
    pub status: StatusCode,
    pub body: Value,
    /// The stored result of an earlier call with the same idempotency key.
    pub replay: bool,
}

/// The command `name`, if it exists and `caller` may run it.
pub fn command_entry(
    state: &AppState,
    name: &str,
    caller: Option<&Actor>,
) -> ApiResult<CommandEntry> {
    let registry = state.registry();
    let entry = registry.command(name).cloned().ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "unknown_command",
            format!("There's no command {name}."),
        )
    })?;
    Permission::parse(&entry.permission).check_role(caller.map(|a| a.role))?;
    Ok(entry)
}

/// The query `name`, if it exists and `caller` may run it.
pub fn query_entry(state: &AppState, name: &str, caller: Option<&Actor>) -> ApiResult<QueryEntry> {
    let registry = state.registry();
    let entry = registry.query(name).cloned().ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "unknown_query",
            format!("There's no query {name}."),
        )
    })?;
    Permission::parse(&entry.permission).check_role(caller.map(|a| a.role))?;
    Ok(entry)
}

/// Checks an idempotency key's shape: 1–200 characters.
pub fn check_key(key: &str) -> ApiResult<()> {
    if key.is_empty() || key.len() > 200 {
        return Err(ApiError::bad_request(
            "The Idempotency-Key header must be 1–200 characters.",
        ));
    }
    Ok(())
}

/// Runs a command checked by [`command_entry`]. A repeated `key` with the same
/// input returns the stored result; with a different input, 409.
pub async fn run_command(
    state: &AppState,
    name: &str,
    entry: &CommandEntry,
    caller: Option<&Actor>,
    key: Option<String>,
    input: Value,
) -> ApiResult<CallResult> {
    if let Some(k) = &key {
        check_key(k)?;
    }
    // Idempotency is scoped to the signed-in caller. Anonymous callers all share
    // one identity, so a replay could hand one visitor another visitor's result:
    // their key is ignored.
    let key = if caller.is_some() { key } else { None };
    let caller_id = caller.map(|a| a.id.to_string()).unwrap_or_default();
    let input_hash = hex::encode(Sha256::digest(
        serde_json::to_vec(&input).unwrap_or_default(),
    ));
    if let Some(key) = &key
        && let Some(stored) = stored_result(state, name, &caller_id, key, &input_hash).await?
    {
        return Ok(stored);
    }

    let invocation = Invocation {
        module: entry.owner.clone(),
        kind: InvocationKind::Command,
        name: name.to_string(),
        input: json_to_cbor(&input),
        caller: caller.copied(),
        key: key.clone(),
        request_id: Uuid::now_v7(),
    };
    let outcome = state.runtime().invoke(state, invocation).await?;
    let (status, body) = outcome_to_json(&entry.owner, name, outcome)?;
    if let Some(key) = &key {
        // A concurrent duplicate may have stored first; ON CONFLICT keeps the first.
        sqlx::query(
            "INSERT INTO command_idempotency (command, caller, key, input_hash, status, response)
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
        )
        .bind(name)
        .bind(&caller_id)
        .bind(key)
        .bind(&input_hash)
        .bind(i32::from(status.as_u16()))
        .bind(&body)
        .execute(&state.pool)
        .await?;
    }
    Ok(CallResult {
        status,
        body,
        replay: false,
    })
}

/// Runs a query checked by [`query_entry`].
pub async fn run_query(
    state: &AppState,
    name: &str,
    entry: &QueryEntry,
    caller: Option<&Actor>,
    input: Value,
) -> ApiResult<CallResult> {
    let invocation = Invocation {
        module: entry.owner.clone(),
        kind: InvocationKind::Query,
        name: name.to_string(),
        input: json_to_cbor(&input),
        caller: caller.copied(),
        key: None,
        request_id: Uuid::now_v7(),
    };
    let outcome = state.runtime().invoke(state, invocation).await?;
    let (status, body) = outcome_to_json(&entry.owner, name, outcome)?;
    Ok(CallResult {
        status,
        body,
        replay: false,
    })
}

/// A stored result for a repeated idempotency key, or a 409 when the key was
/// used with a different input.
async fn stored_result(
    state: &AppState,
    command: &str,
    caller: &str,
    key: &str,
    input_hash: &str,
) -> ApiResult<Option<CallResult>> {
    let row: Option<(String, i32, Value)> = sqlx::query_as(
        "SELECT input_hash, status, response FROM command_idempotency
          WHERE command = $1 AND caller = $2 AND key = $3",
    )
    .bind(command)
    .bind(caller)
    .bind(key)
    .fetch_optional(&state.pool)
    .await?;
    let Some((hash, status, body)) = row else {
        return Ok(None);
    };
    if hash != input_hash {
        return Err(ApiError::conflict(
            "idempotency_key_reused",
            "This Idempotency-Key was already used with a different input.",
        ));
    }
    let status =
        StatusCode::from_u16(u16::try_from(status).unwrap_or(200)).unwrap_or(StatusCode::OK);
    Ok(Some(CallResult {
        status,
        body,
        replay: true,
    }))
}

/// Maps an outcome to a status and JSON body. Guest errors are 422 with the
/// module's code; a trap is a 500 whose detail stays in the log.
fn outcome_to_json(module: &str, name: &str, outcome: Outcome) -> ApiResult<(StatusCode, Value)> {
    match outcome {
        Outcome::Ok(bytes) => {
            let value = cbor_to_json(&bytes).map_err(|e| {
                ApiError::internal(format!(
                    "module {module} returned a bad payload for {name}: {e}"
                ))
            })?;
            Ok((StatusCode::OK, value))
        }
        Outcome::GuestError { code, message } => Ok((
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "error": { "code": code, "message": message } }),
        )),
        Outcome::Trap { message } => {
            tracing::error!(module, contract = name, trap = %message, "module trapped");
            Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "module_failed",
                format!("The {module} module failed while handling this request."),
            ))
        }
    }
}
