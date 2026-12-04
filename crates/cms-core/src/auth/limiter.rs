//! A small in-memory limiter for login, step-up, password reset, registration
//! and emailed-token submissions (E02-06). `AppState` holds two: the login
//! limiter (login, step-up, MCP bearer failures) and the account limiter
//! (reset, registration, token submissions), so cheap account requests can't
//! fill the login map. Each attempt is reserved *before*
//! the password is checked, so parallel requests can't all slip past the check
//! while the slow hash runs. Login keys are the lowercased email
//! (`MAX_FAILURES` per window: the account lockout) and the client IP
//! (`CMS_LOGIN_IP_LIMIT` failures per window, default 10, so the 11th failed
//! login from one address in 15 minutes gets a 429). Behind a reverse proxy
//! every client shares the proxy's address, so set `CMS_LOGIN_IP_LIMIT=0`
//! there (it turns off every per-IP limit); otherwise ten bad logins would
//! lock everyone out for the window. The compose file sets it to 50.
//! Single-process only [I]: a shared limiter (Valkey) for several nodes is post-MVP.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const MAX_FAILURES: u32 = 10;
pub const DEFAULT_IP_LIMIT: u32 = 10;
const WINDOW: Duration = Duration::from_secs(15 * 60);
/// Upper bound on tracked keys, so a spray of unknown emails can't grow memory without limit.
const MAX_KEYS: usize = 50_000;

#[derive(Debug)]
pub struct LoginLimiter {
    /// Per key: attempts used, window start, and the limit it was checked
    /// against (so eviction can spare keys that hit theirs).
    attempts: Mutex<HashMap<String, (u32, Instant, u32)>>,
    ip_limit: u32,
    capacity: usize,
    /// When the map is full of live keys: evict the oldest unsaturated key
    /// (true) or allow new ones untracked (false).
    evict_oldest: bool,
}

impl Default for LoginLimiter {
    fn default() -> Self {
        Self::with_ip_limit(DEFAULT_IP_LIMIT)
    }
}

impl LoginLimiter {
    pub fn with_ip_limit(ip_limit: u32) -> Self {
        Self {
            attempts: Mutex::default(),
            ip_limit,
            capacity: MAX_KEYS,
            evict_oldest: false,
        }
    }

    /// The account limiter's behaviour: once full of live keys, the oldest key
    /// still under its limit is evicted to make room. A new key never goes
    /// untracked (which would switch its limit off), keys at their limit
    /// survive a flood, and a new key is refused only if every key is at its limit.
    pub fn evicting_oldest(mut self) -> Self {
        self.evict_oldest = true;
        self
    }

    /// At most `capacity` tracked keys (tests).
    pub fn with_capacity(mut self, capacity: usize) -> Self {
        self.capacity = capacity;
        self
    }

    fn env_ip_limit() -> u32 {
        std::env::var("CMS_LOGIN_IP_LIMIT")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(DEFAULT_IP_LIMIT)
    }

    /// The login limiter. Reads `CMS_LOGIN_IP_LIMIT` (0 disables the per-IP limit).
    pub fn from_env() -> Self {
        Self::with_ip_limit(Self::env_ip_limit())
    }

    /// The account limiter: the same per-IP switch, failing closed.
    pub fn accounts_from_env() -> Self {
        Self::with_ip_limit(Self::env_ip_limit()).evicting_oldest()
    }

