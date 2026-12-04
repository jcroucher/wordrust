//! Running one invocation: fresh store, host-held transaction, call, then
//! commit or roll back. Writes run `SERIALIZABLE`; a serialization failure or
//! deadlock (in a host call or at commit) re-runs the whole invocation, up to
//! [`MAX_ATTEMPTS`] times (S3). Guests are deterministic for a given input and
//! their side effects (jobs, email, events) are transactional, so a re-run is safe.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use cms_core::AppState;
use cms_core::error::{ApiError, ApiResult, RETRY_CODE, RETRYABLE_SQLSTATES, pg_code};
use cms_core::extension::codec::{cbor_to_json, json_to_cbor};
use cms_core::extension::{Interception, Invocation, InvocationKind, Outcome};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use wasmtime::component::Resource;
use wasmtime::{Engine, Store, Trap};

use crate::convert;
use crate::engine::ticks;
use crate::module::{BACKGROUND_DEADLINE, FILTER_DEADLINE, LoadedModule};
use crate::state::{HostState, LentConn, TxRes};
use crate::trace;
use crate::world::{self, Call, Intercepted};
use tracing::Instrument;

/// A serialization failure is re-run until this long after the first attempt
/// (then reported as `busy`)…
pub const RETRY_FOR: Duration = Duration::from_secs(2);
/// …or this many attempts. N writers of one row may need N rounds (each round
/// commits at least one), so a fixed count of 10 ran out under 50 concurrent
/// RSVPs on a 2-vCPU host; time is the real budget.
pub const MAX_ATTEMPTS: u32 = 64;

/// The engine invocations run on, and where traps leave their coredumps.
pub(crate) struct Runner {
    pub engine: Engine,
    /// Set only where the engine was built with coredumps on (E09-14).
    pub coredumps: Option<PathBuf>,
}

/// What one attempt produced.
enum Attempt {
    Done(Outcome),
    Retry,
}

pub async fn invoke(
    rt: &Runner,
    module: Arc<LoadedModule>,
    app: &AppState,
    release_id: &str,
    invocation: &Invocation,
) -> ApiResult<Outcome> {
    let span = trace::span(&module, invocation, release_id);
    let started = Instant::now();
    let r = invoke_attempts(rt, module, app, release_id, invocation)
        .instrument(span.clone())
        .await;
    trace::finish(&span, started, &trace::outcome(&r));
    r
}

async fn invoke_attempts(
    rt: &Runner,
    module: Arc<LoadedModule>,
    app: &AppState,
    release_id: &str,
    invocation: &Invocation,
) -> ApiResult<Outcome> {
    let mut attempt = 1;
    let first = Instant::now();
    loop {
        tracing::Span::current().record("attempts", attempt);
        match run_once(rt, module.clone(), app, release_id, invocation, None).await? {
            Attempt::Done(outcome) => return Ok(outcome),
            Attempt::Retry if attempt < MAX_ATTEMPTS && first.elapsed() < RETRY_FOR => {
                tracing::debug!(module = %module.manifest.id, name = %invocation.name, attempt, "serialization failure; re-running");
                tokio::time::sleep(backoff(attempt)).await;
                attempt += 1;
            }
            Attempt::Retry => {
                return Err(ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "busy",
                    "Too many conflicting writes at once; try again.",
                ));
            }
        }
    }
}

/// Exponential backoff with full jitter: transactions that collided once would
/// collide again if they all retried at the same moment.
fn backoff(attempt: u32) -> Duration {
    let cap_ms = (2u64 << attempt.min(6)).min(100);
    Duration::from_millis(1 + rand::random::<u64>() % cap_ms)
}

