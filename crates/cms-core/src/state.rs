//! Shared application state handed to every handler.

use std::collections::BTreeMap;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use arc_swap::{ArcSwap, ArcSwapOption};
use sqlx::PgPool;

use crate::auth::limiter::LoginLimiter;
use crate::config::Config;
use crate::extension::registry::{CoreContracts, Registry, RegistryError};
use crate::extension::{ModuleRuntime, NoModules};
use crate::public::{PlaceholderRenderer, Renderer};
use crate::releases::{ReleaseLoader, ReleaseMetrics, ReleaseRef};
use crate::types::TypeRegistry;

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

pub struct Inner {
    pub config: Config,
    pub pool: PgPool,
    pub login_limiter: LoginLimiter,
    /// Password-reset requests, registrations and emailed-token submissions:
    /// kept apart from `login_limiter` so a flood of cheap requests can't
    /// fill the login map and switch account lockout off (it fails closed).
    pub account_limiter: LoginLimiter,
    /// Request rates for `/mcp` (E13-14), and the limits for both.
    pub rate_limiter: crate::auth::rate::RateLimiter,
    /// `/oauth/token` request counts, per address: unauthenticated, so kept
    /// apart from `rate_limiter`.
    pub token_rate_limiter: crate::auth::rate::RateLimiter,
    /// Form submissions per address (`POST /forms/{slug}`).
    pub form_rate_limiter: crate::auth::rate::RateLimiter,
    /// Everything a release changes: modules, registry, object types and theme.
    /// Swapped as one unit by a release (ADR-009); a request that loaded it keeps
    /// its copy until it finishes.
    pub extensions: ArcSwap<Extensions>,
    /// The set that was live before the current release (N-1), kept loaded so a
    /// rollback is a pointer swap.
    pub(crate) previous: ArcSwapOption<Extensions>,
    /// The set the process booted with (no release): restored when the first
    /// release is rolled back.
    pub(crate) base: ArcSwapOption<Extensions>,
    pub(crate) release_loader: OnceLock<Arc<dyn ReleaseLoader>>,
    /// Serialises deploys and rollbacks within this process (the database
    /// advisory lock does it across processes).
    pub(crate) deploy_lock: tokio::sync::Mutex<()>,
    /// Set on preview and sandbox states: email is always captured (E09b-05).
    email_capture_only: AtomicBool,
    /// Permalink settings (E04-10): type id → public route pattern, laid over
    /// the live types by [`AppState::types`].
    permalinks: ArcSwap<BTreeMap<String, String>>,
    /// The live types with the permalinks applied, cached per (types, permalinks).
    patched_types: ArcSwapOption<PatchedTypes>,
    /// Page, fragment and query caches (E15); off until `Caches::enable`.
    pub cache: crate::cache::Caches,
    /// Lifecycle phases run by this process (E08-06).
    pub lifecycle_runs: crate::extension::lifecycle::Runs,
    /// The OAuth authorization server for MCP (E13 stage 2).
    pub oauth: Arc<dyn crate::oauth::AuthorizationServer>,
    /// Renderers for recent visual-editor drafts (E16a-03).
    pub editor: crate::editor::DraftCache,
}

struct PatchedTypes {
    base: Arc<TypeRegistry>,
    links: Arc<BTreeMap<String, String>>,
    types: Arc<TypeRegistry>,
}

/// The module runtime, its registry, the object types and the theme of one
/// release (or of the boot configuration when `release` is `None`).
pub struct Extensions {
    pub runtime: Arc<dyn ModuleRuntime>,
    pub registry: Arc<Registry>,
    pub types: Arc<TypeRegistry>,
    pub renderer: Arc<dyn Renderer>,
    /// The theme directory `renderer` was loaded from, when it isn't the
    /// configured one (a release's or preview's `theme/`): email template
    /// overrides are read from here too.
    pub theme_dir: Option<PathBuf>,
    pub release: Option<ReleaseRef>,
    /// Requests, 5xx responses, invocations and traps since this set went live
    /// (the health monitor's input, E10-05).
    pub metrics: Arc<ReleaseMetrics>,
}

impl AppState {
    pub fn new(config: Config, pool: PgPool, types: TypeRegistry) -> Self {
        Self::with_renderer(config, pool, types, Arc::new(PlaceholderRenderer))
    }

    pub fn with_renderer(
        config: Config,
        pool: PgPool,
        types: TypeRegistry,
        renderer: Arc<dyn Renderer>,
    ) -> Self {
        let oauth = Self::site_oauth(&config, &pool);
        Self::with_oauth(config, pool, types, renderer, oauth)
    }

