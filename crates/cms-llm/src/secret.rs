//! Provider API keys. A key is held in memory only, never logged, never
//! serialised and never placed in a request body (PLAN §10.5).

use std::fmt;

/// An API key. `Debug` prints `ApiKey([redacted])`; there is no `Display` and
/// no `Serialize`, so a key can't end up in a log line or a JSON body by
/// accident. [`ApiKey::expose`] is the one way out, used for the auth header.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// `None` for an empty or whitespace-only value.
    pub fn new(key: impl Into<String>) -> Option<Self> {
        let key = key.into().trim().to_string();
        (!key.is_empty()).then_some(Self(key))
    }

    /// The key itself, for the `x-api-key` / `Authorization` header only.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Replaces every occurrence of the key in `text` (an error body that
    /// echoes the request, for example) with `[redacted]`.
    pub fn scrub(&self, text: &str) -> String {
        if self.0.len() < 4 {
            return text.to_string();
        }
        text.replace(&self.0, "[redacted]")
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey([redacted])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_and_scrub_hide_the_key() {
        let k = ApiKey::new("sk-test-123456").unwrap();
        assert_eq!(format!("{k:?}"), "ApiKey([redacted])");
        assert_eq!(
            k.scrub("bad key sk-test-123456 given"),
            "bad key [redacted] given"
        );
        assert!(ApiKey::new("  ").is_none());
    }
}