fn retryable(e: &sqlx::Error) -> bool {
    pg_code(e).is_some_and(|c| RETRYABLE_SQLSTATES.contains(&c.as_str()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

fn wit_invocation(inv: &Invocation, release_id: &str) -> world::Inv {
    let request_id = inv.request_id.to_string();
    world::Inv {
        trace_id: request_id.clone(),
        request_id,
        release_id: release_id.to_string(),
        user_id: inv.caller.as_ref().map(|a| a.id.to_string()),
        locale: "en".into(),
        now_ms: now_ms(),
    }
}

async fn run_once(
    rt: &Runner,
    module: Arc<LoadedModule>,
    app: &AppState,
    release_id: &str,
    inv: &Invocation,
    deadline: Option<Duration>,
) -> ApiResult<Attempt> {
    let lifecycle = inv.kind == InvocationKind::Lifecycle;
    if lifecycle && !world::PHASES.contains(&inv.name.as_str()) {
        return Err(ApiError::internal(format!(
            "unknown lifecycle phase {}",
            inv.name
        )));
    }
    // Filters, queries and the start/stop phases get a read-only snapshot.
    let read_only = matches!(inv.kind, InvocationKind::Query | InvocationKind::Filter)
        || (lifecycle && matches!(inv.name.as_str(), "start" | "stop"));
    let mut tx = app.pool.begin().await?;
    let isolation = if read_only {
        "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY"
    } else {
        "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE"
    };
    sqlx::query(isolation).execute(&mut *tx).await?;

    let deadline = deadline.unwrap_or(match inv.kind {
        InvocationKind::Command | InvocationKind::Query => module.command_deadline,
        InvocationKind::Event | InvocationKind::Job => BACKGROUND_DEADLINE,
        InvocationKind::Interceptor => module.command_deadline,
        InvocationKind::Filter => FILTER_DEADLINE,
        // install/migrate/uninstall may seed or clean up data; start/stop
        // run on every swap and must be quick.
        InvocationKind::Lifecycle if read_only => module.command_deadline,
        InvocationKind::Lifecycle => BACKGROUND_DEADLINE,
    });
    let mut host = HostState::new(app.clone(), module.clone(), inv.caller);
    host.no_egress = inv.kind == InvocationKind::Filter;
    host.release_id = uuid::Uuid::parse_str(release_id)
        .is_ok()
        .then(|| release_id.to_string());
    let mut store = Store::new(&rt.engine, host);
    store.limiter(|s| &mut s.limits);
    store.set_epoch_deadline(ticks(deadline));
    store.epoch_deadline_trap();
    let res = store
        .data_mut()
        .table
        .push(TxRes::Real {
            tx: Some(tx),
            read_only,
        })
        .map_err(ApiError::internal)?;
    let rep = res.rep();
    store.data_mut().current_tx = Some(rep);

    let wit = wit_invocation(inv, release_id);
    let call = match inv.kind {
        InvocationKind::Command => Call::Command {
            name: &inv.name,
            input: &inv.input,
        },
        InvocationKind::Query => Call::Query {
            name: &inv.name,
            input: &inv.input,
        },
        InvocationKind::Event => Call::Event {
            name: &inv.name,
            id: inv.key.as_deref().unwrap_or_default(),
            input: &inv.input,
        },
        InvocationKind::Filter => Call::Filter {
            name: &inv.name,
            input: &inv.input,
        },
        InvocationKind::Job => Call::Job {
            name: &inv.name,
            id: inv.key.as_deref().unwrap_or_default(),
            // The queue's attempt count isn't part of `Invocation` yet.
            attempt: 1,
            input: &inv.input,
        },
        InvocationKind::Lifecycle => Call::Lifecycle {
            phase: &inv.name,
            from: inv.key.as_deref(),
        },
        InvocationKind::Interceptor => {
            return Err(ApiError::internal(
                "interceptor invocations go through their own entry point",
            ));
        }
    };
    let result = world::call(&module.pre, &mut store, &wit, call, rep).await;
    let dump = match &result {
        Err(trap) => save_coredump(rt, &mut store, trap, &module.manifest.id, inv),
        Ok(_) => None,
    };

    log_stdio(store.data(), inv);
    trace::record_memory(store.data().limits.peak);
    let wants_retry = store.data().retry;
    let tx = match store
        .data_mut()
        .table
        .delete(Resource::<TxRes>::new_own(rep))
        .map_err(ApiError::internal)?
    {
        TxRes::Real { tx: Some(tx), .. } => tx,
        _ => {
            return Err(ApiError::internal(
                "the invocation's transaction went missing",
            ));
        }
    };
    if wants_retry {
        let _ = tx.rollback().await;
        return Ok(Attempt::Retry);
    }
    // A filter is pure: whatever happened, nothing it did is kept.
    if read_only {
        let _ = tx.rollback().await;
        return Ok(Attempt::Done(match result {
            Ok(Ok(output)) => Outcome::Ok(output),
            Ok(Err(e)) => Outcome::GuestError {
                code: e.code,
                message: e.message,
            },
            Err(trap) => Outcome::Trap {
                message: trap_message(&trap, deadline, &module.manifest.id, inv, dump.as_deref()),
            },
        }));
    }
    match result {
        Ok(Ok(output)) => {
            let mut tx = tx;
            if let Err(e) = remember_command(&mut tx, inv, &output).await {
                if retryable(&e) {
                    return Ok(Attempt::Retry);
                }
                return Err(e.into());
            }
            match tx.commit().await {
                Ok(()) => Ok(Attempt::Done(Outcome::Ok(output))),
                Err(e) if retryable(&e) => Ok(Attempt::Retry),
                Err(e) => Err(e.into()),
            }
        }
        Ok(Err(e)) => {
            tx.rollback().await?;
            Ok(Attempt::Done(Outcome::GuestError {
                code: e.code,
                message: e.message,
            }))
        }
        Err(trap) => {
            tx.rollback().await?;
            let message = trap_message(&trap, deadline, &module.manifest.id, inv, dump.as_deref());
            Ok(Attempt::Done(Outcome::Trap { message }))
        }
    }
}

/// Writes the trap's coredump, when the runner keeps them, as
/// `<dir>/<module>-<name>-<id>.coredump`, and returns the file name for the
/// trap message (scenario failures, a job's last error), which then ends with
/// [`coredump_note`].
fn save_coredump(
    rt: &Runner,
    store: &mut Store<HostState>,
    trap: &wasmtime::Error,
    module: &str,
    inv: &Invocation,
) -> Option<String> {
    let dir = rt.coredumps.as_ref()?;
    let dump = trap.downcast_ref::<wasmtime::WasmCoreDump>()?;
    let name: String = format!("{module}-{}", inv.name)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let file = format!("{name}-{}.coredump", uuid::Uuid::now_v7().simple());
    let bytes = dump.serialize(&mut *store, &name);
    match std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(&file), &bytes)) {
        Ok(()) => Some(file),
        Err(e) => {
            tracing::warn!(module, name = %inv.name, error = %e, "couldn't write the coredump");
            None
        }
    }
}

/// `{trap:#}` without the coredump the engine attaches as the outermost
/// context: its `Display` lists every frame, instance, memory and global.
fn trap_text(trap: &wasmtime::Error) -> String {
    let dumped = trap.downcast_ref::<wasmtime::WasmCoreDump>().is_some();
    trap.chain()
        .skip(usize::from(dumped))
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join(": ")
}

/// How a trap message names its coredump: it ends with ` [coredump: <file>]`.
pub fn coredump_note(file: &str) -> String {
    format!(" [coredump: {file}]")
}

/// The coredump file a trap message names, if any.
pub fn coredump_in(message: &str) -> Option<&str> {
    message
        .strip_suffix(']')?
        .rsplit_once(" [coredump: ")
        .map(|(_, file)| file)
}

fn trap_message(
    trap: &wasmtime::Error,
    deadline: Duration,
    module: &str,
    inv: &Invocation,
    dump: Option<&str>,
) -> String {
    let mut message = if trap.downcast_ref::<Trap>() == Some(&Trap::Interrupt) {
        format!("{} ({} ms)", trace::DEADLINE_MESSAGE, deadline.as_millis())
    } else {
        trap_text(trap)
    };
    if let Some(file) = dump {
        message.push_str(&coredump_note(file));
    }
    tracing::warn!(module, name = %inv.name, error = %message, "module trapped");
    message
}

/// Runs one filter (E08-08) on a read-only snapshot, never committed, under
/// `deadline`. A query-like invocation: no retries, since it writes nothing.
pub async fn filter(
    rt: &Runner,
    module: Arc<LoadedModule>,
    app: &AppState,
    release_id: &str,
    inv: &Invocation,
    deadline: Duration,
) -> ApiResult<Outcome> {
    let span = trace::span(&module, inv, release_id);
    span.record("attempts", 1);
    let started = Instant::now();
    let r = async {
        match run_once(rt, module, app, release_id, inv, Some(deadline)).await? {
            Attempt::Done(outcome) => Ok(outcome),
            // Only writes ask for a re-run.
            Attempt::Retry => Ok(Outcome::Trap {
                message: "the filter's snapshot conflicted with a write".into(),
            }),
        }
    }
    .instrument(span.clone())
    .await;
    trace::finish(&span, started, &trace::outcome(&r));
    r
}

/// Runs one interceptor inside the caller's transaction (E08-07). The store
/// gets `conn` as a lent `tx` resource: no transaction of its own, nothing to
/// commit. Whatever goes wrong fails closed (an `Err`), except a veto.
pub async fn intercept(
    rt: &Runner,
    module: Arc<LoadedModule>,
    app: &AppState,
    release_id: &str,
    conn: &mut PgConnection,
    inv: &Invocation,
    deadline: Duration,
) -> ApiResult<Interception> {
    let span = trace::span(&module, inv, release_id);
    span.record("attempts", 1);
    let started = Instant::now();
    let r = intercept_once(rt, module, app, release_id, conn, inv, deadline)
        .instrument(span.clone())
        .await;
    trace::finish(&span, started, &trace::interception(&r));
    r
}

async fn intercept_once(
    rt: &Runner,
    module: Arc<LoadedModule>,
    app: &AppState,
    release_id: &str,
    conn: &mut PgConnection,
    inv: &Invocation,
    deadline: Duration,
) -> ApiResult<Interception> {
    let id = module.manifest.id.clone();
    let api_in = decode_payload(&inv.input)?;
    let guest_in = payload_shape(app, api_in.clone(), convert::to_guest_value);
    let input = json_to_cbor(&guest_in);
    let mut host = HostState::new(app.clone(), module.clone(), inv.caller);
    host.no_egress = true;
    let mut store = Store::new(&rt.engine, host);
    store.limiter(|s| &mut s.limits);
    store.set_epoch_deadline(ticks(deadline));
    store.epoch_deadline_trap();
    // SAFETY: `store` is dropped below, before this function returns, and
    // `conn` isn't used until then (see `LentConn`).
    let lent = unsafe { LentConn::new(conn) };
    let rep = store
        .data_mut()
        .table
        .push(TxRes::Lent(lent))
        .map_err(ApiError::internal)?
        .rep();
    store.data_mut().current_tx = Some(rep);
    let wit = wit_invocation(inv, release_id);
    let result = world::intercept(&module.pre, &mut store, &wit, &inv.name, &input, rep).await;
    let dump = match &result {
        Err(trap) => save_coredump(rt, &mut store, trap, &id, inv),
        Ok(_) => None,
    };
    log_stdio(store.data(), inv);
    trace::record_memory(store.data().limits.peak);
    let retry = store.data().retry;
    drop(store);

    let failed = |why: String| {
        tracing::warn!(module = %id, name = %inv.name, error = %why, "interceptor failed");
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "interceptor_failed",
            format!("The {id} module's interceptor failed, so the save was stopped."),
        )
    };
    if retry {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            RETRY_CODE,
            "A conflicting write happened at the same time; try again.",
        ));
    }
    match result {
        Ok(Intercepted::Proceed) => Ok(Interception::Proceed),
        Ok(Intercepted::Enrich(bytes)) => {
            let guest_out = decode_payload(&bytes)?;
            let mut api_out = payload_shape(app, guest_out.clone(), convert::to_api_value);
            keep_unchanged(&mut api_out, &guest_out, &guest_in, &api_in);
            Ok(Interception::Enrich(json_to_cbor(&api_out)))
        }
        // The SDK reports a handler's own error (not a veto) as `internal`.
        Ok(Intercepted::Veto(e)) if e.code == "internal" => Err(failed(e.message)),
        Ok(Intercepted::Veto(e)) => Ok(Interception::Veto {
            code: e.code,
            message: e.message,
        }),
        Err(trap) if trap.downcast_ref::<Trap>() == Some(&Trap::Interrupt) => {
            tracing::warn!(module = %id, name = %inv.name, "interceptor ran past its deadline");
            Err(ApiError::new(
                StatusCode::GATEWAY_TIMEOUT,
                "interceptor_timeout",
                format!(
                    "The {id} module's interceptor took longer than {} ms, so the save was stopped.",
                    deadline.as_millis()
                ),
            ))
        }
        Err(trap) => {
            let note = dump.as_deref().map(coredump_note).unwrap_or_default();
            Err(failed(format!("{}{note}", trap_text(&trap))))
        }
    }
}

