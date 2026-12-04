//! `cms-host`: runs site modules (Rust compiled to `wasm32-wasip2` components)
//! in Wasmtime, against the `cms@N` WIT contracts (ADR-001, extension-api §3–§4;
//! every supported major side by side, E09-13).
//!
//! - [`engine`]: one Wasmtime engine per process (pooling, epochs).
//! - [`module`]: manifest + component → a pre-linked module; the linker defines
//!   only the interfaces the manifest's capabilities allow.
//! - [`grants`]: capability checks at link time and on every object call.
//! - [`cache`]: the HMAC-verified `.cwasm` cache.
//! - [`world`]: calling a guest whatever WIT major it was built against.
//! - [`WasmRuntime`]: the [`ModuleRuntime`] core calls into.
//!
//! ```ignore
//! let runtime = WasmRuntime::load_dir(&modules_dir, Some(&cache), "release-1")?;
//! state.install_runtime(Arc::new(runtime))?;
//! ```

mod bindings;
pub mod cache;
mod convert;
pub mod engine;
pub mod grants;
mod host_impl;
mod invoke;
mod log_rate;
pub mod module;
mod state;
mod trace;
pub mod world;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cms_core::AppState;
use cms_core::error::{ApiError, ApiResult};
use cms_core::extension::{
    Interception, Invocation, Manifest, ModuleRuntime, Outcome, RuntimeFuture,
};
use wasmtime::Engine;

pub use cache::CwasmCache;
pub use engine::EngineConfig;
pub use invoke::{MAX_ATTEMPTS, coredump_in};
pub use module::{LoadError, LoadedModule};

/// The modules of one release, ready to run.
pub struct WasmRuntime {
    runner: invoke::Runner,
    _ticker: engine::EpochTicker,
    modules: BTreeMap<String, Arc<LoadedModule>>,
    release_id: String,
    interceptor_deadline: Duration,
    filter_deadline: Duration,
}

impl WasmRuntime {
    /// An empty runtime with its own engine.
    pub fn new(config: &EngineConfig, release_id: impl Into<String>) -> wasmtime::Result<Self> {
        let engine = engine::engine(config)?;
        let ticker = engine::EpochTicker::start(&engine);
        Ok(Self {
            runner: invoke::Runner {
                engine,
                coredumps: config.coredumps.clone(),
            },
            _ticker: ticker,
            modules: BTreeMap::new(),
            release_id: release_id.into(),
            interceptor_deadline: module::INTERCEPTOR_DEADLINE,
            filter_deadline: module::FILTER_DEADLINE,
        })
    }

    /// Overrides the filter deadline (default 10 ms).
    pub fn with_filter_deadline(mut self, deadline: Duration) -> Self {
        self.filter_deadline = deadline;
        self
    }

    /// Overrides the interceptor deadline (default 5 ms).
    pub fn with_interceptor_deadline(mut self, deadline: Duration) -> Self {
        self.interceptor_deadline = deadline;
        self
    }

    fn loaded(&self, id: &str) -> ApiResult<Arc<LoadedModule>> {
        self.modules.get(id).cloned().ok_or_else(|| {
            ApiError::new(
                axum::http::StatusCode::NOT_FOUND,
                "module_not_loaded",
                format!("Module {id} isn't loaded."),
            )
        })
    }

    pub fn engine(&self) -> &Engine {
        &self.runner.engine
    }

    /// Adds a compiled module. Refuses a second module with the same id: one
    /// silently replacing another would hand it the first one's contracts.
    pub fn add(&mut self, module: LoadedModule) -> Result<(), LoadError> {
        let id = module.manifest.id.clone();
        if self.modules.contains_key(&id) {
            return Err(LoadError::Manifest {
                path: id.clone(),
                message: format!("two modules have the id `{id}`"),
            });
        }
        self.modules.insert(id, Arc::new(module));
        Ok(())
    }

    /// Loads every subdirectory of `dir` that holds a `module.toml` (and its
    /// `<id>.wasm`). Blocking: compiles each module unless `cache` has it.
    pub fn load_dir(
        dir: &Path,
        cache: Option<&CwasmCache>,
        release_id: impl Into<String>,
    ) -> Result<Self, LoadError> {
        let mut runtime =
            Self::new(&EngineConfig::default(), release_id).map_err(|e| LoadError::Compile {
                module: "(engine)".into(),
                message: format!("{e:#}"),
            })?;
        let entries = std::fs::read_dir(dir).map_err(|source| LoadError::Read {
            path: dir.display().to_string(),
            source,
        })?;
        let mut dirs: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("module.toml").is_file())
            .collect();
        dirs.sort();
        for module_dir in dirs {
            let module = LoadedModule::load_dir(runtime.engine(), &module_dir, cache)?;
            runtime.add(module)?;
        }
        Ok(runtime)
    }

    pub fn module(&self, id: &str) -> Option<&Arc<LoadedModule>> {
        self.modules.get(id)
    }
}

impl ModuleRuntime for WasmRuntime {
    fn manifests(&self) -> Vec<Manifest> {
        self.modules.values().map(|m| m.manifest.clone()).collect()
    }

    fn invoke<'a>(
        &'a self,
        state: &'a AppState,
        invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Outcome>> {
        Box::pin(async move {
            let module = self.loaded(&invocation.module)?;
            invoke::invoke(&self.runner, module, state, &self.release_id, &invocation).await
        })
    }

    fn intercept<'a>(
        &'a self,
        state: &'a AppState,
        conn: &'a mut sqlx::PgConnection,
        invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Interception>> {
        Box::pin(async move {
            let module = self.loaded(&invocation.module)?;
            invoke::intercept(
                &self.runner,
                module,
                state,
                &self.release_id,
                conn,
                &invocation,
                self.interceptor_deadline,
            )
            .await
        })
    }

    fn filter<'a>(
        &'a self,
        state: &'a AppState,
        invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Outcome>> {
        Box::pin(async move {
            let module = self.loaded(&invocation.module)?;
            invoke::filter(
                &self.runner,
                module,
                state,
                &self.release_id,
                &invocation,
                self.filter_deadline,
            )
            .await
        })
    }
}
