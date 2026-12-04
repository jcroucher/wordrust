//! Caching tiers (docs/performance.md §3, E15-03..06): the anonymous
//! full-page cache, the per-section fragment cache, and the declared-query
//! result cache, all invalidated by tags.
//!
//! - [`tags`]: the generation counter that decides validity, and the
//!   task-local collector reads use to say what they read ([`tag`]).
//! - [`listener`]: `LISTEN cms_cache:<schema>`. Database triggers (migration
//!   0014) send a tag for every write that can change a public page, so the
//!   REST API, MCP, modules, the importer and the scheduler all invalidate
//!   without remembering to. A lost connection invalidates everything and
//!   bypasses the caches until it is back.
//! - [`page`]: the full-page cache in front of the public handler, and the
//!   write barrier that makes a node's own writes visible to its next read.
//!
//! The caches are off until [`Caches::enable`] (called by `cms serve`), so
//! tests and one-off commands never see them unless they ask.

pub mod listener;
pub mod page;
pub mod tags;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use arc_swap::ArcSwapOption;
use moka::sync::Cache;

pub use tags::{
    Collected, Invalidator, Viewer, as_viewer, collect, no_store, snapshot, tag, tags, viewer,
};

use crate::state::{AppState, Extensions};

/// Settings from the environment (docs/performance.md §3, "Configuration").
#[derive(Debug, Clone)]
pub struct CacheConfig {
    /// `CMS_PAGE_CACHE` (default on).
    pub page: bool,
    /// `CMS_PAGE_CACHE_MB` (default 32).
    pub page_mb: u64,
    /// `CMS_PAGE_CACHE_TTL`: seconds a page is fresh (default 300).
    pub page_ttl: Duration,
    /// `CMS_PAGE_CACHE_SWR`: seconds after that a page is served while it is
    /// re-rendered in the background (default 60).
    pub page_swr: Duration,
    /// `CMS_PAGE_CACHE_MAX_AGE`: `max-age` sent to browsers and CDNs (default
    /// 0: they revalidate with the ETag; there is no CDN purge yet).
    pub page_max_age: u64,
    /// `CMS_FRAGMENT_CACHE` (default on) and `CMS_FRAGMENT_CACHE_MB` (default 16).
    pub fragment: bool,
    pub fragment_mb: u64,
    /// `CMS_FRAGMENT_CACHE_PER_USER`: most `per-user` fragments kept (default 2,000,
    /// at most 4 KiB each counted).
    pub fragment_per_user: u64,
    /// `CMS_QUERY_CACHE` (default on) and `CMS_QUERY_CACHE_MB` (default 16).
    ///
    /// The defaults keep every tier together under ~80 MB, so the process
    /// stays inside P6's 200 MB with the theme's 64 MB rich-text cache.
    pub query: bool,
    pub query_mb: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            page: true,
            page_mb: 32,
            page_ttl: Duration::from_secs(300),
            page_swr: Duration::from_secs(60),
            page_max_age: 0,
            fragment: true,
            fragment_mb: 16,
            fragment_per_user: 2_000,
            query: true,
            query_mb: 16,
        }
    }
}

impl CacheConfig {
    pub fn from_env() -> Self {
        let d = Self::default();
        let flag = |k: &str, def: bool| {
            std::env::var(k).map_or(def, |v| {
                !matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "0" | "off" | "false" | "no"
                )
            })
        };
        let num = |k: &str, def: u64| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(def)
        };
        Self {
            page: flag("CMS_PAGE_CACHE", d.page),
            page_mb: num("CMS_PAGE_CACHE_MB", d.page_mb),
            page_ttl: Duration::from_secs(num("CMS_PAGE_CACHE_TTL", d.page_ttl.as_secs())),
            page_swr: Duration::from_secs(num("CMS_PAGE_CACHE_SWR", d.page_swr.as_secs())),
            page_max_age: num("CMS_PAGE_CACHE_MAX_AGE", d.page_max_age),
            fragment: flag("CMS_FRAGMENT_CACHE", d.fragment),
            fragment_mb: num("CMS_FRAGMENT_CACHE_MB", d.fragment_mb),
            fragment_per_user: num("CMS_FRAGMENT_CACHE_PER_USER", d.fragment_per_user),
            query: flag("CMS_QUERY_CACHE", d.query),
            query_mb: num("CMS_QUERY_CACHE_MB", d.query_mb),
        }
    }
}