    /// The site's authorization server: `oauth-as` on Postgres, with CIMD,
    /// DCR and the client policy from `[oauth]` (E13-11).
    pub fn site_oauth(
        config: &Config,
        pool: &PgPool,
    ) -> Arc<dyn crate::oauth::AuthorizationServer> {
        use crate::oauth::{cimd, embedded, policy};
        let options = embedded::Options {
            cimd: config.oauth.cimd.then(|| {
                Arc::new(cimd::EgressFetcher(config.egress.clone())) as Arc<dyn cimd::Fetcher>
            }),
            dcr: config.oauth.dcr,
            policy: policy::ClientPolicy::new(&config.oauth),
        };
        Arc::new(embedded::Embedded::with_options(
            embedded::Endpoints::for_site(
                &config.base_url,
                crate::mcp::tokens::Scope::ALL
                    .iter()
                    .map(|s| s.as_str().to_string())
                    .collect(),
            ),
            crate::oauth::store::PgStore::new(pool.clone()),
            options,
        ))
    }

    /// Like [`AppState::with_renderer`], with the authorization server given
    /// (tests use one with a fixture document fetcher).
    pub fn with_oauth(
        config: Config,
        pool: PgPool,
        types: TypeRegistry,
        renderer: Arc<dyn Renderer>,
        oauth: Arc<dyn crate::oauth::AuthorizationServer>,
    ) -> Self {
        let types = Arc::new(types);
        let registry = Registry::build(&CoreContracts::for_types(&types), &[]).unwrap_or_default();
        Self(Arc::new(Inner {
            config,
            pool,
            login_limiter: LoginLimiter::from_env(),
            account_limiter: LoginLimiter::accounts_from_env(),
            rate_limiter: crate::auth::rate::RateLimiter::from_env(),
            token_rate_limiter: crate::auth::rate::RateLimiter::from_env(),
            form_rate_limiter: crate::auth::rate::RateLimiter::from_env(),
            extensions: ArcSwap::from_pointee(Extensions {
                runtime: Arc::new(NoModules),
                registry: Arc::new(registry),
                types,
                renderer,
                theme_dir: None,
                release: None,
                metrics: Arc::default(),
            }),
            previous: ArcSwapOption::empty(),
            base: ArcSwapOption::empty(),
            release_loader: OnceLock::new(),
            deploy_lock: tokio::sync::Mutex::new(()),
            email_capture_only: AtomicBool::new(false),
            permalinks: ArcSwap::from_pointee(BTreeMap::new()),
            patched_types: ArcSwapOption::empty(),
            cache: crate::cache::Caches::new(crate::cache::CacheConfig::from_env()),
            lifecycle_runs: Default::default(),
            oauth,
            editor: Default::default(),
        }))
    }

    /// The live set (modules, registry, types, theme, release).
    pub fn active(&self) -> Arc<Extensions> {
        self.extensions.load_full()
    }

    /// The object types of the active release, with the permalink settings
    /// applied.
    pub fn types(&self) -> Arc<TypeRegistry> {
        let base = self.extensions.load().types.clone();
        let links = self.permalinks.load_full();
        if links.is_empty() {
            return base;
        }
        if let Some(p) = self.patched_types.load().as_ref()
            && Arc::ptr_eq(&p.base, &base)
            && Arc::ptr_eq(&p.links, &links)
        {
            return p.types.clone();
        }
        let types = Arc::new(base.with_routes(&links));
        self.patched_types.store(Some(Arc::new(PatchedTypes {
            base,
            links,
            types: types.clone(),
        })));
        types
    }

    /// The permalink overrides in effect (E04-10).
    pub fn permalinks(&self) -> Arc<BTreeMap<String, String>> {
        self.permalinks.load_full()
    }

    /// Replaces the permalink overrides (from the `permalinks` setting).
    pub fn set_permalinks(&self, links: BTreeMap<String, String>) {
        self.permalinks.store(Arc::new(links));
    }

    /// The theme of the active release.
    pub fn renderer(&self) -> Arc<dyn Renderer> {
        self.extensions.load().renderer.clone()
    }

    /// The loaded set of `release` (E10-09): the active set (N) or the one
    /// before it (N-1, kept loaded). `None` (no release) is the boot set.
    /// Returns `None` when that release isn't loaded in this process.
    pub fn loaded_set(&self, release: Option<&str>) -> Option<Arc<Extensions>> {
        let is =
            |set: &Extensions| set.release.as_ref().map(|r| r.id.to_string()).as_deref() == release;
        let active = self.active();
        if is(&active) {
            return Some(active);
        }
        self.previous.load_full().filter(|set| is(set))
    }

