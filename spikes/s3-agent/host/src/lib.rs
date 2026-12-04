//! S3 test host: the S1 host (Wasmtime 48 LTS, pooled `InstancePre`, epoch
//! deadlines, host-held transaction resource) extended so a real module can run:
//! a JSONB object store, transactional job enqueue, the caller's user id, and a
//! choice of isolation level with retry on serialization failure.
//! Throwaway spike code; see `docs/research/spikes/s3-agent.md`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;
use sqlx::PgPool;
use wasmtime::Result;
use wasmtime::component::{Component, HasSelf, Linker, Resource, ResourceTable};
use wasmtime::error::Context;
use wasmtime::{Config, Engine, InstanceAllocationStrategy, PoolingAllocationConfig, Store};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "../crates/cms-sdk/wit",
    world: "cms:guest/module",
    imports: { default: async | trappable },
    exports: { default: async },
    with: {
        "cms:host/objects@1.0.0.tx": TxRes,
    },
});

use cms::host::types::{Error as WitError, Invocation, PrincipalKind};

pub const EPOCH_TICK: Duration = Duration::from_millis(1);

/// Schema for the spike's generic object store. Real installs use per-type tables (S2).
pub const SCHEMA: &str = r#"
create table if not exists objects (
    id uuid primary key default gen_random_uuid(),
    type_id text not null,
    data jsonb not null,
    version int not null default 1
);
create index if not exists objects_type on objects (type_id);
create table if not exists jobs (
    id bigserial primary key,
    name text not null,
    payload bytea not null,
    created_at timestamptz not null default now()
);
"#;

pub struct TxRes {
    pub tx: Option<sqlx::Transaction<'static, sqlx::Postgres>>,
}

fn wit_err(code: &str, message: impl Into<String>) -> WitError {
    WitError {
        code: code.into(),
        message: message.into(),
        details: None,
    }
}

fn json_of(bytes: &[u8]) -> std::result::Result<Value, WitError> {
    cms_sdk::types::decode::<Value>(bytes).map_err(|e| wit_err("invalid_input", e))
}

/// `{field, op, value}` from the SDK's typed filter, as SQL over `data`.
fn filter_sql(filter: &Value) -> std::result::Result<(String, String, Value), WitError> {
    let field = filter["field"]
        .as_str()
        .ok_or_else(|| wit_err("invalid_filter", "missing field"))?;
    if !field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(wit_err("invalid_filter", "bad field name"));
    }
    let op = match filter["op"].as_str() {
        Some("eq") => "=",
        Some("ne") => "<>",
        Some("gte") => ">=",
        Some("lte") => "<=",
        _ => return Err(wit_err("invalid_filter", "unknown op")),
    };
    Ok((field.to_string(), op.to_string(), filter["value"].clone()))
}

/// `<head> where type_id = $1 and data -> $2 <op> $3<tail>`. Audited: `head`/`tail` are
/// literals and `op` comes only from the allow-list in [`filter_sql`]; the field name and
/// value are bind parameters.
fn where_sql(head: &str, op: &str, tail: &str) -> sqlx::AssertSqlSafe<String> {
    assert!(["=", "<>", ">=", "<="].contains(&op));
    sqlx::AssertSqlSafe(format!(
        "{head} where type_id = $1 and data -> $2 {op} $3{tail}"
    ))
}

pub struct HostState {
    pub table: ResourceTable,
    pub wasi: WasiCtx,
    /// The invocation's transaction, so `jobs.enqueue` writes in the same tx.
    pub current_tx: Option<u32>,
    pub logs: Vec<String>,
}

impl HostState {
    pub fn new() -> Self {
        Self {
            table: ResourceTable::new(),
            wasi: WasiCtx::builder().build(),
            current_tx: None,
            logs: Vec::new(),
        }
    }

    fn tx(
        &mut self,
        res: &Resource<TxRes>,
    ) -> Result<&mut sqlx::Transaction<'static, sqlx::Postgres>> {
        self.table
            .get_mut(res)?
            .tx
            .as_mut()
            .context("transaction already finished")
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
            "read-only snapshots are not implemented in the spike"
        ))
    }
}