/// A cached value with what it was built from.
pub struct Entry<V> {
    pub value: V,
    pub tags: Box<[String]>,
    /// [`Invalidator::begin`] when the computation started.
    pub start: u64,
    pub created: Instant,
    /// Set while a background refresh runs (stale-while-revalidate).
    pub refreshing: AtomicBool,
}

/// A size-bounded cache whose entries are checked against the invalidator.
pub struct TaggedCache<V> {
    cache: Cache<String, Arc<Entry<V>>>,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl<V: Send + Sync + 'static> TaggedCache<V> {
    fn new(capacity_bytes: u64, weigh: fn(&V) -> usize) -> Self {
        Self {
            cache: Cache::builder()
                .max_capacity(capacity_bytes)
                .weigher(move |k: &String, e: &Arc<Entry<V>>| {
                    let tags: usize = e.tags.iter().map(|t| t.len() + 24).sum();
                    u32::try_from(k.len() + weigh(&e.value) + tags + 64).unwrap_or(u32::MAX)
                })
                .build(),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    /// The entry for `key` if it is still valid. Invalid entries are dropped.
    pub fn get(&self, inv: &Invalidator, key: &str) -> Option<Arc<Entry<V>>> {
        let found = self.cache.get(key).filter(|e| {
            let ok = inv.is_valid(e.start, e.tags.iter().map(String::as_str));
            if !ok {
                self.cache.invalidate(key);
            }
            ok
        });
        if found.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        } else {
            self.misses.fetch_add(1, Ordering::Relaxed);
        }
        found
    }

    /// Stores `value` computed from generation `start`. A value that is already
    /// stale (an invalidation arrived while it was computed) isn't stored.
    pub fn insert(
        &self,
        inv: &Invalidator,
        key: String,
        value: V,
        start: u64,
        collected: &Collected,
    ) {
        if collected.no_store || !inv.is_valid(start, collected.tags.iter().map(String::as_str)) {
            return;
        }
        self.cache.insert(
            key,
            Arc::new(Entry {
                value,
                tags: collected.tags.iter().cloned().collect(),
                start,
                created: Instant::now(),
                refreshing: AtomicBool::new(false),
            }),
        );
    }

    pub fn clear(&self) {
        self.cache.invalidate_all();
    }

    /// (hits, misses) so far.
    pub fn stats(&self) -> (u64, u64) {
        (
            self.hits.load(Ordering::Relaxed),
            self.misses.load(Ordering::Relaxed),
        )
    }

    pub fn entry_count(&self) -> u64 {
        self.cache.run_pending_tasks();
        self.cache.entry_count()
    }
}

/// All cache tiers of one site (one [`AppState`]).
pub struct Caches {
    pub config: CacheConfig,
    pub inv: Invalidator,
    pub pages: TaggedCache<Arc<page::CachedPage>>,
    /// Declared query results (E15-06), as JSON.
    pub queries: TaggedCache<Arc<serde_json::Value>>,
    /// Rendered sections (E15-05).
    pub fragments: TaggedCache<Arc<str>>,
    /// `per-user` fragments, bounded separately so one tier can't starve the other.
    pub user_fragments: TaggedCache<Arc<str>>,
    enabled: AtomicBool,
    /// The `LISTEN` connection is up: without it, invalidations could be missed.
    pub(crate) listening: AtomicBool,
    /// The extensions (release, theme) the cached values were built with.
    seen: ArcSwapOption<Extensions>,
    /// Unix millis of the next scheduled item going public (0 = none known).
    pub(crate) next_due: AtomicI64,
    pub(crate) waiters: listener::Waiters,
}

impl Caches {
    pub fn new(config: CacheConfig) -> Self {
        let mb = |n: u64| n.saturating_mul(1024 * 1024);
        Self {
            pages: TaggedCache::new(mb(config.page_mb), |p: &Arc<page::CachedPage>| {
                p.body.len() + p.headers.len() * 64
            }),
            queries: TaggedCache::new(mb(config.query_mb), |v: &Arc<serde_json::Value>| {
                // A rough size: serialising to measure would cost more than it saves.
                json_weight(v)
            }),
            fragments: TaggedCache::new(mb(config.fragment_mb), |s: &Arc<str>| s.len()),
            user_fragments: TaggedCache::new(
                config.fragment_per_user.saturating_mul(4096),
                |s: &Arc<str>| s.len().max(4096),
            ),
            config,
            inv: Invalidator::default(),
            enabled: AtomicBool::new(false),
            listening: AtomicBool::new(false),
            seen: ArcSwapOption::empty(),
            next_due: AtomicI64::new(0),
            waiters: listener::Waiters::default(),
        }
    }