    /// The loaded set work created under `release` may run on (E10-09): the
    /// active set, or N-1 only while its release is still `superseded` in the
    /// database. A release that was rolled back (or failed) keeps its set
    /// loaded as `previous`, but its code must not run again, so that's
    /// `None` and callers fall back to the active release's rules.
    pub async fn runnable_set(
        &self,
        release: Option<&str>,
    ) -> sqlx::Result<Option<Arc<Extensions>>> {
        let Some(set) = self.loaded_set(release) else {
            return Ok(None);
        };
        let active = self.active();
        let id = |s: &Extensions| s.release.as_ref().map(|r| r.id);
        if id(&set) == id(&active) {
            return Ok(Some(set));
        }
        let Some(previous) = id(&set) else {
            // The boot set (no release) as N-1: nothing to roll back.
            return Ok(Some(set));
        };
        let status: Option<String> =
            sqlx::query_scalar("SELECT status FROM releases WHERE id = $1")
                .bind(previous)
                .fetch_optional(&self.pool)
                .await?;
        Ok((status.as_deref() == Some("superseded")).then_some(set))
    }

    /// The active release, if any.
    pub fn release(&self) -> Option<ReleaseRef> {
        self.extensions.load().release.clone()
    }

    /// The contracts core provides for the current content types.
    pub fn core_contracts(&self) -> CoreContracts {
        CoreContracts::for_types(&self.types())
    }

    /// The module runtime of the active release.
    pub fn runtime(&self) -> Arc<dyn ModuleRuntime> {
        self.extensions.load().runtime.clone()
    }

    /// The registry of the active release.
    pub fn registry(&self) -> Arc<Registry> {
        self.extensions.load().registry.clone()
    }

    /// Makes this state capture all email, whatever transport is configured or
    /// selected: for change-request previews, sandbox runs and agent-driven
    /// test sites, which must never reach real recipients (E09b-05). One-way.
    pub fn force_email_capture(&self) {
        self.email_capture_only.store(true, Ordering::SeqCst);
    }

    /// Whether [`AppState::force_email_capture`] was called.
    pub fn email_capture_only(&self) -> bool {
        self.email_capture_only.load(Ordering::SeqCst)
    }

    /// Installs how releases are loaded (modules and theme). Set once at startup
    /// by the binary; without it, releases can't be deployed.
    pub fn set_release_loader(&self, loader: Arc<dyn ReleaseLoader>) {
        let _ = self.release_loader.set(loader);
    }

    pub fn release_loader(&self) -> Option<Arc<dyn ReleaseLoader>> {
        self.release_loader.get().cloned()
    }

    /// Builds the registry from `runtime`'s manifests and, if it's valid, makes
    /// both live atomically, keeping the current types and theme. In-flight
    /// invocations keep the runtime they started with. Used for the boot
    /// configuration's local modules (`CMS_MODULES_DIR`) and in tests; releases
    /// go through the deployer.
    pub fn install_runtime(
        &self,
        runtime: Arc<dyn ModuleRuntime>,
    ) -> Result<Arc<Registry>, Vec<RegistryError>> {
        let current = self.active();
        let registry = Arc::new(Registry::build(
            &CoreContracts::for_types(&current.types),
            &runtime.manifests(),
        )?);
        self.extensions.store(Arc::new(Extensions {
            runtime: crate::releases::metered(runtime, current.metrics.clone()),
            registry: registry.clone(),
            types: current.types.clone(),
            renderer: current.renderer.clone(),
            theme_dir: current.theme_dir.clone(),
            release: current.release.clone(),
            metrics: current.metrics.clone(),
        }));
        Ok(registry)
    }

    /// Records that the current theme was loaded from `dir` (a preview's
    /// bundle), so email templates come from the same place.
    pub fn set_theme_dir(&self, dir: PathBuf) {
        let current = self.active();
        self.extensions.store(Arc::new(Extensions {
            runtime: current.runtime.clone(),
            registry: current.registry.clone(),
            types: current.types.clone(),
            renderer: current.renderer.clone(),
            theme_dir: Some(dir),
            release: current.release.clone(),
            metrics: current.metrics.clone(),
        }));
    }

    /// Makes `next` live. The set it replaces is kept as `previous` (N-1), and
    /// the boot set is remembered the first time a release replaces it.
    pub(crate) fn swap_extensions(&self, next: Arc<Extensions>) -> Arc<Extensions> {
        let old = self.extensions.swap(next);
        if old.release.is_none() && self.base.load().is_none() {
            self.base.store(Some(old.clone()));
        }
        self.previous.store(Some(old.clone()));
        old
    }

    /// Undoes a [`swap_extensions`](Self::swap_extensions) that never went
    /// public (a failed module install): `old` is live again and `previous`
    /// is what it was before.
    pub(crate) fn unswap_extensions(
        &self,
        old: Arc<Extensions>,
        previous: Option<Arc<Extensions>>,
    ) {
        self.extensions.store(old);
        self.previous.store(previous);
    }
}

impl Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}
