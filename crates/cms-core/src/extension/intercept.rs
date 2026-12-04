//! Interceptors around object saves (E08-07, extension-api §2.2).
//!
//! Every create and update runs `content.before-save@1` before validation and
//! `content.after-save@1` after the row, routes, revision and audit are written,
//! both inside the write's own transaction. Subscribers run in the registry's
//! solved order; each before-save interceptor sees the payload the previous one
//! produced.
//!
//! - `proceed` carries on; `enrich` replaces the payload (same `type`, `op` and
//!   `id`; system keys like `status` can't change); `veto` aborts the write with
//!   the module's code as a 422, and the transaction rolls back.
//! - A trap, a deadline (`interceptor_timeout`) or any other guest failure fails
//!   closed: the write is aborted.
//! - An interceptor's own writes run the pipeline too. Nesting stops at
//!   [`MAX_DEPTH`] (`interceptor_depth`), so two modules intercepting each
//!   other's writes can't loop.
//!
//! With no subscribers for a type, both hooks return before doing any work.

use axum::http::StatusCode;
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::codec::{cbor_to_json, json_to_cbor};
use super::registry::{AFTER_SAVE, BEFORE_SAVE};
use super::{Interception, Invocation, InvocationKind};
use crate::error::{ApiError, ApiResult};
use crate::objects::Writer;
use crate::state::AppState;

/// Most interceptor invocations nested inside one another.
pub const MAX_DEPTH: u32 = 3;

/// Input keys an interceptor may not change: who wrote the item and whether
/// it's public are decided by the caller's permissions and grants, not by
/// another module.
const SYSTEM_KEYS: [&str; 5] = ["status", "published_at", "author_id", "version", "locale"];

tokio::task_local! {
    static DEPTH: u32;
}

/// The kind of save being intercepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Create,
    Update,
}

impl Op {
    fn as_str(self) -> &'static str {
        match self {
            Op::Create => "create",
            Op::Update => "update",
        }
    }
}

/// Runs the `content.before-save@1` interceptors for a write of `type_id`.
/// `input` is the write's input (API shape); enrichments replace it.
pub async fn before_save(
    conn: &mut PgConnection,
    state: &AppState,
    writer: &Writer<'_>,
    type_id: &str,
    op: Op,
    id: Option<Uuid>,
    input: &mut Map<String, Value>,
) -> ApiResult<()> {
    let registry = state.registry();
    let subs = registry.interceptors_for(BEFORE_SAVE, type_id);
    if subs.is_empty() {
        return Ok(());
    }
    let mut data = input.clone();
    let mut payload = json!({ "type": type_id, "op": op.as_str(), "id": id, "data": data });
    for sub in subs {
        match run(conn, state, writer, &sub.module, BEFORE_SAVE, &payload).await? {
            Interception::Proceed => {}
            Interception::Enrich(bytes) => {
                data = enriched_data(&sub.module, &payload, &bytes, &data)?;
                payload["data"] = Value::Object(data.clone());
            }
            Interception::Veto { code, message } => return Err(veto(code, message)),
        }
    }
    *input = data;
    Ok(())
}

/// Runs the `content.after-save@1` interceptors once `object` (API shape) is
/// written. They may veto, which rolls the write back, but not enrich.
pub async fn after_save(
    conn: &mut PgConnection,
    state: &AppState,
    writer: &Writer<'_>,
    type_id: &str,
    op: Op,
    object: &Value,
) -> ApiResult<()> {
    let registry = state.registry();
    let subs = registry.interceptors_for(AFTER_SAVE, type_id);
    if subs.is_empty() {
        return Ok(());
    }
    let payload =
        json!({ "type": type_id, "op": op.as_str(), "id": object["id"], "object": object });
    for sub in subs {
        match run(conn, state, writer, &sub.module, AFTER_SAVE, &payload).await? {
            Interception::Proceed => {}
            Interception::Enrich(_) => {
                return Err(failed(
                    &sub.module,
                    "an after-save interceptor tried to change the saved object; it can only proceed or veto",
                ));
            }
            Interception::Veto { code, message } => return Err(veto(code, message)),
        }
    }
    Ok(())
}

async fn run(
    conn: &mut PgConnection,
    state: &AppState,
    writer: &Writer<'_>,
    module: &str,
    contract: &str,
    payload: &Value,
) -> ApiResult<Interception> {
    let depth = DEPTH.try_with(|d| *d).unwrap_or(0);
    if depth >= MAX_DEPTH {
        return Err(ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "interceptor_depth",
            format!(
                "Interceptors nested more than {MAX_DEPTH} deep ({module} on {contract}); a module's interceptor keeps triggering writes that are intercepted again."
            ),
        ));
    }
    let invocation = Invocation {
        module: module.to_string(),
        kind: InvocationKind::Interceptor,
        name: contract.to_string(),
        input: json_to_cbor(payload),
        caller: match writer {
            Writer::User(actor) => Some(**actor),
            Writer::Module { .. } => None,
        },
        key: None,
        request_id: Uuid::now_v7(),
    };
    let runtime = state.runtime();
    DEPTH
        .scope(depth + 1, runtime.intercept(state, conn, invocation))
        .await
}

/// The `data` of an enriched before-save payload, checked against the input
/// it replaces.
fn enriched_data(
    module: &str,
    sent: &Value,
    bytes: &[u8],
    previous: &Map<String, Value>,
) -> ApiResult<Map<String, Value>> {
    let out = cbor_to_json(bytes)
        .map_err(|e| failed(module, &format!("its enriched payload doesn't decode: {e}")))?;
    for key in ["type", "op", "id"] {
        if out.get(key) != sent.get(key) {
            return Err(failed(
                module,
                &format!("its enriched payload changed `{key}`; only `data` may change"),
            ));
        }
    }
    let Some(Value::Object(data)) = out.get("data") else {
        return Err(failed(module, "its enriched payload has no `data` map"));
    };
    for key in SYSTEM_KEYS {
        if data.get(key) != previous.get(key) {
            return Err(failed(
                module,
                &format!("its enriched payload changed the system field `{key}`"),
            ));
        }
    }
    Ok(data.clone())
}

fn veto(code: String, message: String) -> ApiError {
    ApiError::with_code(StatusCode::UNPROCESSABLE_ENTITY, code, message)
}

/// A misbehaving interceptor: logged with the module, and the write fails.
fn failed(module: &str, why: &str) -> ApiError {
    tracing::warn!(module, error = why, "interceptor failed");
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "interceptor_failed",
        format!("The {module} module's interceptor failed: {why}."),
    )
}
