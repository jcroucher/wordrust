//! Request rate limits for MCP and the OAuth token endpoint (E13-14).
//!
//! Fixed one-minute windows, in memory, like [`super::limiter`]: single
//! process only [I] (a shared store for several nodes is post-MVP). Every
//! request counts, not just failures. A refused request is told exactly when
//! its window ends, for `Retry-After`.
//!
//! Limits per minute, each `0` to turn it off:
//!
//! - `CMS_MCP_TOKEN_RATE` (default 300): `/mcp` requests per PAT, or per OAuth
//!   grant (client and user).
//! - `CMS_MCP_CLIENT_RATE` (default 1200): `/mcp` requests per OAuth client,
//!   across all its users, so one app can't take the whole site.
//! - `CMS_OAUTH_TOKEN_RATE` (default 60): `/oauth/token` requests per address
//!   (an IPv6 address by its /56). Keyed on the address alone: a public
//!   `client_id` is no secret, so a per-client limit would let anyone use up
//!   claude.ai's, and client-chosen text in the key would let one caller mint
//!   keys without end.
//!
//! The two kinds of key live in separate limiters, so unauthenticated
//! `/oauth/token` requests can't crowd out the `/mcp` counts (whose keys only
//! authenticated tokens create). A full limiter makes room by evicting, in
//! amortized O(1): the oldest window still under its limit first, and a
//! saturated one only when every live key is at its limit. So a flood of
//! fresh keys can't reset a key that hit its limit, and a limiter full of
//! saturated keys still admits new ones rather than locking every client out
//! (refusing would turn filling it into a site-wide denial of service). It
//! never lets a request through untracked. Filling it takes [`MAX_KEYS`]
//! live keys, which for `/oauth/token` means that many IPv4 addresses or IPv6
//! /56s within a minute.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const WINDOW: Duration = Duration::from_secs(60);
pub const DEFAULT_MCP_TOKEN: u32 = 300;
pub const DEFAULT_MCP_CLIENT: u32 = 1200;
pub const DEFAULT_OAUTH_TOKEN: u32 = 60;
/// Upper bound on tracked keys per limiter. When full, expired keys go first.
const MAX_KEYS: usize = 100_000;

/// The configured limits, per [`WINDOW`]; `None` is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimits {
    pub mcp_token: Option<u32>,
    pub mcp_client: Option<u32>,
    pub oauth_token: Option<u32>,
}

impl Default for RateLimits {
    fn default() -> Self {
        RateLimits {
            mcp_token: Some(DEFAULT_MCP_TOKEN),
            mcp_client: Some(DEFAULT_MCP_CLIENT),
            oauth_token: Some(DEFAULT_OAUTH_TOKEN),
        }
    }
}

fn env_limit(name: &str, default: u32) -> Option<u32> {
    let n = std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default);
    (n > 0).then_some(n)
}

impl RateLimits {
    pub fn from_env() -> Self {
        RateLimits {
            mcp_token: env_limit("CMS_MCP_TOKEN_RATE", DEFAULT_MCP_TOKEN),
            mcp_client: env_limit("CMS_MCP_CLIENT_RATE", DEFAULT_MCP_CLIENT),
            oauth_token: env_limit("CMS_OAUTH_TOKEN_RATE", DEFAULT_OAUTH_TOKEN),
        }
    }
}

#[derive(Debug)]
pub struct RateLimiter {
    limits: Mutex<RateLimits>,
    windows: Mutex<Windows>,
    capacity: usize,
}

#[derive(Debug, Default)]
struct Windows {
    /// Per key: requests in the window, when the window started, and the
    /// limit it was last checked against.
    counts: HashMap<String, (u32, Instant, u32)>,
    /// Every window start, oldest first. An entry whose key has since
    /// started a newer window is stale and skipped when it reaches the front.
    order: VecDeque<(String, Instant)>,
    /// Windows eviction found at their limit, moved here from `order` (each
    /// at most once), so they go last.
    saturated: VecDeque<(String, Instant)>,
}

impl Windows {
    fn is_current(&self, key: &str, since: Instant) -> bool {
        self.counts.get(key).is_some_and(|(_, s, _)| *s == since)
    }

    /// Removes one key to make room: the oldest window under its limit, or
    /// failing that the oldest saturated one. Returns false when there's
    /// nothing left to remove.
    fn evict_one(&mut self) -> bool {
        while let Some((key, since)) = self.order.pop_front() {
            if !self.is_current(&key, since) {
                continue;
            }
            let (n, _, max) = self.counts[&key];
            if n >= max {
                self.saturated.push_back((key, since));
            } else {
                self.counts.remove(&key);
                return true;
            }
        }
        while let Some((key, since)) = self.saturated.pop_front() {
            if self.is_current(&key, since) {
                self.counts.remove(&key);
                return true;
            }
        }
        false
    }

    /// Drops windows that have ended, from the front of both queues.
    fn expire(&mut self) {
        for saturated in [false, true] {
            loop {
                let q = if saturated {
                    &mut self.saturated
                } else {
                    &mut self.order
                };
                let Some((key, since)) = q
                    .front()
                    .filter(|(_, since)| since.elapsed() >= WINDOW)
                    .cloned()
                else {
                    break;
                };
                q.pop_front();
                if self.is_current(&key, since) {
                    self.counts.remove(&key);
                }
            }
        }
    }
}

/// The `/oauth/token` key for a client address: the address itself, or an
/// IPv6 address's /56 (one subscriber often holds a /56, and a coarser key
/// means fewer keys a single holder can create).
pub fn address_key(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(v4) => format!("oauth-token:{v4}"),
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => format!("oauth-token:{v4}"),
            None => {
                let s = v6.segments();
                format!(
                    "oauth-token:{:x}:{:x}:{:x}:{:x}::/56",
                    s[0],
                    s[1],
                    s[2],
                    s[3] & 0xff00
                )
            }
        },
    }
}