impl cms::host::objects::HostTx for HostState {
    async fn get(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        id: String,
    ) -> Result<Result<Option<Vec<u8>>, WitError>> {
        let Ok(uuid) = id.parse::<sqlx::types::Uuid>() else {
            return Ok(Ok(None));
        };
        let t = self.tx(&tx)?;
        let row: Option<(Value,)> = sqlx::query_as(
            "select data || jsonb_build_object('id', id::text, 'version', version) from objects where type_id = $1 and id = $2",
        )
        .bind(&type_id)
        .bind(uuid)
        .fetch_optional(&mut **t)
        .await?;
        Ok(Ok(row.map(|r| cms_sdk::types::encode_json(&r.0))))
    }

    async fn find(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        filter: Vec<u8>,
    ) -> Result<Result<Vec<u8>, WitError>> {
        let (field, op, value) = match json_of(&filter).and_then(|f| filter_sql(&f)) {
            Ok(x) => x,
            Err(e) => return Ok(Err(e)),
        };
        let t = self.tx(&tx)?;
        let rows: Vec<(Value,)> = sqlx::query_as(where_sql(
            "select data || jsonb_build_object('id', id::text, 'version', version) from objects",
            &op,
            " limit 1000",
        ))
        .bind(&type_id)
        .bind(&field)
        .bind(value)
        .fetch_all(&mut **t)
        .await?;
        let items: Value = rows.into_iter().map(|r| r.0).collect();
        Ok(Ok(cms_sdk::types::encode_json(&items)))
    }

    async fn count(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        filter: Vec<u8>,
    ) -> Result<Result<u64, WitError>> {
        let (field, op, value) = match json_of(&filter).and_then(|f| filter_sql(&f)) {
            Ok(x) => x,
            Err(e) => return Ok(Err(e)),
        };
        let t = self.tx(&tx)?;
        let (n,): (i64,) = sqlx::query_as(where_sql("select count(*) from objects", &op, ""))
            .bind(&type_id)
            .bind(&field)
            .bind(value)
            .fetch_one(&mut **t)
            .await?;
        Ok(Ok(n as u64))
    }

    async fn create(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        data: Vec<u8>,
    ) -> Result<Result<String, WitError>> {
        let mut v = match json_of(&data) {
            Ok(v) if v.is_object() => v,
            Ok(_) => return Ok(Err(wit_err("validation_failed", "objects are maps"))),
            Err(e) => return Ok(Err(e)),
        };
        if let Some(m) = v.as_object_mut() {
            m.remove("id");
            m.remove("version");
        }
        let t = self.tx(&tx)?;
        let (id,): (String,) = sqlx::query_as(
            "insert into objects (type_id, data) values ($1, $2) returning id::text",
        )
        .bind(&type_id)
        .bind(v)
        .fetch_one(&mut **t)
        .await?;
        Ok(Ok(id))
    }

    async fn update(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        id: String,
        patch: Vec<u8>,
        expected_version: u32,
    ) -> Result<Result<(), WitError>> {
        let patch = match json_of(&patch) {
            Ok(v) => v,
            Err(e) => return Ok(Err(e)),
        };
        let Ok(uuid) = id.parse::<sqlx::types::Uuid>() else {
            return Ok(Err(wit_err("not_found", "no such object")));
        };
        let t = self.tx(&tx)?;
        let done = sqlx::query(
            "update objects set data = data || $1, version = version + 1 where type_id = $2 and id = $3 and version = $4",
        )
        .bind(patch)
        .bind(&type_id)
        .bind(uuid)
        .bind(expected_version as i32)
        .execute(&mut **t)
        .await?;
        Ok(if done.rows_affected() == 1 {
            Ok(())
        } else {
            Err(wit_err("conflict", "object changed or missing"))
        })
    }

    async fn delete(
        &mut self,
        _tx: Resource<TxRes>,
        _type_id: String,
        _id: String,
    ) -> Result<Result<(), WitError>> {
        Ok(Err(wit_err(
            "not_implemented",
            "delete is out of scope for S3",
        )))
    }

    async fn delete_where(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        filter: Vec<u8>,
    ) -> Result<Result<u64, WitError>> {
        let (field, op, value) = match json_of(&filter).and_then(|f| filter_sql(&f)) {
            Ok(x) => x,
            Err(e) => return Ok(Err(e)),
        };
        let t = self.tx(&tx)?;
        let done = sqlx::query(where_sql("delete from objects", &op, ""))
            .bind(&type_id)
            .bind(&field)
            .bind(value)
            .execute(&mut **t)
            .await?;
        Ok(Ok(done.rows_affected()))
    }

    async fn is_read_only(&mut self, _tx: Resource<TxRes>) -> Result<bool> {
        Ok(false)
    }

