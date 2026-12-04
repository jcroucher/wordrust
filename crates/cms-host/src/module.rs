//! Loading a module: manifest + component → a pre-linked `ModulePre`.

use std::path::Path;
use std::time::Duration;

use cms_core::extension::Manifest;
use wasmtime::Engine;
use wasmtime::component::{Component, Linker};

use crate::cache::{CwasmCache, Source};
use crate::grants::{Grants, ImportGap, import_gaps};
use crate::state::HostState;
use crate::world::{Major, Pre};

/// Default limits when `module.toml` has no `[limits]`.
pub const DEFAULT_MEMORY_MIB: u32 = 32;
pub const DEFAULT_COMMAND_DEADLINE: Duration = Duration::from_millis(1000);
/// Jobs and event handlers run in the background and get longer.
pub const BACKGROUND_DEADLINE: Duration = Duration::from_secs(10);
/// Interceptors hold row locks inside someone else's write (extension-api §2).
pub const INTERCEPTOR_DEADLINE: Duration = Duration::from_millis(5);
/// Filters run on the render path (10 ms wall clock since S6).
pub const FILTER_DEADLINE: Duration = Duration::from_millis(10);

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("reading {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("{path}: {message}")]
    Manifest { path: String, message: String },
    #[error("module {module}: invalid capabilities: {}", .errors.join("; "))]
    Capabilities { module: String, errors: Vec<String> },
    #[error("module {module} needs more than module.toml grants:\n{}", .gaps.iter().map(|g| format!("- {g}")).collect::<Vec<_>>().join("\n"))]
    Imports {
        module: String,
        gaps: Vec<ImportGap>,
    },
    #[error("module {module}: {message}")]
    Compile { module: String, message: String },
}

pub struct LoadedModule {
    pub manifest: Manifest,
    pub grants: Grants,
    /// Pre-linked against the WIT major its `contract` names (E09-13).
    pub pre: Pre,
    pub memory_mib: u32,
    pub command_deadline: Duration,
    /// Whether the component came from the `.cwasm` cache.
    pub source: Source,
}

impl LoadedModule {
    /// Compiles (or loads from `cache`) and links a module. Blocking: compiling
    /// takes up to a few hundred milliseconds, so call it off the async runtime.
    pub fn load(
        engine: &Engine,
        manifest: Manifest,
        wasm: &[u8],
        cache: Option<&CwasmCache>,
    ) -> Result<Self, LoadError> {
        let module = manifest.id.clone();
        if !is_module_id(&module) {
            return Err(LoadError::Manifest {
                path: module.clone(),
                message: "the module id must match [a-z][a-z0-9_]*".into(),
            });
        }
        let major = Major::of(&manifest.contract).ok_or_else(|| LoadError::Manifest {
            path: module.clone(),
            message: format!(
                "contract `{}` isn't supported by this host (it runs {})",
                manifest.contract,
                cms_core::extension::registry::SUPPORTED_CONTRACTS.join(", ")
            ),
        })?;
        let grants =
            Grants::from_manifest(&manifest).map_err(|errors| LoadError::Capabilities {
                module: module.clone(),
                errors,
            })?;
        let compile = |e: wasmtime::Error| LoadError::Compile {
            module: module.clone(),
            message: format!("{e:#}"),
        };
        let (component, source) = match cache {
            Some(cache) => cache.component(engine, wasm).map_err(compile)?,
            None => (
                Component::new(engine, wasm).map_err(compile)?,
                Source::Compiled,
            ),
        };
        let gaps = import_gaps(engine, &component, &grants);
        if !gaps.is_empty() {
            return Err(LoadError::Imports { module, gaps });
        }
        let pre = Pre::new(engine, major, &grants, &component).map_err(|e| LoadError::Compile {
            module: module.clone(),
            message: format!(
                "{e:#} (module.toml says `{}`: was it built against that WIT major?)",
                major.contract()
            ),
        })?;
        Ok(Self {
            memory_mib: manifest.limits.memory_mib.unwrap_or(DEFAULT_MEMORY_MIB),
            command_deadline: manifest
                .limits
                .command_deadline_ms
                .map(|ms| Duration::from_millis(ms.into()))
                .unwrap_or(DEFAULT_COMMAND_DEADLINE),
            manifest,
            grants,
            pre,
            source,
        })
    }

