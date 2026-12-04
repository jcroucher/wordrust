//! S1 spike host: Wasmtime 48 LTS with the pooling allocator, `InstancePre`,
//! copy-on-write heaps, epoch deadlines, async host functions and a host-held
//! transaction resource. Throwaway code (E00-02..E00-05); see
//! `docs/research/spikes/s1-wasmtime-host.md` for the verdict.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use wasmtime::Result;
use wasmtime::component::{Component, HasSelf, Linker, Resource, ResourceTable};
use wasmtime::error::Context;
use wasmtime::{Config, Engine, InstanceAllocationStrategy, PoolingAllocationConfig, Store};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "../wit",
    world: "cms:guest/module",
    imports: { default: async | trappable },
    exports: { default: async },
    with: {
        "cms:host/objects@1.0.0.tx": TxRes,
    },
});

use cms::host::types::{Error as WitError, Invocation, PrincipalKind};

/// Epoch tick period. Deadlines are expressed in ticks.
pub const EPOCH_TICK: Duration = Duration::from_millis(1);

/// One spike row store shared by every invocation (stands in for Postgres in E00-02).
#[derive(Default)]
pub struct MemDb {
    rows: Mutex<HashMap<String, Vec<u8>>>,
    next_id: AtomicU64,
}

impl MemDb {
    pub fn len(&self) -> usize {
        self.rows.lock().unwrap().len()
    }
}

