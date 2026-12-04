//! The post-activation health monitor and auto-rollback (E10-05).
//!
//! For [`MonitorConfig::window`] after a release goes live, its 5xx rate and
//! module trap rate are compared with the previous set's. A rate above
//! `factor ×` the baseline *and* above `max_rate` (both, so a quiet baseline of
//! zero doesn't make one error fatal), over at least `min_samples`, rolls the
//! code pointer back. Data written meanwhile stays.

use std::time::Duration;

use uuid::Uuid;

use super::Snapshot;
use crate::state::AppState;

#[derive(Debug, Clone)]
pub struct MonitorConfig {
    /// How long to watch (PLAN §10.1: 10 minutes).
    pub window: Duration,
    /// How often to look.
    pub interval: Duration,
    /// Requests (or invocations) needed before a rate counts.
    pub min_samples: u64,
    /// The absolute rate above which a regression counts (1%).
    pub max_rate: f64,
    /// How many times the baseline rate counts as a regression (2×).
    pub factor: f64,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            window: Duration::from_secs(600),
            interval: Duration::from_secs(5),
            min_samples: 20,
            max_rate: 0.01,
            factor: 2.0,
        }
    }
}

impl MonitorConfig {
    /// Defaults, overridden by `CMS_RELEASE_WATCH_SECS`, `CMS_RELEASE_CHECK_SECS`
    /// and `CMS_RELEASE_MIN_SAMPLES`.
    pub fn from_env() -> Self {
        let mut c = Self::default();
        let num = |k: &str| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
        };
        if let Some(s) = num("CMS_RELEASE_WATCH_SECS") {
            c.window = Duration::from_secs(s);
        }
        if let Some(s) = num("CMS_RELEASE_CHECK_SECS") {
            c.interval = Duration::from_secs(s.max(1));
        }
        if let Some(n) = num("CMS_RELEASE_MIN_SAMPLES") {
            c.min_samples = n;
        }
        c
    }
}

/// Why `now` is a regression against `baseline`, if it is.
pub fn verdict(now: &Snapshot, baseline: &Snapshot, c: &MonitorConfig) -> Option<String> {
    let bad = |rate: f64, base: f64| rate > c.max_rate && rate > base * c.factor;
    if now.invocations >= c.min_samples && bad(now.trap_rate(), baseline.trap_rate()) {
        return Some(format!(
            "module trap rate {:.1}% over {} calls (previous release {:.1}%)",
            now.trap_rate() * 100.0,
            now.invocations,
            baseline.trap_rate() * 100.0
        ));
    }
    if now.requests >= c.min_samples && bad(now.error_rate(), baseline.error_rate()) {
        return Some(format!(
            "server error rate {:.1}% over {} requests (previous release {:.1}%)",
            now.error_rate() * 100.0,
            now.requests,
            baseline.error_rate() * 100.0
        ));
    }
    None
}

/// Watches release `id` in the background until the window ends, the release
/// stops being live, or it regresses (then rolls it back).
pub fn spawn(state: AppState, id: Uuid, baseline: Snapshot, config: MonitorConfig) {
    if config.window.is_zero() {
        return;
    }
    tokio::spawn(async move {
        let started = tokio::time::Instant::now();
        while started.elapsed() < config.window {
            tokio::time::sleep(config.interval).await;
            let live = state.active();
            if live.release.as_ref().map(|r| r.id) != Some(id) {
                return;
            }
            let now = live.metrics.snapshot();
            if let Some(reason) = verdict(&now, &baseline, &config) {
                let reason = format!("Automatic rollback: {reason}.");
                if let Err(e) = super::rollback(&state, id, &reason, None).await {
                    tracing::error!(release = %id, error = %e, "automatic rollback failed");
                }
                return;
            }
        }
        tracing::info!(release = %id, "release passed its health window");
        if let Err(e) = crate::agent::release_watched(&state.pool, id).await {
            tracing::warn!(release = %id, error = %e.message, "recording the health window failed");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(requests: u64, server_errors: u64, invocations: u64, traps: u64) -> Snapshot {
        Snapshot {
            requests,
            server_errors,
            invocations,
            traps,
        }
    }

    #[test]
    fn verdicts() {
        let c = MonitorConfig::default();
        let calm = Snapshot::default();
        assert!(verdict(&snap(100, 0, 100, 0), &calm, &c).is_none());
        // Too few samples.
        assert!(verdict(&snap(5, 5, 5, 5), &calm, &c).is_none());
        // Traps on every call.
        let v = verdict(&snap(0, 0, 50, 50), &calm, &c).unwrap();
        assert!(v.contains("trap rate 100.0%"), "{v}");
        // 5xx above 1% and above 2× a 0% baseline.
        assert!(
            verdict(&snap(100, 5, 0, 0), &calm, &c)
                .unwrap()
                .contains("server error")
        );
        // Same rate as before: not a regression.
        assert!(verdict(&snap(100, 5, 0, 0), &snap(100, 5, 0, 0), &c).is_none());
        // Under 1%: not a regression even against a zero baseline.
        assert!(verdict(&snap(1000, 5, 0, 0), &calm, &c).is_none());
    }
}