    /// Loads `<dir>/module.toml` and `<dir>/<id>.wasm`.
    pub fn load_dir(
        engine: &Engine,
        dir: &Path,
        cache: Option<&CwasmCache>,
    ) -> Result<Self, LoadError> {
        let manifest_path = dir.join("module.toml");
        let text = std::fs::read_to_string(&manifest_path).map_err(|source| LoadError::Read {
            path: manifest_path.display().to_string(),
            source,
        })?;
        let manifest = Manifest::parse(&text).map_err(|e| LoadError::Manifest {
            path: manifest_path.display().to_string(),
            message: e.to_string(),
        })?;
        // The id names a file below, so check it before using it: it must be a
        // plain module id and match its directory.
        if !is_module_id(&manifest.id)
            || dir.file_name().and_then(|n| n.to_str()) != Some(manifest.id.as_str())
        {
            return Err(LoadError::Manifest {
                path: manifest_path.display().to_string(),
                message: format!(
                    "the id `{}` must match [a-z][a-z0-9_]* and the module's directory name",
                    manifest.id
                ),
            });
        }
        let wasm_path = dir.join(format!("{}.wasm", manifest.id));
        let wasm = std::fs::read(&wasm_path).map_err(|source| LoadError::Read {
            path: wasm_path.display().to_string(),
            source,
        })?;
        Self::load(engine, manifest, &wasm, cache)
    }
}

/// A `cms@1` linker with exactly the interfaces `grants` allow (E09-03). An
/// import the linker doesn't define makes `instantiate_pre` fail, so an
/// undeclared capability can't be reached at run time. Other majors:
/// [`crate::world::linker`].
pub fn linker(engine: &Engine, grants: &Grants) -> wasmtime::Result<Linker<HostState>> {
    crate::world::linker(engine, Major::V1, grants)
}

/// The WASI subset Rust's standard library needs (S1): streams, clocks,
/// randomness and stdio (captured into the module's log). No filesystem, no
/// sockets: those imports fail to link.
pub(crate) fn add_wasi(l: &mut Linker<HostState>) -> wasmtime::Result<()> {
    use wasmtime_wasi::cli::{WasiCli, WasiCliView};
    use wasmtime_wasi::clocks::{WasiClocks, WasiClocksView};
    use wasmtime_wasi::p2::bindings::{cli, clocks, random};
    use wasmtime_wasi::random::WasiRandom;

    wasmtime_wasi_io::add_to_linker_async(l)?;
    clocks::wall_clock::add_to_linker::<HostState, WasiClocks>(l, HostState::clocks)?;
    clocks::monotonic_clock::add_to_linker::<HostState, WasiClocks>(l, HostState::clocks)?;
    random::random::add_to_linker::<HostState, WasiRandom>(l, |s| &mut s.random)?;
    random::insecure::add_to_linker::<HostState, WasiRandom>(l, |s| &mut s.random)?;
    random::insecure_seed::add_to_linker::<HostState, WasiRandom>(l, |s| &mut s.random)?;
    cli::exit::add_to_linker::<HostState, WasiCli>(l, HostState::cli)?;
    cli::environment::add_to_linker::<HostState, WasiCli>(l, HostState::cli)?;
    cli::stdin::add_to_linker::<HostState, WasiCli>(l, HostState::cli)?;
    cli::stdout::add_to_linker::<HostState, WasiCli>(l, HostState::cli)?;
    cli::stderr::add_to_linker::<HostState, WasiCli>(l, HostState::cli)?;
    cli::terminal_input::add_to_linker::<HostState, WasiCli>(l, HostState::cli)?;
    cli::terminal_output::add_to_linker::<HostState, WasiCli>(l, HostState::cli)?;
    cli::terminal_stdin::add_to_linker::<HostState, WasiCli>(l, HostState::cli)?;
    cli::terminal_stdout::add_to_linker::<HostState, WasiCli>(l, HostState::cli)?;
    cli::terminal_stderr::add_to_linker::<HostState, WasiCli>(l, HostState::cli)?;
    Ok(())
}

/// `[a-z][a-z0-9_]*`, the module id grammar (extension-api §5.2).
pub fn is_module_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod id_tests {
    use super::is_module_id;

    #[test]
    fn module_ids() {
        assert!(is_module_id("events"));
        assert!(is_module_id("seo_2"));
        for bad in ["", "Events", "2fa", "../x", "a.b", "a/b", "a-b"] {
            assert!(!is_module_id(bad), "{bad}");
        }
    }
}
