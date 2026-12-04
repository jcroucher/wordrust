//! The Content-Security-Policy of public pages (E06-08).
//!
//! Strict by default: scripts and styles only from this origin (the hashed
//! theme stylesheet and island scripts, which also carry SRI hashes), no
//! `unsafe-inline` and no `unsafe-eval`. A template that needs an inline
//! script uses the per-request nonce (`{{ csp_nonce }}`); the nonce is added to
//! the header only when the page actually uses it.
//!
//! Note for the page cache (E15): a page whose HTML carries the nonce must not
//! be served from a shared cache, or the nonce repeats. Sections that need one
//! should declare `cache = "none"`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;

/// A fresh nonce: 128 random bits, base64url (nothing HTML-escaping changes).
pub fn nonce() -> String {
    B64.encode(rand::random::<[u8; 16]>())
}

/// The policy for a page. `nonce` is set when the HTML used it.
pub fn policy(nonce: Option<&str>) -> String {
    let script = match nonce {
        Some(n) => format!("script-src 'self' 'nonce-{n}'"),
        None => "script-src 'self'".to_string(),
    };
    // Rich text keeps iframes only from these hosts (cms-richtext).
    let frames: Vec<String> = cms_richtext::IFRAME_HOSTS
        .iter()
        .map(|h| format!("https://{h}"))
        .collect();
    format!(
        "default-src 'self'; {script}; style-src 'self'; img-src 'self' data: https:; \
         media-src 'self' https:; font-src 'self'; connect-src 'self'; frame-src {}; \
         object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'self'",
        frames.join(" ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_without_unsafe_inline() {
        let p = policy(None);
        assert!(!p.contains("unsafe-inline") && !p.contains("unsafe-eval"));
        assert!(p.contains("script-src 'self';"));
        assert!(p.contains("object-src 'none'"));
        assert!(p.contains("frame-src https://www.youtube.com"));
        let n = nonce();
        assert_eq!(n.len(), 22);
        assert!(
            n.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
        assert!(policy(Some(&n)).contains(&format!("'nonce-{n}'")));
        assert_ne!(nonce(), n);
    }
}
