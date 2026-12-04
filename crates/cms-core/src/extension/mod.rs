//! The boundary between core and the module host.
//!
//! Core owns manifests, the registry, permissions, the job queue and the event
//! outbox. The module host (`cms-host`, Wasmtime) implements [`ModuleRuntime`]
//! and runs guest code. Core never depends on Wasmtime; the host depends on core.
//!
//! Payloads cross this boundary as CBOR bytes (`minicbor-serde`, PLAN §21 item 5).
//! JSON values must be encoded with `encode_json` (S3), never plain `encode`.
//!
//! See `docs/extension-api.md` for the semantics of each primitive.

pub mod capability;
pub mod codec;
pub mod contracts;
pub mod dispatch;
pub mod events;
pub mod filter;
pub mod intercept;
pub mod lifecycle;
pub mod manifest;
pub mod permission;
pub mod registry;

use std::future::Future;
use std::pin::Pin;

use uuid::Uuid;

use crate::error::ApiResult;
use crate::objects::Actor;
use crate::state::AppState;

pub use manifest::Manifest;
pub use registry::Registry;

/// What kind of entry point an invocation targets (extension-api §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvocationKind {
    /// A named, permissioned write. The host runs it in a SERIALIZABLE
    /// transaction and re-runs it on `40001`/`40P01` (S3).
    Command,
    /// A named read on a read-only snapshot.
    Query,
    /// An event delivered after commit from the outbox (at least once).
    Event,
    /// A job from the queue (`ctx.jobs().enqueue`).
    Job,
    /// An interceptor inside the caller's write transaction (E08-07).
    Interceptor,
    /// A pure filter on a read-only snapshot (E08-08).
    Filter,
    /// A lifecycle phase (E08-06): `name` is the phase (`install`, `migrate`,
    /// `start`, `stop`, `uninstall`), `key` the previous version for `migrate`.
    /// Write transaction for install/migrate/uninstall, read-only for start/stop.
    Lifecycle,
}

/// One call into a module.
#[derive(Debug, Clone)]
pub struct Invocation {
    /// Module id from `module.toml`.
    pub module: String,
    pub kind: InvocationKind,
    /// Contract or job name, e.g. `events.rsvp@1`, `user.deleted@1`, `events.send-confirmation`.
    pub name: String,
    /// CBOR-encoded input.
    pub input: Vec<u8>,
    /// The user the call acts for. `None` for events and jobs (system context).
    pub caller: Option<Actor>,
    /// Idempotency key for commands, event id for events, job id for jobs.
    pub key: Option<String>,
    /// Correlates logs and audit rows across a request.
    pub request_id: Uuid,
}

/// The result of an invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// CBOR-encoded output. For commands, the transaction committed.
    Ok(Vec<u8>),
    /// A typed domain error from the guest (`code` is declared in the manifest's
    /// `errors`). The transaction rolled back.
    GuestError { code: String, message: String },
    /// The guest trapped or hit its deadline. The transaction rolled back.
    Trap { message: String },
}

/// What one interceptor decided (extension-api §2.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interception {
    /// Carry on with the payload unchanged.
    Proceed,
    /// Carry on with this CBOR-encoded replacement payload (same schema).
    Enrich(Vec<u8>),
    /// Abort the whole write with this domain error.
    Veto { code: String, message: String },
}

pub type RuntimeFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

fn not_loaded(module: &str) -> crate::error::ApiError {
    crate::error::ApiError::new(
        axum::http::StatusCode::NOT_FOUND,
        "module_not_loaded",
        format!("Module {module} isn't loaded."),
    )
}

/// Runs module code. Implemented by `cms-host`; core holds it as
/// `Arc<dyn ModuleRuntime>` in [`AppState`].
pub trait ModuleRuntime: Send + Sync + 'static {
    /// Manifests of the modules currently loaded (the active release).
    fn manifests(&self) -> Vec<Manifest>;

    /// Runs one invocation to completion. Errors are host failures (DB down,
    /// module not loaded); guest failures are [`Outcome::GuestError`] / [`Outcome::Trap`].
    fn invoke<'a>(
        &'a self,
        state: &'a AppState,
        invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Outcome>>;

    /// Runs one interceptor inside the caller's transaction `conn`. A trap,
    /// a deadline or a guest error that isn't a veto is an `Err`: the write
    /// fails closed. A serialization failure comes back retryable.
    fn intercept<'a>(
        &'a self,
        _state: &'a AppState,
        _conn: &'a mut sqlx::PgConnection,
        invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Interception>> {
        Box::pin(async move { Err(not_loaded(&invocation.module)) })
    }

    /// Runs one filter on a read-only snapshot. Guest failures are
    /// [`Outcome::GuestError`] / [`Outcome::Trap`]; the caller decides whether
    /// to skip the filter or fail.
    fn filter<'a>(
        &'a self,
        _state: &'a AppState,
        invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Outcome>> {
        Box::pin(async move { Err(not_loaded(&invocation.module)) })
    }
}

/// The runtime used when no module host is configured: no modules loaded.
#[derive(Debug, Default)]
pub struct NoModules;

impl ModuleRuntime for NoModules {
    fn manifests(&self) -> Vec<Manifest> {
        Vec::new()
    }

    fn invoke<'a>(
        &'a self,
        _state: &'a AppState,
        invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Outcome>> {
        Box::pin(async move {
            Err(crate::error::ApiError::new(
                axum::http::StatusCode::NOT_FOUND,
                "module_not_loaded",
                format!("Module {} isn't loaded.", invocation.module),
            ))
        })
    }
}