/// Transaction backends. The guest only ever holds a handle to one of these.
pub enum TxBackend {
    /// Buffered writes applied to the shared map on commit.
    Mem {
        db: Arc<MemDb>,
        pending: Vec<(String, Vec<u8>)>,
    },
    /// A real Postgres transaction (E00-03).
    Pg(Option<sqlx::Transaction<'static, sqlx::Postgres>>),
}

pub struct TxRes {
    pub backend: TxBackend,
    pub read_only: bool,
}

fn wit_err(code: &str, message: impl Into<String>) -> WitError {
    WitError {
        code: code.into(),
        message: message.into(),
        details: None,
    }
}

/// Per-invocation store data.
pub struct HostState {
    pub table: ResourceTable,
    pub wasi: WasiCtx,
    pub logs: Vec<String>,
}

impl HostState {
    pub fn new() -> Self {
        // No preopens, env, args or network: the guest gets clocks/random only in practice.
        Self {
            table: ResourceTable::new(),
            wasi: WasiCtx::builder().build(),
            logs: Vec::new(),
        }
    }
}

impl Default for HostState {
    fn default() -> Self {
        Self::new()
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

impl cms::host::types::Host for HostState {}

impl cms::host::objects::Host for HostState {
    async fn read_only(&mut self) -> wasmtime::Result<Resource<TxRes>> {
        Err(wasmtime::format_err!(
            "read-only snapshots are not implemented in the S1 spike"
        ))
    }
}

impl cms::host::objects::HostTx for HostState {
    async fn get(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        id: String,
    ) -> wasmtime::Result<Result<Option<Vec<u8>>, WitError>> {
        let tx = self.table.get_mut(&tx)?;
        Ok(match &mut tx.backend {
            TxBackend::Mem { db, pending } => {
                let key = format!("{type_id}/{id}");
                if let Some((_, v)) = pending.iter().find(|(k, _)| *k == key) {
                    Ok(Some(v.clone()))
                } else {
                    Ok(db.rows.lock().unwrap().get(&key).cloned())
                }
            }
            TxBackend::Pg(t) => {
                let t = t.as_mut().context("transaction already finished")?;
                let row: Option<(Vec<u8>,)> = sqlx::query_as(
                    "select data from spike_items where type_id = $1 and id = $2::uuid",
                )
                .bind(&type_id)
                .bind(&id)
                .fetch_optional(&mut **t)
                .await?;
                Ok(row.map(|r| r.0))
            }
        })
    }

    async fn find(
        &mut self,
        _tx: Resource<TxRes>,
        _type_id: String,
        _query: Vec<u8>,
    ) -> wasmtime::Result<Result<Vec<u8>, WitError>> {
        Ok(Err(wit_err(
            "not-implemented",
            "find is out of scope for S1",
        )))
    }

    async fn count(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        _filter: Vec<u8>,
    ) -> wasmtime::Result<Result<u64, WitError>> {
        let tx = self.table.get_mut(&tx)?;
        Ok(match &mut tx.backend {
            TxBackend::Mem { db, pending } => {
                let prefix = format!("{type_id}/");
                let committed = db
                    .rows
                    .lock()
                    .unwrap()
                    .keys()
                    .filter(|k| k.starts_with(&prefix))
                    .count();
                Ok((committed
                    + pending
                        .iter()
                        .filter(|(k, _)| k.starts_with(&prefix))
                        .count()) as u64)
            }
            TxBackend::Pg(t) => {
                let t = t.as_mut().context("transaction already finished")?;
                let (n,): (i64,) =
                    sqlx::query_as("select count(*) from spike_items where type_id = $1")
                        .bind(&type_id)
                        .fetch_one(&mut **t)
                        .await?;
                Ok(n as u64)
            }
        })
    }

    async fn create(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        data: Vec<u8>,
    ) -> wasmtime::Result<Result<String, WitError>> {
        let tx = self.table.get_mut(&tx)?;
        if tx.read_only {
            return Ok(Err(wit_err(
                "forbidden",
                "write on a read-only transaction",
            )));
        }
        Ok(match &mut tx.backend {
            TxBackend::Mem { db, pending } => {
                let id = format!("{:032x}", db.next_id.fetch_add(1, Ordering::Relaxed));
                pending.push((format!("{type_id}/{id}"), data));
                Ok(id)
            }
            TxBackend::Pg(t) => {
                let t = t.as_mut().context("transaction already finished")?;
                let (id,): (String,) = sqlx::query_as(
                    "insert into spike_items (type_id, data) values ($1, $2) returning id::text",
                )
                .bind(&type_id)
                .bind(&data)
                .fetch_one(&mut **t)
                .await?;
                Ok(id)
            }
        })
    }

    async fn update(
        &mut self,
        _tx: Resource<TxRes>,
        _type_id: String,
        _id: String,
        _patch: Vec<u8>,
        _expected_version: u32,
    ) -> wasmtime::Result<Result<(), WitError>> {
        Ok(Err(wit_err(
            "not-implemented",
            "update is out of scope for S1",
        )))
    }

    async fn delete(
        &mut self,
        _tx: Resource<TxRes>,
        _type_id: String,
        _id: String,
    ) -> wasmtime::Result<Result<(), WitError>> {
        Ok(Err(wit_err(
            "not-implemented",
            "delete is out of scope for S1",
        )))
    }

    async fn delete_where(
        &mut self,
        _tx: Resource<TxRes>,
        _type_id: String,
        _filter: Vec<u8>,
    ) -> wasmtime::Result<Result<u64, WitError>> {
        Ok(Err(wit_err(
            "not-implemented",
            "delete-where is out of scope for S1",
        )))
    }

    async fn is_read_only(&mut self, tx: Resource<TxRes>) -> wasmtime::Result<bool> {
        Ok(self.table.get(&tx)?.read_only)
    }

    async fn drop(&mut self, tx: Resource<TxRes>) -> wasmtime::Result<()> {
        // The host owns the handle; it is removed in `invoke`, so a guest-side drop
        // of a borrow never reaches here. Removing defensively keeps the table clean.
        let _ = self.table.delete(tx);
        Ok(())
    }
}

impl cms::host::email::Host for HostState {
    async fn send(
        &mut self,
        template: String,
        to: String,
        _data: Vec<u8>,
    ) -> wasmtime::Result<Result<(), WitError>> {
        self.logs.push(format!("email {template} -> {to}"));
        Ok(Ok(()))
    }
}

impl cms::host::jobs::Host for HostState {
    async fn enqueue(
        &mut self,
        name: String,
        _payload: Vec<u8>,
        _run_at: Option<u64>,
    ) -> wasmtime::Result<Result<(), WitError>> {
        self.logs.push(format!("job {name}"));
        Ok(Ok(()))
    }

    async fn enqueue_with(
        &mut self,
        name: String,
        _payload: Vec<u8>,
        _opts: cms::host::jobs::EnqueueOptions,
    ) -> wasmtime::Result<Result<String, WitError>> {
        self.logs.push(format!("job {name}"));
        Ok(Ok("job-0".into()))
    }
}

impl cms::host::http_egress::Host for HostState {
    async fn fetch(&mut self, _req: Vec<u8>) -> wasmtime::Result<Result<Vec<u8>, WitError>> {
        Ok(Err(wit_err(
            "forbidden",
            "egress is not granted in the S1 spike",
        )))
    }
}

impl cms::host::settings::Host for HostState {
    async fn get(&mut self, _key: String) -> wasmtime::Result<Option<Vec<u8>>> {
        Ok(None)
    }
}

impl cms::host::log::Host for HostState {
    async fn emit(&mut self, level: u8, msg: String, _fields: Vec<u8>) -> wasmtime::Result<()> {
        self.logs.push(format!("log[{level}] {msg}"));
        Ok(())
    }
}

impl cms::host::context::Host for HostState {
    async fn can(&mut self, _permission: String, _scope: Option<String>) -> wasmtime::Result<bool> {
        Ok(false)
    }
}

fn env_flag(name: &str, default: bool) -> bool {
    std::env::var(name).map(|v| v != "0").unwrap_or(default)
}

/// Engine settings under test. `max_instances` sizes the pool.
pub fn engine(max_instances: u32) -> Result<Engine> {
    let mut pool = PoolingAllocationConfig::default();
    pool.total_component_instances(max_instances)
        .total_core_instances(max_instances * 4)
        .total_memories(max_instances * 2)
        .total_tables(max_instances * 4)
        .total_stacks(max_instances)
        .max_memory_size(64 << 20);
    if let Some(kib) = std::env::var("S1_KEEP_RESIDENT_KIB")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    {
        pool.linear_memory_keep_resident(kib << 10)
            .table_keep_resident(kib << 10)
            .async_stack_keep_resident(kib << 10);
    }

    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .epoch_interruption(true)
        .memory_init_cow(true)
        .async_stack_zeroing(env_flag("S1_STACK_ZEROING", true))
        .allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
    if let Some(kib) = std::env::var("S1_ASYNC_STACK_KIB")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    {
        config
            .async_stack_size(kib << 10)
            .max_wasm_stack((kib << 10) / 2);
    }
    Engine::new(&config)
}

/// Starts a thread that advances the engine epoch every [`EPOCH_TICK`].
/// Dropping the returned guard stops it.
pub struct EpochTicker(Arc<AtomicBool>);

impl EpochTicker {
    pub fn start(engine: &Engine) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (engine, flag) = (engine.clone(), stop.clone());
        std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                std::thread::sleep(EPOCH_TICK);
                engine.increment_epoch();
            }
        });
        Self(stop)
    }
}

