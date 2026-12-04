//! Filters (E08-08, extension-api §2.3): pure transforms over a value core is
//! about to use, run in the registry's solved order, each getting the previous
//! filter's output. The guest gets a read-only snapshot and nothing else: the
//! host refuses writes, email, jobs and web requests on it (E11-10).
//!
//! - A trap, a guest error, the 10 ms deadline, or output that fails the
//!   contract's check **skips** that filter: its input passes through, with a
//!   warning and a count in [`skipped`]. With `fail_closed = true` on the
//!   subscription the error propagates instead (`filter_failed`, a 500).
//! - Results are memoised per request ([`with_memo`]): the same contract and
//!   input run once however many sections ask (a header and a footer menu).
//!
//! With no subscribers, [`apply`] returns its input without encoding it.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::codec::{cbor_to_json, json_to_cbor};
use super::{Invocation, InvocationKind, Outcome};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// Filter runs skipped after a failure since the process started.
pub fn skipped() -> u64 {
    SKIPPED.load(Ordering::Relaxed)
}

/// Results of the filter chains run in one request, keyed by contract and a
/// hash of the input.
#[derive(Debug, Default)]
pub struct FilterMemo(Mutex<HashMap<(String, [u8; 32]), Value>>);

tokio::task_local! {
    static MEMO: Arc<FilterMemo>;
}

/// Runs `f` with a fresh per-request memo: every [`apply`] inside it with the
/// same contract and input runs the filters once.
pub async fn with_memo<F: Future>(f: F) -> F::Output {
    MEMO.scope(Arc::default(), f).await
}

fn memo() -> Option<Arc<FilterMemo>> {
    MEMO.try_with(Arc::clone).ok()
}

/// Runs the filters subscribed to `contract` over `input`. `valid` checks one
/// filter's output (it gets the chain's original input too, for fields a
/// filter may not change).
pub async fn apply(
    state: &AppState,
    contract: &str,
    input: Value,
    valid: impl Fn(&Value, &Value) -> bool,
) -> ApiResult<Value> {
    let registry = state.registry();
    let subs = registry.filters_for(contract);
    if subs.is_empty() {
        return Ok(input);
    }
    let original = input;
    let first = json_to_cbor(&original);
    let key = (contract.to_string(), Sha256::digest(&first).into());
    let memo = memo();
    if let Some(hit) = memo
        .as_ref()
        .and_then(|m| m.0.lock().ok()?.get(&key).cloned())
    {
        return Ok(hit);
    }
    let runtime = state.runtime();
    let mut value = original.clone();
    let mut bytes = first;
    for sub in subs {
        let invocation = Invocation {
            module: sub.module.clone(),
            kind: InvocationKind::Filter,
            name: contract.to_string(),
            input: bytes.clone(),
            caller: None,
            key: None,
            request_id: Uuid::now_v7(),
        };
        let failure = match runtime.filter(state, invocation).await {
            Ok(Outcome::Ok(out)) => match cbor_to_json(&out) {
                Ok(v) if valid(&original, &v) => {
                    value = v;
                    bytes = out;
                    continue;
                }
                Ok(_) => "its output doesn't match the contract".to_string(),
                Err(e) => format!("its output doesn't decode: {e}"),
            },
            Ok(Outcome::GuestError { code, message }) => format!("{code}: {message}"),
            Ok(Outcome::Trap { message }) => message,
            Err(e) => e.message,
        };
        if sub.fail_closed {
            tracing::error!(module = %sub.module, contract, error = %failure, "filter failed (fail_closed)");
            return Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "filter_failed",
                format!("The {} module's {contract} filter failed.", sub.module),
            ));
        }
        SKIPPED.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(module = %sub.module, contract, error = %failure, "filter skipped");
    }
    if let Some(m) = memo
        && let Ok(mut m) = m.0.lock()
    {
        m.insert(key, value.clone());
    }
    Ok(value)
}