    /// How many keys are tracked (tests and diagnostics).
    pub fn tracked_keys(&self) -> usize {
        self.attempts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    /// Attempts allowed per client IP per window; `None` when the IP limit is off.
    pub fn ip_limit(&self) -> Option<u32> {
        (self.ip_limit > 0).then_some(self.ip_limit)
    }

    /// Reserves one attempt for `key`. Returns false (and reserves nothing) when
    /// `max` attempts have already been used in the current window.
    pub fn try_begin(&self, key: &str, max: u32) -> bool {
        let mut map = self.attempts.lock().unwrap_or_else(|p| p.into_inner());
        if !map.contains_key(key) && map.len() >= self.capacity {
            map.retain(|_, (_, since, _)| since.elapsed() < WINDOW);
            if map.len() >= self.capacity {
                if self.evict_oldest {
                    // Evict the oldest key that is still under its limit, so a
                    // flood of made-up addresses can't block every reset and
                    // registration, and can't reset a counter that is at its
                    // limit either. Only when every key is saturated (several
                    // requests per key, for `capacity` keys) is the new one refused.
                    let oldest = map
                        .iter()
                        .filter(|(_, (n, _, max))| n < max)
                        .min_by_key(|(_, (_, since, _))| *since)
                        .map(|(k, _)| k.clone());
                    match oldest {
                        Some(k) => {
                            tracing::warn!("account limiter is full; evicting the oldest open key");
                            map.remove(&k);
                        }
                        None => {
                            tracing::warn!(
                                "account limiter is full of saturated keys; attempt refused"
                            );
                            return false;
                        }
                    }
                } else {
                    // Still full of live entries. Neither evicting (which would flush
                    // other keys' counters) nor refusing (which would lock out every
                    // new login) is acceptable, so allow the attempt untracked and
                    // warn. Filling the map needs many distinct client IPs when the
                    // per-IP limit is on.
                    tracing::warn!("login limiter is full; attempt allowed without tracking");
                    return true;
                }
            }
        }
        let entry = map
            .entry(key.to_string())
            .or_insert((0, Instant::now(), max));
        if entry.1.elapsed() >= WINDOW {
            *entry = (0, Instant::now(), max);
        }
        entry.2 = max;
        if entry.0 >= max {
            return false;
        }
        entry.0 += 1;
        true
    }

    /// Whether `key` has used `max` attempts in the current window. Reserves
    /// nothing: for limits that count only failures (MCP bearer tokens), which
    /// record each failure with [`LoginLimiter::try_begin`].
    pub fn exhausted(&self, key: &str, max: u32) -> bool {
        let map = self.attempts.lock().unwrap_or_else(|p| p.into_inner());
        map.get(key)
            .is_some_and(|(n, since, _)| since.elapsed() < WINDOW && *n >= max)
    }

    /// Forgets all attempts for `key` (after a successful login for that email).
    pub fn reset(&self, key: &str) {
        let mut map = self.attempts.lock().unwrap_or_else(|p| p.into_inner());
        map.remove(key);
    }

    /// Gives back one reserved attempt for `key` (a successful login from an IP).
    pub fn release(&self, key: &str) {
        let mut map = self.attempts.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = map.get_mut(key) {
            entry.0 = entry.0.saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_max_attempts() {
        let l = LoginLimiter::default();
        for _ in 0..MAX_FAILURES {
            assert!(l.try_begin("a", MAX_FAILURES));
        }
        assert!(!l.try_begin("a", MAX_FAILURES));
        assert!(l.try_begin("b", MAX_FAILURES));
        l.reset("a");
        assert!(l.try_begin("a", MAX_FAILURES));
    }

    #[test]
    fn parallel_attempts_are_counted_before_verification() {
        let l = std::sync::Arc::new(LoginLimiter::default());
        let handles: Vec<_> = (0..64)
            .map(|_| {
                let l = l.clone();
                std::thread::spawn(move || l.try_begin("x", MAX_FAILURES) as u32)
            })
            .collect();
        let granted: u32 = handles.into_iter().map(|h| h.join().unwrap_or(0)).sum();
        assert_eq!(granted, MAX_FAILURES);
    }

    #[test]
    fn a_full_login_limiter_allows_untracked_and_an_account_limiter_evicts_the_oldest() {
        let login = LoginLimiter::default().with_capacity(3);
        let accounts = LoginLimiter::default().with_capacity(3).evicting_oldest();
        for k in ["a", "b", "c"] {
            assert!(login.try_begin(k, 5));
            assert!(accounts.try_begin(k, 5));
        }
        assert!(login.try_begin("d", 5), "login: allowed untracked");
        assert_eq!(login.tracked_keys(), 3);
        // A full account map tracks a new key by evicting the oldest key
        // still under its limit ("a"); saturated keys survive.
        for _ in 0..5 {
            assert!(accounts.try_begin("d", 5), "accounts: tracked, not refused");
        }
        assert!(!accounts.try_begin("d", 5), "the new key is limited");
        assert_eq!(accounts.tracked_keys(), 3);
        assert!(
            !accounts.exhausted("a", 1),
            "the oldest open key was evicted"
        );
        // Saturate the rest: a flood can't evict them, so it's refused instead.
        for _ in 0..4 {
            assert!(accounts.try_begin("b", 5));
            assert!(accounts.try_begin("c", 5));
        }
        assert!(!accounts.try_begin("e", 5), "every key saturated: refused");
        assert!(accounts.exhausted("b", 5) && accounts.exhausted("d", 5));
    }

    #[test]
    fn release_returns_one_attempt() {
        let l = LoginLimiter::default();
        for _ in 0..3 {
            assert!(l.try_begin("ip:1", 3));
        }
        assert!(!l.try_begin("ip:1", 3));
        l.release("ip:1");
        assert!(l.try_begin("ip:1", 3));
    }
}
