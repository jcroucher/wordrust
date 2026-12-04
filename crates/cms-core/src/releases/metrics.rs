//! Health counters per live set, for the release monitor (E10-05): HTTP
//! requests and 5xx responses (a middleware), module invocations and traps (a
//! wrapper around the runtime).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;

use crate::error::ApiResult;
use crate::extension::{Interception, Invocation, Manifest, ModuleRuntime, Outcome, RuntimeFuture};
use crate::state::AppState;

#[derive(Debug)]
pub struct ReleaseMetrics {
    pub since: Instant,
    requests: AtomicU64,
    server_errors: AtomicU64,
    invocations: AtomicU64,
    traps: AtomicU64,
}

impl Default for ReleaseMetrics {
    fn default() -> Self {
        Self {
            since: Instant::now(),
            requests: AtomicU64::new(0),
            server_errors: AtomicU64::new(0),
            invocations: AtomicU64::new(0),
            traps: AtomicU64::new(0),
        }
    }
}

/// A point-in-time copy of [`ReleaseMetrics`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Snapshot {
    pub requests: u64,
    pub server_errors: u64,
    pub invocations: u64,
    pub traps: u64,
}

impl Snapshot {
    pub fn error_rate(&self) -> f64 {
        ratio(self.server_errors, self.requests)
    }

    pub fn trap_rate(&self) -> f64 {
        ratio(self.traps, self.invocations)
    }
}

fn ratio(n: u64, d: u64) -> f64 {
    if d == 0 { 0.0 } else { n as f64 / d as f64 }
}

impl ReleaseMetrics {
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            requests: self.requests.load(Ordering::Relaxed),
            server_errors: self.server_errors.load(Ordering::Relaxed),
            invocations: self.invocations.load(Ordering::Relaxed),
            traps: self.traps.load(Ordering::Relaxed),
        }
    }

    pub fn record_response(&self, status: u16) {
        self.requests.fetch_add(1, Ordering::Relaxed);
        if status >= 500 {
            self.server_errors.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn record_invocation(&self, outcome: &ApiResult<Outcome>) {
        self.invocations.fetch_add(1, Ordering::Relaxed);
        if matches!(outcome, Ok(Outcome::Trap { .. })) {
            self.traps.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Counts every response against the set that was live when it started.
pub async fn count_responses(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let metrics = state.extensions.load().metrics.clone();
    let res = next.run(req).await;
    metrics.record_response(res.status().as_u16());
    res
}

/// Wraps a runtime so every invocation is counted in `metrics`.
pub fn metered(
    runtime: Arc<dyn ModuleRuntime>,
    metrics: Arc<ReleaseMetrics>,
) -> Arc<dyn ModuleRuntime> {
    Arc::new(Metered {
        inner: runtime,
        metrics,
    })
}

struct Metered {
    inner: Arc<dyn ModuleRuntime>,
    metrics: Arc<ReleaseMetrics>,
}

impl ModuleRuntime for Metered {
    fn manifests(&self) -> Vec<Manifest> {
        self.inner.manifests()
    }

    fn invoke<'a>(
        &'a self,
        state: &'a AppState,
        invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Outcome>> {
        Box::pin(async move {
            // Lifecycle phases aren't traffic: the health monitor watches calls.
            let lifecycle = invocation.kind == crate::extension::InvocationKind::Lifecycle;
            let out = self.inner.invoke(state, invocation).await;
            if !lifecycle {
                self.metrics.record_invocation(&out);
            }
            out
        })
    }

    fn intercept<'a>(
        &'a self,
        state: &'a AppState,
        conn: &'a mut sqlx::PgConnection,
        invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Interception>> {
        Box::pin(async move {
            let out = self.inner.intercept(state, conn, invocation).await;
            // A trap or deadline is a host-side error here; count it like one.
            if let Err(e) = &out
                && !e.is_retryable()
            {
                self.metrics.record_invocation(&Ok(Outcome::Trap {
                    message: e.message.clone(),
                }));
            }
            out
        })
    }

    fn filter<'a>(
        &'a self,
        state: &'a AppState,
        invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Outcome>> {
        Box::pin(async move {
            let out = self.inner.filter(state, invocation).await;
            self.metrics.record_invocation(&out);
            out
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates() {
        let m = ReleaseMetrics::default();
        assert_eq!(m.snapshot().trap_rate(), 0.0);
        m.record_response(200);
        m.record_response(503);
        m.record_invocation(&Ok(Outcome::Ok(vec![])));
        m.record_invocation(&Ok(Outcome::Trap {
            message: "x".into(),
        }));
        m.record_invocation(&Ok(Outcome::GuestError {
            code: "c".into(),
            message: "m".into(),
        }));
        let s = m.snapshot();
        assert_eq!(s.error_rate(), 0.5);
        assert!((s.trap_rate() - 1.0 / 3.0).abs() < 1e-9);
    }
}
