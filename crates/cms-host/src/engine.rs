//! The Wasmtime engine (E09-01): one per process, shared by every module.
//!
//! - Pooling allocator with copy-on-write heap images, so instantiating from an
//!   `InstancePre` costs microseconds (S1).
//! - Epoch interruption with a 1 ms ticker: deadlines are wall-clock time (S6).
//! - `async_stack_zeroing` stays on: a fiber stack never carries one
//!   invocation's data into the next (C14).
//! - Per-module memory limits come from `module.toml` `[limits]` through the
//!   store limiter; the pool's cap is the hard ceiling.
//! - Coredumps on trap only where [`EngineConfig::coredumps`] asks for them
//!   (`test-host` in the sandbox, E09-14). A coredump holds the instance's
//!   memory, so production never writes them.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use wasmtime::{Config, Engine, InstanceAllocationStrategy, PoolingAllocationConfig};

/// How often the epoch advances. Deadlines are counted in ticks of this size.
pub const EPOCH_TICK: Duration = Duration::from_millis(1);

/// Engine-wide limits.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Most module instances alive at once (concurrent invocations).
    pub max_instances: u32,
    /// Hard ceiling on one instance's linear memory, in MiB.
    pub max_memory_mib: u32,
    /// Where a trapping invocation writes its coredump. `None` (the default)
    /// writes none.
    pub coredumps: Option<PathBuf>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            max_instances: 256,
            max_memory_mib: 64,
            coredumps: None,
        }
    }
}

pub fn engine(cfg: &EngineConfig) -> wasmtime::Result<Engine> {
    let n = cfg.max_instances;
    let mut pool = PoolingAllocationConfig::default();
    pool.total_component_instances(n)
        .total_core_instances(n * 4)
        .total_memories(n * 2)
        .total_tables(n * 4)
        .total_stacks(n)
        .max_memory_size((cfg.max_memory_mib as usize) << 20);
    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .epoch_interruption(true)
        .memory_init_cow(true)
        .async_stack_zeroing(true)
        .coredump_on_trap(cfg.coredumps.is_some())
        .allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
    Engine::new(&config)
}

/// Advances the engine's epoch every [`EPOCH_TICK`] until dropped.
pub struct EpochTicker(Arc<AtomicBool>);

impl EpochTicker {
    pub fn start(engine: &Engine) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (engine, flag) = (engine.clone(), stop.clone());
        std::thread::Builder::new()
            .name("wasm-epoch".into())
            .spawn(move || {
                while !flag.load(Ordering::Relaxed) {
                    std::thread::sleep(EPOCH_TICK);
                    engine.increment_epoch();
                }
            })
            .expect("spawning the epoch thread");
        Self(stop)
    }
}

impl Drop for EpochTicker {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Converts a deadline into epoch ticks (at least one).
pub fn ticks(deadline: Duration) -> u64 {
    (deadline.as_millis() / EPOCH_TICK.as_millis()).max(1) as u64
}
