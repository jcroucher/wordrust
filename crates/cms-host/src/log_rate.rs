//! Module log lines per second, per module and process (extension-api §9):
//! up to [`PER_SECOND`] each second, then one in
//! [`SAMPLE`]; how many were dropped is logged when the second ends.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const PER_SECOND: u32 = 100;
pub const SAMPLE: u32 = 100;

struct Window {
    start: Instant,
    count: u32,
    dropped: u32,
}

static WINDOWS: LazyLock<Mutex<HashMap<String, Window>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Whether a line from `module` is logged now.
pub fn admit(module: &str) -> bool {
    admit_at(module, Instant::now())
}

pub(crate) fn admit_at(module: &str, now: Instant) -> bool {
    let mut map = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    let w = map.entry(module.to_string()).or_insert(Window {
        start: now,
        count: 0,
        dropped: 0,
    });
    if now.duration_since(w.start) >= Duration::from_secs(1) {
        if w.dropped > 0 {
            tracing::warn!(target: "module", module, dropped = w.dropped, "module log lines dropped (over {PER_SECOND}/s)");
        }
        *w = Window {
            start: now,
            count: 0,
            dropped: 0,
        };
    }
    w.count += 1;
    if w.count <= PER_SECOND || (w.count - PER_SECOND).is_multiple_of(SAMPLE) {
        true
    } else {
        w.dropped += 1;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_the_rate_lines_are_sampled_and_the_next_second_starts_over() {
        let t0 = Instant::now();
        let admitted = (0..400).filter(|_| admit_at("rate_test", t0)).count();
        // 100, then one in 100 of the other 300.
        assert_eq!(admitted, 103);
        assert!(admit_at("rate_test", t0 + Duration::from_millis(1001)));
        assert!(admit_at("another_module", t0), "per module");
    }
}
