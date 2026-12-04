//! Per-invocation store state.
//!
//! Every invocation gets a fresh `Store<HostState>` (no state survives between
//! calls) holding the host-side transaction as a WIT resource. The guest only
//! ever holds a borrowed handle: commit or rollback is the host's decision,
//! made from the handler's result (S1).

use std::sync::Arc;

use cms_core::AppState;
use cms_core::objects::Actor;
use sqlx::{PgConnection, Postgres, Transaction};
use wasmtime::component::{Resource, ResourceTable};
use wasmtime::{ResourceLimiter, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::p2::pipe::MemoryOutputPipe;
use wasmtime_wasi::random::WasiRandomCtx;
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

use crate::module::LoadedModule;

/// Bytes of stdout/stderr kept per invocation; the rest is dropped.
const STDIO_CAPACITY: usize = 16 * 1024;

/// The `tx` resource.
pub enum TxRes {
    /// The invocation's transaction. `None` once the host has taken it back.
    Real {
        tx: Option<Transaction<'static, Postgres>>,
        read_only: bool,
    },
    /// A handle from `objects.read-only()`: the same transaction, read-only.
    Alias { target: u32 },
    /// The caller's transaction, lent to an interceptor for one call (E08-07).
    Lent(LentConn),
}

/// The caller's connection, lent to one interceptor invocation.
///
/// An interceptor runs inside a write that cms-core is in the middle of, on a
/// connection it borrows as `&mut PgConnection`; a Wasmtime store must be
/// `'static`, so it can't hold that borrow. [`LentConn::new`] is only called by
/// `invoke::intercept`, which holds the exclusive `&mut` borrow for as long as
/// the store exists: the store is created, called and dropped inside that
/// function, and the caller can't touch the connection until it returns.
pub struct LentConn(std::ptr::NonNull<PgConnection>);

impl LentConn {
    /// # Safety
    /// The connection must outlive every use of the returned value, and nothing
    /// else may use it meanwhile: keep the `&mut` borrow alive (and unused)
    /// until the store holding this is dropped.
    pub unsafe fn new(conn: &mut PgConnection) -> Self {
        Self(std::ptr::NonNull::from(conn))
    }
}

// SAFETY: the connection is used by one store at a time, and only while the
// lender's `&mut` borrow is held (see `LentConn::new`); `PgConnection` is Send.
unsafe impl Send for LentConn {}

/// The store's limits, recording the largest linear memory granted (the
/// invocation span's `mem_peak_bytes`).
pub struct Limits {
    inner: StoreLimits,
    pub peak: usize,
}

impl ResourceLimiter for Limits {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let ok = self.inner.memory_growing(current, desired, maximum)?;
        if ok {
            self.peak = self.peak.max(desired);
        }
        Ok(ok)
    }

    fn memory_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        self.inner.memory_grow_failed(error)
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        self.inner.table_growing(current, desired, maximum)
    }

    fn table_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        self.inner.table_grow_failed(error)
    }

    fn instances(&self) -> usize {
        self.inner.instances()
    }

    fn tables(&self) -> usize {
        self.inner.tables()
    }

    fn memories(&self) -> usize {
        self.inner.memories()
    }
}

pub struct HostState {
    pub table: ResourceTable,
    wasi: WasiCtx,
    pub random: WasiRandomCtx,
    pub limits: Limits,
    pub app: AppState,
    pub module: Arc<LoadedModule>,
    /// The user the invocation acts for.
    pub caller: Option<Actor>,
    /// The rep of the invocation's [`TxRes::Real`].
    pub current_tx: Option<u32>,
    /// Set when a database call hit a serialization failure: the transaction is
    /// dead and the whole invocation must be re-run.
    pub retry: bool,
    /// Log lines emitted so far (capped).
    pub log_lines: u32,
    pub stdout: MemoryOutputPipe,
    pub stderr: MemoryOutputPipe,
    /// The release this module was loaded from, when it's a release (a
    /// UUID): jobs the guest queues are pinned to it (E10-09).
    pub release_id: Option<String>,
    /// Filters and interceptors make no web requests (E11-10).
    pub no_egress: bool,
}

impl HostState {
    pub fn new(app: AppState, module: Arc<LoadedModule>, caller: Option<Actor>) -> Self {
        let stdout = MemoryOutputPipe::new(STDIO_CAPACITY);
        let stderr = MemoryOutputPipe::new(STDIO_CAPACITY);
        // No preopens, no environment, no arguments: nothing from the host leaks in.
        let wasi = WasiCtx::builder()
            .stdout(stdout.clone())
            .stderr(stderr.clone())
            .build();
        let limits = StoreLimitsBuilder::new()
            .memory_size((module.memory_mib as usize) << 20)
            .instances(16)
            .trap_on_grow_failure(true)
            .build();
        let limits = Limits {
            inner: limits,
            peak: 0,
        };
        Self {
            table: ResourceTable::new(),
            wasi,
            random: WasiRandomCtx::default(),
            limits,
            app,
            module,
            caller,
            current_tx: None,
            retry: false,
            log_lines: 0,
            stdout,
            stderr,
            release_id: None,
            no_egress: false,
        }
    }

    /// The real transaction behind a handle, and whether the handle is read-only.
    pub fn tx(&mut self, res: &Resource<TxRes>) -> wasmtime::Result<(&mut PgConnection, bool)> {
        let (rep, alias) = match self.table.get(res)? {
            TxRes::Alias { target } => (*target, true),
            TxRes::Real { .. } | TxRes::Lent(_) => (res.rep(), false),
        };
        match self.table.get_mut(&Resource::<TxRes>::new_borrow(rep))? {
            TxRes::Real { tx, read_only } => {
                let read_only = *read_only || alias;
                let tx = tx
                    .as_mut()
                    .ok_or_else(|| wasmtime::format_err!("the transaction already finished"))?;
                Ok((&mut **tx, read_only))
            }
            // SAFETY: see `LentConn`: the lender holds the exclusive borrow for
            // the store's whole life, and this `&mut self` borrow makes the
            // reference unique within the store.
            TxRes::Lent(conn) => Ok((unsafe { conn.0.as_mut() }, alias)),
            TxRes::Alias { .. } => Err(wasmtime::format_err!("alias of an alias")),
        }
    }

    /// The invocation's own transaction (for jobs and email, which have no handle).
    pub fn current(&mut self) -> wasmtime::Result<(&mut PgConnection, bool)> {
        let rep = self
            .current_tx
            .ok_or_else(|| wasmtime::format_err!("no transaction for this invocation"))?;
        self.tx(&Resource::new_borrow(rep))
    }
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl wasmtime_wasi_io::IoView for HostState {
    fn table(&mut self) -> &mut ResourceTable {
        &mut self.table
    }
}
