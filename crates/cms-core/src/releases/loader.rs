//! Loading a verified release directory into a live set.
//!
//! Core loads the object types itself; modules (Wasmtime) and the theme
//! (minijinja) come from crates that depend on core, so the binary installs a
//! [`ReleaseLoader`] that builds them (`cms-deploy`'s `SiteLoader`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;

use crate::config::Config;
use crate::extension::{ModuleRuntime, RuntimeFuture};
use crate::public::Renderer;
use crate::state::AppState;
use crate::types::TypeRegistry;

/// What a loader builds from a release directory.
pub struct LoadedRelease {
    /// The release's modules (`modules/<id>/`), compiled and linked.
    pub runtime: Arc<dyn ModuleRuntime>,
    /// The release's theme (`theme/`), or `None` to keep the boot theme.
    pub renderer: Option<Arc<dyn Renderer>>,
}

pub trait ReleaseLoader: Send + Sync + 'static {
    /// Compiles the modules and loads the theme of the verified release in
    /// `dir`. `release_id` tags invocations and jobs. May block for a few
    /// seconds (compilation); implementations run that off the async runtime.
    fn load<'a>(
        &'a self,
        state: &'a AppState,
        dir: &'a Path,
        release_id: &'a str,
    ) -> RuntimeFuture<'a, anyhow::Result<LoadedRelease>>;
}

/// The object types of a release: core's schemas, the release's site schemas
/// (`schemas/`) and each module's (`modules/<id>/schemas/`), loaded as one set.
pub fn release_types(config: &Config, dir: &Path) -> anyhow::Result<TypeRegistry> {
    let mut dirs: Vec<PathBuf> = vec![config.schemas_dir.clone()];
    let site = dir.join("schemas");
    if site.is_dir() {
        dirs.push(site);
    }
    let modules = dir.join("modules");
    if modules.is_dir() {
        let mut found: Vec<PathBuf> = std::fs::read_dir(&modules)
            .with_context(|| format!("reading {}", modules.display()))?
            .flatten()
            .map(|e| e.path().join("schemas"))
            .filter(|p| p.is_dir())
            .collect();
        found.sort();
        dirs.extend(found);
    }
    let dirs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
    TypeRegistry::load_dirs(&dirs)
}
