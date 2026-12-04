//! The release loader the `cms` binary installs (E10-03): a release's modules
//! through `cms-host`, its theme through `cms-theme`.

use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use cms_core::AppState;
use cms_core::extension::{ModuleRuntime, NoModules, RuntimeFuture};
use cms_core::public::Renderer;
use cms_core::releases::{LoadedRelease, ReleaseLoader};
use cms_host::{CwasmCache, WasmRuntime};
use cms_theme::ThemeRenderer;

/// Loads `modules/` (compiled, or from the `.cwasm` cache) and `theme/` of a
/// verified release directory.
#[derive(Debug, Default, Clone, Copy)]
pub struct SiteLoader;

impl ReleaseLoader for SiteLoader {
    fn load<'a>(
        &'a self,
        state: &'a AppState,
        dir: &'a Path,
        release_id: &'a str,
    ) -> RuntimeFuture<'a, anyhow::Result<LoadedRelease>> {
        let root = state.config.data_root();
        let dir = dir.to_path_buf();
        let release_id = release_id.to_string();
        Box::pin(async move {
            // Compiling takes up to seconds: keep it off the async workers.
            tokio::task::spawn_blocking(move || {
                let modules = dir.join("modules");
                let runtime: Arc<dyn ModuleRuntime> = if modules.is_dir() {
                    let cache =
                        CwasmCache::in_data_root(&root).context("opening the .cwasm cache")?;
                    Arc::new(WasmRuntime::load_dir(&modules, Some(&cache), release_id)?)
                } else {
                    Arc::new(NoModules)
                };
                let theme = dir.join("theme");
                let renderer: Option<Arc<dyn Renderer>> = if theme.join("theme.toml").is_file() {
                    Some(Arc::new(
                        ThemeRenderer::load(&theme).context("loading the release's theme")?,
                    ))
                } else {
                    None
                };
                anyhow::Ok(LoadedRelease { runtime, renderer })
            })
            .await
            .context("the loader task panicked")?
        })
    }
}