    async fn drop(&mut self, tx: Resource<TxRes>) -> Result<()> {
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
    ) -> Result<Result<(), WitError>> {
        self.logs.push(format!("email {template} -> {to}"));
        Ok(Ok(()))
    }
}

impl cms::host::jobs::Host for HostState {
    async fn enqueue(
        &mut self,
        name: String,
        payload: Vec<u8>,
        _run_at: Option<u64>,
    ) -> Result<Result<(), WitError>> {
        let rep = self.current_tx.context("enqueue outside an invocation")?;
        let t = self.tx(&Resource::new_borrow(rep))?;
        sqlx::query("insert into jobs (name, payload) values ($1, $2)")
            .bind(&name)
            .bind(&payload)
            .execute(&mut **t)
            .await?;
        Ok(Ok(()))
    }

    async fn enqueue_with(
        &mut self,
        name: String,
        payload: Vec<u8>,
        _opts: cms::host::jobs::EnqueueOptions,
    ) -> Result<Result<String, WitError>> {
        Ok(self
            .enqueue(name, payload, None)
            .await?
            .map(|_| "job".into()))
    }
}

impl cms::host::http_egress::Host for HostState {
    async fn fetch(&mut self, _req: Vec<u8>) -> Result<Result<Vec<u8>, WitError>> {
        Ok(Err(wit_err(
            "forbidden",
            "egress is not granted in the spike",
        )))
    }
}

impl cms::host::settings::Host for HostState {
    async fn get(&mut self, _key: String) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
}

impl cms::host::log::Host for HostState {
    async fn emit(&mut self, level: u8, msg: String, _fields: Vec<u8>) -> Result<()> {
        self.logs.push(format!("log[{level}] {msg}"));
        Ok(())
    }
}

impl cms::host::context::Host for HostState {
    async fn can(&mut self, _permission: String, _scope: Option<String>) -> Result<bool> {
        Ok(false)
    }
}

pub fn engine(max_instances: u32) -> Result<Engine> {
    let mut pool = PoolingAllocationConfig::default();
    pool.total_component_instances(max_instances)
        .total_core_instances(max_instances * 4)
        .total_memories(max_instances * 2)
        .total_tables(max_instances * 4)
        .total_stacks(max_instances)
        .max_memory_size(64 << 20);
    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .epoch_interruption(true)
        .memory_init_cow(true)
        .async_stack_zeroing(true)
        .allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
    Engine::new(&config)
}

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

#[derive(Clone, Debug, Default)]
pub struct Capabilities {
    pub email: bool,
    pub jobs: bool,
    pub http: bool,
}

impl Capabilities {
    /// Reads the `capabilities` list of a `module.toml`.
    pub fn from_module_toml(text: &str) -> Self {
        let caps: Vec<String> = text
            .lines()
            .find(|l| l.trim_start().starts_with("capabilities"))
            .and_then(|l| l.split_once('='))
            .map(|(_, list)| {
                list.trim()
                    .trim_matches(['[', ']'])
                    .split(',')
                    .map(|c| c.trim().trim_matches('"').to_string())
                    .collect()
            })
            .unwrap_or_default();
        Self {
            email: caps.iter().any(|c| c == "email:send"),
            jobs: caps.iter().any(|c| c == "jobs"),
            http: caps.iter().any(|c| c.starts_with("http:")),
        }
    }
}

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

#[derive(Clone)]
pub struct LoadedModule {
    pub pre: ModulePre<HostState>,
}

impl LoadedModule {
    pub fn load(engine: &Engine, wasm: &[u8], caps: &Capabilities) -> Result<Self> {
        let component = Component::new(engine, wasm)?;
        let linker = linker(engine, caps)?;
        Ok(Self {
            pre: ModulePre::new(linker.instantiate_pre(&component)?)?,
        })
    }
}

