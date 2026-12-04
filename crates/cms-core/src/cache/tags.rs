//! Tags: what a cached value was built from, and the generation counter that
//! decides whether it is still valid.
//!
//! Every invalidation bumps a global generation and records it against the tag.
//! A cached value remembers the generation current when its computation
//! *started* and the tags it read; it is valid only while none of those tags
//! (nor "everything") was invalidated since. Taking the generation before the
//! first read closes the race where a render reads old rows, a write commits
//! and its NOTIFY is handled, and the render then stores the old result: that
//! result is born stale and is never served.

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// Tags kept before the table is reset with a full invalidation.
const MAX_TRACKED_TAGS: usize = 200_000;

/// The tag that invalidates everything.
pub const ALL: &str = "*";

#[derive(Default)]
pub struct Invalidator {
    generation: AtomicU64,
    /// Generation of the last "everything" invalidation.
    all_at: AtomicU64,
    /// Tag → generation of its last invalidation.
    tags: RwLock<HashMap<String, u64>>,
    /// Invalidations so far (metrics, tests).
    count: AtomicU64,
}

impl Invalidator {
    /// The generation to record before computing a value.
    pub fn begin(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Whether a value computed from `start` reading `tags` is still valid.
    pub fn is_valid<'a>(&self, start: u64, tags: impl IntoIterator<Item = &'a str>) -> bool {
        if self.all_at.load(Ordering::SeqCst) > start {
            return false;
        }
        let map = self.tags.read().unwrap_or_else(|e| e.into_inner());
        tags.into_iter()
            .all(|t| map.get(t).is_none_or(|at| *at <= start))
    }

    /// Invalidates one tag (`*` invalidates everything).
    pub fn invalidate(&self, tag: &str) {
        self.count.fetch_add(1, Ordering::Relaxed);
        let at = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if tag == ALL {
            self.all_at.store(at, Ordering::SeqCst);
            return;
        }
        let mut map = self.tags.write().unwrap_or_else(|e| e.into_inner());
        if map.len() >= MAX_TRACKED_TAGS {
            // Forgetting tags would revalidate old values; drop everything instead.
            map.clear();
            self.all_at.store(at, Ordering::SeqCst);
        }
        map.insert(tag.to_string(), at);
    }

    pub fn invalidate_all(&self) {
        self.invalidate(ALL);
    }

    /// Invalidations handled so far.
    pub fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }
}

/// What a computation read, and whether its result may be cached at all.
#[derive(Debug, Default, Clone)]
pub struct Collected {
    pub tags: BTreeSet<String>,
    /// Set by code that produced something that must never be cached (search
    /// results with user input, anything personal).
    pub no_store: bool,
}

#[derive(Default)]
struct Collector(Mutex<Collected>);

/// Who the current request is for (fragment cache scopes, E15-05).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Viewer {
    #[default]
    Anonymous,
    User {
        id: uuid::Uuid,
        role: crate::auth::Role,
    },
}

tokio::task_local! {
    static COLLECTOR: Arc<Collector>;
    static VIEWER: Viewer;
}

/// Records that the current computation read `tag`. Outside [`collect`] it
/// does nothing, so reads can tag unconditionally.
pub fn tag(tag: impl Into<String>) {
    let _ = COLLECTOR.try_with(|c| {
        c.0.lock()
            .unwrap_or_else(|e| e.into_inner())
            .tags
            .insert(tag.into());
    });
}

/// Records several tags.
pub fn tags<I, S>(tags: I)
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let _ = COLLECTOR.try_with(|c| {
        let mut c = c.0.lock().unwrap_or_else(|e| e.into_inner());
        c.tags.extend(tags.into_iter().map(Into::into));
    });
}

/// Marks the current computation's result as uncacheable.
pub fn no_store() {
    let _ = COLLECTOR.try_with(|c| {
        c.0.lock().unwrap_or_else(|e| e.into_inner()).no_store = true;
    });
}

/// The tags collected so far by the enclosing [`collect`], if any (a
/// renderer uses it for what the request read before it was called).
pub fn snapshot() -> Option<Collected> {
    COLLECTOR
        .try_with(|c| c.0.lock().unwrap_or_else(|e| e.into_inner()).clone())
        .ok()
}

/// Runs `f` collecting the tags it reads. They are also passed on to an
/// enclosing [`collect`], so a page sees the tags of the queries it ran.
pub async fn collect<F: Future>(f: F) -> (F::Output, Collected) {
    let collector = Arc::new(Collector::default());
    let out = COLLECTOR.scope(collector.clone(), f).await;
    let collected = std::mem::take(&mut *collector.0.lock().unwrap_or_else(|e| e.into_inner()));
    if collected.no_store {
        no_store();
    }
    tags(collected.tags.iter().cloned());
    (out, collected)
}

/// Runs `f` on behalf of `viewer`.
pub async fn as_viewer<F: Future>(viewer: Viewer, f: F) -> F::Output {
    VIEWER.scope(viewer, f).await
}

/// The viewer of the current request (anonymous outside [`as_viewer`]).
pub fn viewer() -> Viewer {
    VIEWER.try_with(|v| *v).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalidation_after_start_makes_values_stale() {
        let inv = Invalidator::default();
        let before = inv.begin();
        inv.invalidate("type:a");
        let after = inv.begin();
        assert!(!inv.is_valid(before, ["type:a"]));
        assert!(inv.is_valid(before, ["type:b"]));
        assert!(inv.is_valid(after, ["type:a"]));
        inv.invalidate_all();
        assert!(!inv.is_valid(after, ["type:b"]));
        assert!(inv.is_valid(inv.begin(), ["type:a", "type:b"]));
    }

    #[tokio::test]
    async fn nested_collection_propagates() {
        let ((), outer) = collect(async {
            tag("a");
            let ((), inner) = collect(async {
                tag("b");
                no_store();
            })
            .await;
            assert_eq!(inner.tags.len(), 1);
        })
        .await;
        assert!(outer.tags.contains("a") && outer.tags.contains("b"));
        assert!(outer.no_store);
        // Outside a collection, tagging is a no-op.
        tag("c");
    }
}