impl RateLimiter {
    pub fn new(limits: RateLimits) -> Self {
        RateLimiter {
            limits: Mutex::new(limits),
            windows: Mutex::default(),
            capacity: MAX_KEYS,
        }
    }

    pub fn from_env() -> Self {
        Self::new(RateLimits::from_env())
    }

    pub fn limits(&self) -> RateLimits {
        *self.limits.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Changes the limits (tests; counts so far are kept).
    pub fn set_limits(&self, limits: RateLimits) {
        *self.limits.lock().unwrap_or_else(|p| p.into_inner()) = limits;
    }

    /// Counts one request for `key` against `limit` (`None`: no limit). `Err`
    /// carries the whole seconds until the window ends, at least 1.
    pub fn check(&self, key: &str, limit: Option<u32>) -> Result<(), u64> {
        let Some(limit) = limit else {
            return Ok(());
        };
        let mut w = self.windows.lock().unwrap_or_else(|p| p.into_inner());
        w.expire();
        let current = w
            .counts
            .get(key)
            .is_some_and(|(_, since, _)| since.elapsed() < WINDOW);
        if !current {
            // A new window for this key: make room, then record its start.
            if !w.counts.contains_key(key) {
                while w.counts.len() >= self.capacity && w.evict_one() {
                    tracing::warn!("rate limiter is full; evicted a window");
                }
            }
            let now = Instant::now();
            w.counts.insert(key.to_string(), (0, now, limit));
            w.order.push_back((key.to_string(), now));
        }
        let entry = w.counts.get_mut(key).expect("just ensured");
        entry.2 = limit;
        if entry.0 >= limit {
            let left = WINDOW.saturating_sub(entry.1.elapsed());
            return Err(left.as_secs_f64().ceil().max(1.0) as u64);
        }
        entry.0 += 1;
        Ok(())
    }

    /// Whether `key` is at `limit` in its current window, without counting
    /// a request: `Err` carries the seconds until it ends.
    pub fn peek(&self, key: &str, limit: Option<u32>) -> Result<(), u64> {
        let Some(limit) = limit else {
            return Ok(());
        };
        let w = self.windows.lock().unwrap_or_else(|p| p.into_inner());
        match w.counts.get(key) {
            Some((n, since, _)) if since.elapsed() < WINDOW && *n >= limit => {
                let left = WINDOW.saturating_sub(since.elapsed());
                Err(left.as_secs_f64().ceil().max(1.0) as u64)
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_gets_its_limit_per_window_and_is_told_when_to_retry() {
        let r = RateLimiter::new(RateLimits::default());
        for _ in 0..3 {
            assert_eq!(r.check("a", Some(3)), Ok(()));
        }
        let retry = r.check("a", Some(3)).unwrap_err();
        assert!((1..=60).contains(&retry), "{retry}");
        // Other keys, and no limit, are unaffected.
        assert_eq!(r.check("b", Some(3)), Ok(()));
        assert_eq!(r.check("a", None), Ok(()));
        // Peeking counts nothing.
        assert!(r.peek("a", Some(3)).is_err());
        for _ in 0..5 {
            assert_eq!(r.peek("c", Some(1)), Ok(()));
        }
        assert_eq!(r.check("c", Some(1)), Ok(()));
        assert!(r.peek("c", Some(1)).is_err());
    }

    #[test]
    fn a_full_limiter_evicts_open_windows_first_and_never_refuses_for_it() {
        let mut r = RateLimiter::new(RateLimits::default());
        r.capacity = 2;
        assert_eq!(r.check("hit", Some(1)), Ok(()));
        assert!(r.check("hit", Some(1)).is_err(), "at its limit");
        assert_eq!(r.check("open", Some(5)), Ok(()));
        // Fresh keys evict the open window, never the saturated one: a flood
        // can't reset a key that hit its limit.
        for k in ["f1", "f2", "f3"] {
            assert_eq!(r.check(k, Some(5)), Ok(()));
            assert!(r.check("hit", Some(1)).is_err(), "{k} reset hit");
        }
        // Every live key saturated: a new key still gets in (no lockout),
        // evicting the oldest saturated window.
        let mut r = RateLimiter::new(RateLimits::default());
        r.capacity = 2;
        for k in ["a", "b"] {
            assert_eq!(r.check(k, Some(1)), Ok(()));
        }
        assert_eq!(r.check("c", Some(1)), Ok(()));
        assert!(
            r.check("c", Some(1)).is_err(),
            "c is tracked, not let through"
        );
        assert!(r.check("b", Some(1)).is_err(), "b kept its count");
        let w = r.windows.lock().unwrap();
        assert_eq!(w.counts.len(), 2);
        assert!(w.order.len() + w.saturated.len() <= 4);
    }

    #[test]
    fn addresses_key_by_host_or_ipv6_slash_56() {
        let k = |s: &str| address_key(s.parse().unwrap());
        assert_eq!(k("203.0.113.7"), "oauth-token:203.0.113.7");
        assert_eq!(k("::ffff:203.0.113.7"), "oauth-token:203.0.113.7");
        assert_eq!(k("2001:db8:1:2::1"), k("2001:db8:1:2:ffff::9"));
        assert_eq!(k("2001:db8:1:200::1"), k("2001:db8:1:2ff::1"));
        assert_ne!(k("2001:db8:1:200::1"), k("2001:db8:1:300::1"));
    }
}