    /// Turns the caches on and starts the invalidation listener. Needs a Tokio
    /// runtime. Safe to call more than once.
    pub fn enable(state: &AppState) {
        if state.cache.enabled.swap(true, Ordering::SeqCst) {
            return;
        }
        listener::spawn(state.clone());
    }

    /// Whether caching is on and invalidations are being received.
    pub fn active(&self) -> bool {
        self.enabled.load(Ordering::SeqCst) && self.listening.load(Ordering::SeqCst)
    }

    pub fn page_active(&self) -> bool {
        self.config.page && self.active()
    }

    pub fn fragment_active(&self) -> bool {
        self.config.fragment && self.active()
    }

    pub fn query_active(&self) -> bool {
        self.config.query && self.active()
    }

    /// Drops every cached value (also on release swap, theme switch, domain
    /// change and a lost `LISTEN` connection).
    pub fn invalidate_all(&self) {
        self.inv.invalidate_all();
        self.pages.clear();
        self.queries.clear();
        self.fragments.clear();
        self.user_fragments.clear();
    }

    /// Invalidates everything when the live extensions (release, theme,
    /// modules) changed since the last request: the pointer comparison holds
    /// the old set, so a new one can't reuse its address.
    pub fn check_release(&self, state: &AppState) {
        let live = state.active();
        let seen = self.seen.load();
        if seen.as_ref().is_some_and(|s| Arc::ptr_eq(s, &live)) {
            return;
        }
        if seen.is_some() {
            tracing::info!("extensions changed: dropping cached pages");
            self.invalidate_all();
        }
        self.seen.store(Some(live));
    }

    /// Before a cached value is served: if a scheduled item went public since
    /// it was built, the lists it may be on are stale.
    pub fn check_due(&self) {
        let due = self.next_due.load(Ordering::SeqCst);
        if due > 0 && chrono::Utc::now().timestamp_millis() >= due {
            // Only one caller wins the swap; the listener recomputes the next one.
            if self
                .next_due
                .compare_exchange(due, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                tracing::debug!("a scheduled item went public: invalidating lists");
                self.inv.invalidate_all();
                listener::due_passed(self);
            }
        }
    }
}

/// An estimate of a JSON value's heap size.
fn json_weight(v: &serde_json::Value) -> usize {
    use serde_json::Value;
    match v {
        Value::String(s) => s.len() + 24,
        Value::Array(a) => 24 + a.iter().map(json_weight).sum::<usize>(),
        Value::Object(o) => {
            48 + o
                .iter()
                .map(|(k, v)| k.len() + 24 + json_weight(v))
                .sum::<usize>()
        }
        _ => 16,
    }
}

/// A small value every page reads (site settings, route lookups, term names),
/// kept in the query tier under `key` (E15-08). `compute` runs inside
/// [`collect`], so the entry lives until something it tagged, or everything
/// (`*`: settings, release and domain writes), is invalidated; a hit passes the
/// stored tags on to the enclosing collection. `null` results aren't kept, so a
/// stream of unknown paths can't fill the tier. Without an active cache it is
/// just `compute`.
pub async fn memo<F, Fut>(
    state: &AppState,
    key: &str,
    compute: F,
) -> crate::error::ApiResult<serde_json::Value>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = crate::error::ApiResult<serde_json::Value>>,
{
    let caches = &state.cache;
    if !caches.query_active() {
        return compute().await;
    }
    if let Some(hit) = caches.queries.get(&caches.inv, key) {
        tags(hit.tags.iter().cloned());
        return Ok((*hit.value).clone());
    }
    let start = caches.inv.begin();
    let (value, collected) = collect(compute()).await;
    let value = value?;
    if !value.is_null() {
        caches.queries.insert(
            &caches.inv,
            key.to_string(),
            Arc::new(value.clone()),
            start,
            &collected,
        );
    }
    Ok(value)
}

/// Invalidates everything in this process's caches; other nodes follow a
/// `settings`, `releases` or `domain_changes` write. For callers that change
/// what pages look like without a database write (none today).
pub fn invalidate_all(state: &AppState) {
    state.cache.invalidate_all();
}