fn decode_payload(bytes: &[u8]) -> ApiResult<Value> {
    cbor_to_json(bytes).map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "interceptor_failed",
            format!("An interceptor payload doesn't decode: {e}"),
        )
    })
}

/// A field the guest handed back unchanged keeps its exact API value: the
/// guest shape is lossy (`…Z` comes back as `…+00:00`), and core compares
/// system fields exactly.
fn keep_unchanged(api_out: &mut Value, guest_out: &Value, guest_in: &Value, api_in: &Value) {
    let (
        Some(Value::Object(out)),
        Some(Value::Object(g_out)),
        Some(Value::Object(g_in)),
        Some(Value::Object(a_in)),
    ) = (
        api_out.get_mut("data"),
        guest_out.get("data"),
        guest_in.get("data"),
        api_in.get("data"),
    )
    else {
        return;
    };
    for (key, value) in out.iter_mut() {
        if g_out.get(key) == g_in.get(key)
            && let Some(original) = a_in.get(key)
        {
            *value = original.clone();
        }
    }
}

/// Converts the object inside a save payload (`data` or `object`) between the
/// API and guest shapes (datetimes, see [`convert`]).
fn payload_shape(
    app: &AppState,
    mut payload: Value,
    f: fn(&cms_schema::model::ObjectType, Value) -> Value,
) -> Value {
    let types = app.types();
    if let Some(ty) = payload
        .get("type")
        .and_then(Value::as_str)
        .and_then(|t| types.content(t))
        .cloned()
    {
        for key in ["data", "object"] {
            if let Some(v) = payload.get_mut(key) {
                *v = f(&ty, v.take());
            }
        }
    }
    payload
}