pub fn invocation(user_id: Option<&str>) -> Invocation {
    Invocation {
        request_id: "req".into(),
        trace_id: "trace".into(),
        release_id: "rel".into(),
        principal: if user_id.is_some() {
            PrincipalKind::User
        } else {
            PrincipalKind::System
        },
        user_id: user_id.map(str::to_string),
        locale: "en".into(),
        now_ms: 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Isolation {
    ReadCommitted,
    Serializable,
}

#[derive(Debug)]
pub enum Outcome {
    Ok(Vec<u8>),
    GuestError(WitError),
    Trap(wasmtime::Error),
}

/// What happened across attempts.
#[derive(Debug)]
pub struct Invoked {
    pub outcome: Outcome,
    pub attempts: u32,
}

fn is_retryable(e: &wasmtime::Error) -> bool {
    // 40001 serialization_failure, 40P01 deadlock_detected.
    e.chain().any(|c| {
        c.downcast_ref::<sqlx::Error>()
            .and_then(|s| s.as_database_error())
            .and_then(|d| d.code())
            .is_some_and(|code| code == "40001" || code == "40P01")
    })
}

async fn attempt(
    engine: &Engine,
    module: &LoadedModule,
    pool: &PgPool,
    kind: Kind<'_>,
    input: &[u8],
    user_id: Option<&str>,
    isolation: Isolation,
) -> Result<Outcome> {
    let mut tx = pool.begin().await?;
    if isolation == Isolation::Serializable {
        sqlx::query("set transaction isolation level serializable")
            .execute(&mut *tx)
            .await?;
    }
    let mut store = Store::new(engine, HostState::new());
    store.set_epoch_deadline(5_000);
    store.epoch_deadline_trap();
    let res = store.data_mut().table.push(TxRes { tx: Some(tx) })?;
    let rep = res.rep();
    store.data_mut().current_tx = Some(rep);

    let result = async {
        let instance = module.pre.instantiate_async(&mut store).await?;
        let h = instance.cms_guest_handlers();
        let inv = invocation(user_id);
        match kind {
            Kind::Command(name) => {
                h.call_run_command(
                    &mut store,
                    &inv,
                    name,
                    &input.to_vec(),
                    Resource::new_borrow(rep),
                )
                .await
            }
            Kind::Event(name) => h
                .call_on_event(
                    &mut store,
                    &inv,
                    name,
                    "evt-1",
                    &input.to_vec(),
                    Resource::new_borrow(rep),
                )
                .await
                .map(|r| r.map(|()| Vec::new())),
        }
    }
    .await;

    let txres: TxRes = store
        .data_mut()
        .table
        .delete(Resource::<TxRes>::new_own(rep))?;
    let tx = txres.tx.context("tx missing")?;
    match result {
        Ok(Ok(out)) => {
            tx.commit().await?;
            Ok(Outcome::Ok(out))
        }
        Ok(Err(e)) => {
            tx.rollback().await?;
            Ok(Outcome::GuestError(e))
        }
        Err(trap) => {
            tx.rollback().await?;
            Ok(Outcome::Trap(trap))
        }
    }
}

#[derive(Clone, Copy)]
pub enum Kind<'a> {
    Command(&'a str),
    Event(&'a str),
}

/// Runs a handler in a fresh store and transaction; on a serialization failure or
/// deadlock (in a host call or at commit) the whole invocation is re-run, up to
/// `max_attempts`. Guests are deterministic per input, so a re-run is safe.
#[allow(clippy::too_many_arguments)]
pub async fn invoke(
    engine: &Engine,
    module: &LoadedModule,
    pool: &PgPool,
    kind: Kind<'_>,
    input: &[u8],
    user_id: Option<&str>,
    isolation: Isolation,
    max_attempts: u32,
) -> Result<Invoked> {
    let mut attempts = 0;
    loop {
        attempts += 1;
        let r = attempt(engine, module, pool, kind, input, user_id, isolation).await;
        let retry = match &r {
            Err(e) => is_retryable(e),
            Ok(Outcome::Trap(e)) => is_retryable(e),
            _ => false,
        };
        if retry && attempts < max_attempts {
            let jitter = (attempts as u64 * 7 + std::process::id() as u64 % 5) % 20;
            tokio::time::sleep(Duration::from_millis(2 + jitter)).await;
            continue;
        }
        return r.map(|outcome| Invoked { outcome, attempts });
    }
}

/// Creates the spike schema in `pool`'s database.
pub async fn migrate(pool: &PgPool) -> Result<()> {
    sqlx::raw_sql(SCHEMA).execute(pool).await?;
    Ok(())
}

pub async fn connect(url: Option<&str>) -> Result<PgPool> {
    let url = match url {
        Some(u) => u.to_string(),
        None => std::env::var("S3_DATABASE_URL").unwrap_or_else(|_| {
            let user = std::env::var("USER").unwrap_or_else(|_| "postgres".into());
            format!("postgres://{user}@localhost/wordrust_spike_s3?host=/tmp")
        }),
    };
    Ok(sqlx::postgres::PgPoolOptions::new()
        .max_connections(32)
        .connect(&url)
        .await?)
}
