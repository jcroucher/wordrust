//! WordPress password hash verification (WordPress 7.1.3 `wp_check_password()`):
//!
//! - `$wp$2y$…` (WordPress ≥ 6.8): bcrypt over
//!   `base64(HMAC-SHA384(password, key = "wp-sha384"))`;
//! - `$P$` / `$H$`: phpass portable hashes (iterated MD5);
//! - `$2y$` / `$2a$` / `$2b$`: plain bcrypt (`password_verify`);
//! - 32-character hex: legacy unsalted MD5.
//!
//! A successful verification should always be followed by a rehash to
//! argon2id; none of these formats is kept.

use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use md5::{Digest, Md5};
use sha2::Sha384;

/// WordPress refuses passwords longer than this.
const MAX_PASSWORD_BYTES: usize = 4096;
/// Highest work factors accepted. The factor is read from the stored hash,
/// and imported hashes are untrusted: a hash claiming bcrypt cost 31 or 2^30
/// phpass rounds would hold a login for hours. WordPress writes bcrypt cost
/// 10 and phpass 2^8; anything above these caps never verifies.
const MAX_BCRYPT_COST: u32 = 14;
const MAX_PHPASS_LOG2: usize = 16;
const ITOA64: &[u8; 64] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashKind {
    WordPressBcrypt,
    Phpass,
    Bcrypt,
    Md5,
}

/// Identifies a WordPress-compatible hash format.
pub fn hash_kind(hash: &str) -> Option<HashKind> {
    if hash.starts_with("$wp$2") {
        Some(HashKind::WordPressBcrypt)
    } else if hash.starts_with("$P$") || hash.starts_with("$H$") {
        Some(HashKind::Phpass)
    } else if hash.starts_with("$2y$") || hash.starts_with("$2a$") || hash.starts_with("$2b$") {
        Some(HashKind::Bcrypt)
    } else if hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(HashKind::Md5)
    } else {
        None
    }
}

/// Verifies `password` against a WordPress hash. Unknown formats return false.
pub fn verify_wp_password(password: &str, hash: &str) -> bool {
    if password.len() > MAX_PASSWORD_BYTES {
        return false;
    }
    match hash_kind(hash) {
        Some(HashKind::WordPressBcrypt) => {
            let Ok(mut mac) = Hmac::<Sha384>::new_from_slice(b"wp-sha384") else {
                return false;
            };
            mac.update(password.as_bytes());
            let pre = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
            bcrypt_cost_ok(&hash[3..]) && bcrypt::verify(pre, &hash[3..]).unwrap_or(false)
        }
        Some(HashKind::Phpass) => {
            phpass_hash(password, hash).is_some_and(|h| constant_eq(h.as_bytes(), hash.as_bytes()))
        }
        Some(HashKind::Bcrypt) => {
            bcrypt_cost_ok(hash) && bcrypt::verify(password, hash).unwrap_or(false)
        }
        Some(HashKind::Md5) => {
            let digest = Md5::digest(password.as_bytes());
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            constant_eq(hex.as_bytes(), hash.to_ascii_lowercase().as_bytes())
        }
        None => false,
    }
}

/// `$2y$10$…`: a cost we're willing to spend.
fn bcrypt_cost_ok(hash: &str) -> bool {
    hash.get(4..6)
        .and_then(|c| c.parse::<u32>().ok())
        .is_some_and(|c| (4..=MAX_BCRYPT_COST).contains(&c))
        && hash.as_bytes().get(6) == Some(&b'$')
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// phpass `crypt_private()`; `None` for an invalid setting.
fn phpass_hash(password: &str, setting: &str) -> Option<String> {
    let s = setting.as_bytes();
    if s.len() < 12 {
        return None;
    }
    let count_log2 = ITOA64.iter().position(|&c| c == s[3])?;
    if !(7..=MAX_PHPASS_LOG2).contains(&count_log2) {
        return None;
    }
    let salt = &s[4..12];
    let mut hash = Md5::new()
        .chain_update(salt)
        .chain_update(password.as_bytes())
        .finalize();
    for _ in 0..(1u32 << count_log2) {
        hash = Md5::new()
            .chain_update(hash)
            .chain_update(password.as_bytes())
            .finalize();
    }
    let mut out = String::from_utf8_lossy(&s[..12]).into_owned();
    out.push_str(&encode64(&hash, 16));
    Some(out)
}

/// phpass `encode64()`.
fn encode64(input: &[u8], count: usize) -> String {
    let mut out = String::new();
    let mut i = 0;
    let ch = |v: u32| ITOA64[(v & 0x3f) as usize] as char;
    loop {
        let mut value = u32::from(input[i]);
        i += 1;
        out.push(ch(value));
        if i < count {
            value |= u32::from(input[i]) << 8;
        }
        out.push(ch(value >> 6));
        if i >= count {
            break;
        }
        i += 1;
        if i < count {
            value |= u32::from(input[i]) << 16;
        }
        out.push(ch(value >> 12));
        if i >= count {
            break;
        }
        i += 1;
        out.push(ch(value >> 18));
        if i >= count {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_factors_from_untrusted_hashes_are_capped() {
        let start = std::time::Instant::now();
        // Cost 31 and 2^30 rounds would take hours; refused at once.
        assert!(!verify_wp_password(
            "x",
            "$2y$31$abcdefghijklmnopqrstuuabcdefghijklmnopqrstuvwxyz01234"
        ));
        assert!(!verify_wp_password(
            "x",
            "$wp$2y$31$abcdefghijklmnopqrstuuabcdefghijklmnopqrstuvwxyz01234"
        ));
        assert!(!verify_wp_password(
            "x",
            "$P$Sabcdefgh0123456789012345678901"
        ));
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
        assert!(bcrypt_cost_ok("$2y$10$x") && bcrypt_cost_ok("$2b$14$x"));
        assert!(
            !bcrypt_cost_ok("$2y$15$x") && !bcrypt_cost_ok("$2y$1$xx") && !bcrypt_cost_ok("$2y$")
        );
    }

    #[test]
    fn md5_legacy() {
        // md5("password")
        assert!(verify_wp_password(
            "password",
            "5f4dcc3b5aa765d61d8327deb882cf99"
        ));
        assert!(!verify_wp_password(
            "Password",
            "5f4dcc3b5aa765d61d8327deb882cf99"
        ));
    }

    #[test]
    fn phpass_known_vector() {
        // Openwall phpass test vector: "test12345" with portable hashes.
        assert!(verify_wp_password(
            "test12345",
            "$P$9IQRaTwmfeRo7ud9Fh4E2PdI0S3r.L0"
        ));
        assert!(!verify_wp_password(
            "test12346",
            "$P$9IQRaTwmfeRo7ud9Fh4E2PdI0S3r.L0"
        ));
    }

    #[test]
    fn rejects_garbage() {
        assert!(!verify_wp_password("x", "$P$short"));
        assert!(!verify_wp_password("x", "$wp$2y$nonsense"));
        assert!(!verify_wp_password("x", "plaintext"));
        assert!(!verify_wp_password(
            &"x".repeat(5000),
            "5f4dcc3b5aa765d61d8327deb882cf99"
        ));
    }
}