/// Stores a successful command's result under its Idempotency-Key in the same
/// transaction as the command's writes, so a crash between commit and the REST
/// layer's own bookkeeping can't let a retry run the command twice. The REST
/// layer reads this row (same command, caller, key and input hash) and its own
/// later insert is a no-op (`ON CONFLICT DO NOTHING`).
async fn remember_command(
    tx: &mut sqlx::PgConnection,
    inv: &Invocation,
    output: &[u8],
) -> Result<(), sqlx::Error> {
    let (InvocationKind::Command, Some(key)) = (inv.kind, &inv.key) else {
        return Ok(());
    };
    let (Ok(input), Ok(response)) = (cbor_to_json(&inv.input), cbor_to_json(output)) else {
        // Not JSON-representable; the REST layer reports the bad payload itself.
        return Ok(());
    };
    let caller = inv
        .caller
        .as_ref()
        .map(|a| a.id.to_string())
        .unwrap_or_default();
    let input_hash = hex::encode(Sha256::digest(
        serde_json::to_vec(&input).unwrap_or_default(),
    ));
    sqlx::query(
        "INSERT INTO command_idempotency (command, caller, key, input_hash, status, response)
         VALUES ($1, $2, $3, $4, 200, $5) ON CONFLICT DO NOTHING",
    )
    .bind(&inv.name)
    .bind(caller)
    .bind(key)
    .bind(input_hash)
    .bind(response)
    .execute(tx)
    .await?;
    Ok(())
}

/// Forwards what the guest printed to stdout/stderr into the log.
fn log_stdio(state: &HostState, inv: &Invocation) {
    for (stream, pipe) in [("stdout", &state.stdout), ("stderr", &state.stderr)] {
        let bytes = pipe.contents();
        if bytes.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines().take(50) {
            tracing::info!(target: "module", module = %state.module.manifest.id, name = %inv.name, stream, "{line}");
        }
    }
}