impl Drop for EpochTicker {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Capabilities a module declares in `module.toml` (subset relevant to linking).
#[derive(Clone, Debug, Default)]
pub struct Capabilities {
    pub email: bool,
    pub jobs: bool,
    pub http: bool,
}

/// Builds a linker that only provides the imports the module declares.
/// `types`, `objects`, `settings`, `log`, `context` and WASI are always linked.
pub fn linker(engine: &Engine, caps: &Capabilities) -> Result<Linker<HostState>> {
    let mut linker = Linker::<HostState>::new(engine);
    wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
    type D = HasSelf<HostState>;
    cms::host::types::add_to_linker::<HostState, D>(&mut linker, |s| s)?;
    cms::host::objects::add_to_linker::<HostState, D>(&mut linker, |s| s)?;
    cms::host::settings::add_to_linker::<HostState, D>(&mut linker, |s| s)?;
    cms::host::log::add_to_linker::<HostState, D>(&mut linker, |s| s)?;
    cms::host::context::add_to_linker::<HostState, D>(&mut linker, |s| s)?;
    if caps.email {
        cms::host::email::add_to_linker::<HostState, D>(&mut linker, |s| s)?;
    }
    if caps.jobs {
        cms::host::jobs::add_to_linker::<HostState, D>(&mut linker, |s| s)?;
    }
    if caps.http {
        cms::host::http_egress::add_to_linker::<HostState, D>(&mut linker, |s| s)?;
    }
    Ok(linker)
}

/// A compiled, pre-linked module ready for per-invocation instantiation.
#[derive(Clone)]
pub struct LoadedModule {
    pub pre: ModulePre<HostState>,
}

impl LoadedModule {
    pub fn load(engine: &Engine, wasm: &[u8], caps: &Capabilities) -> Result<Self> {
        let component = Component::new(engine, wasm)?;
        let linker = linker(engine, caps)?;
        let pre = ModulePre::new(linker.instantiate_pre(&component)?)?;
        Ok(Self { pre })
    }
}

pub fn invocation() -> Invocation {
    Invocation {
        request_id: "req-0".into(),
        trace_id: "trace-0".into(),
        release_id: "rel-0".into(),
        principal: PrincipalKind::System,
        user_id: None,
        locale: "en".into(),
        now_ms: 0,
    }
}

/// Outcome of one command invocation.
#[derive(Debug)]
pub enum Outcome {
    Ok(Vec<u8>),
    /// The guest returned a typed error; the host rolled back.
    GuestError(WitError),
    /// The guest trapped or hit its deadline; the host rolled back.
    Trap(wasmtime::Error),
}

/// Runs one command in a fresh store: instantiate from `InstancePre`, call,
/// then commit on `Ok` and roll back on anything else.
pub async fn invoke(
    engine: &Engine,
    module: &LoadedModule,
    name: &str,
    input: &[u8],
    backend: TxBackend,
    deadline_ticks: u64,
) -> Result<Outcome> {
    let mut store = Store::new(engine, HostState::new());
    store.set_epoch_deadline(deadline_ticks);
    store.epoch_deadline_trap();

    let tx = store.data_mut().table.push(TxRes {
        backend,
        read_only: false,
    })?;
    let tx_rep = tx.rep();

    let result = async {
        let instance = module.pre.instantiate_async(&mut store).await?;
        instance
            .cms_guest_handlers()
            .call_run_command(
                &mut store,
                &invocation(),
                name,
                &input.to_vec(),
                Resource::new_borrow(tx_rep),
            )
            .await
    }
    .await;

    let tx: TxRes = store
        .data_mut()
        .table
        .delete(Resource::<TxRes>::new_own(tx_rep))?;
    let commit = matches!(result, Ok(Ok(_)));
    finish(tx.backend, commit).await?;

    Ok(match result {
        Ok(Ok(out)) => Outcome::Ok(out),
        Ok(Err(e)) => Outcome::GuestError(e),
        Err(trap) => Outcome::Trap(trap),
    })
}

async fn finish(backend: TxBackend, commit: bool) -> Result<()> {
    match backend {
        TxBackend::Mem { db, pending } => {
            if commit {
                db.rows.lock().unwrap().extend(pending);
            }
        }
        TxBackend::Pg(Some(t)) => {
            if commit {
                t.commit().await?;
            } else {
                t.rollback().await?;
            }
        }
        TxBackend::Pg(None) => {}
    }
    Ok(())
}
