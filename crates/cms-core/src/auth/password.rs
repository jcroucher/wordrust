//! argon2id password hashing (PHC strings), and checking the hashes of
//! accounts imported from WordPress (E02-10), which are replaced by argon2id
//! on their first successful use.

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};

/// Shortest password accepted for new accounts.
pub const MIN_LEN: usize = 10;

pub fn hash(password: &str) -> anyhow::Result<String> {
    let hash: PasswordHash = Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|e| anyhow::anyhow!("hashing password: {e}"))?;
    Ok(hash.to_string())
}

/// Constant-time verification. An unparseable stored hash never matches.
pub fn verify(password: &str, stored: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// The outcome of checking a password against a stored hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Mismatch,
    Match,
    /// Right password, stored in a WordPress format (`$wp$2y$`, phpass `$P$`,
    /// bcrypt `$2y$`, legacy MD5): store a fresh argon2id hash now.
    MatchRehash,
}

/// Checks `password` against an argon2id hash or a hash imported from
/// WordPress. Anything else never matches.
pub fn check(password: &str, stored: &str) -> Check {
    if stored.starts_with("$argon2") {
        return if verify(password, stored) {
            Check::Match
        } else {
            Check::Mismatch
        };
    }
    let matched = cms_wp::passwords::hash_kind(stored).is_some()
        && cms_wp::verify_wp_password(password, stored);
    // Never answer faster than an argon2id check: MD5 and phpass take
    // microseconds, and a quick "no" would tell an attacker that the account
    // exists and still has a WordPress hash (a missing account costs one
    // argon2id run against `dummy_hash`).
    let _ = verify(password, dummy_hash());
    if matched {
        Check::MatchRehash
    } else {
        Check::Mismatch
    }
}

/// After a [`Check::MatchRehash`]: replaces the WordPress hash with argon2id,
/// only if it is still the one that was checked (a concurrent password change
/// wins).
pub async fn rehash(
    pool: &sqlx::PgPool,
    user: uuid::Uuid,
    password: &str,
    old: &str,
) -> anyhow::Result<bool> {
    let pw = password.to_string();
    let new = tokio::task::spawn_blocking(move || hash(&pw)).await??;
    let done = sqlx::query("UPDATE users SET password_hash = $2, updated_at = now() WHERE id = $1 AND password_hash = $3")
        .bind(user)
        .bind(new)
        .bind(old)
        .execute(pool)
        .await?
        .rows_affected();
    Ok(done == 1)
}

/// A hash that matches nothing, verified against when the user doesn't exist, so a
/// missing account takes as long to reject as a wrong password.
pub fn dummy_hash() -> &'static str {
    use std::sync::OnceLock;
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| hash("not-a-real-password").unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wordpress_hashes_match_and_ask_for_a_rehash() {
        let pw = "correct horse battery staple";
        // phpass portable, made by WordPress (fixtures/wp/password-vectors.json).
        let phpass = "$P$BNwey3JGPZNpqfadkAQLFyNCXejPQi.";
        assert_eq!(check(pw, phpass), Check::MatchRehash);
        assert_eq!(
            check("Correct horse battery staple", phpass),
            Check::Mismatch
        );
        assert_eq!(
            check("x", "5f4dcc3b5aa765d61d8327deb882cf99"),
            Check::Mismatch
        );
        assert_eq!(
            check("password", "5f4dcc3b5aa765d61d8327deb882cf99"),
            Check::MatchRehash
        );
        assert_eq!(check(pw, "not a hash"), Check::Mismatch);
        let argon = hash(pw).unwrap();
        assert_eq!(check(pw, &argon), Check::Match);
        assert_eq!(check("nope", &argon), Check::Mismatch);
    }

    #[test]
    fn a_wrong_password_never_answers_faster_than_argon2id() {
        let _ = dummy_hash();
        // The fastest of a few runs: a busy machine only ever slows a run down.
        let time = |stored: &str| {
            (0..5)
                .map(|_| {
                    let t = std::time::Instant::now();
                    assert_eq!(check("wrong password", stored), Check::Mismatch);
                    t.elapsed()
                })
                .min()
                .unwrap()
        };
        let argon = time(dummy_hash());
        for stored in [
            "5f4dcc3b5aa765d61d8327deb882cf99",
            "$P$BNwey3JGPZNpqfadkAQLFyNCXejPQi.",
            "not a hash",
        ] {
            assert!(
                time(stored) * 2 >= argon,
                "{stored} answered in a fraction of an argon2id check"
            );
        }
    }

    #[test]
    fn round_trip() {
        let h = hash("correct horse battery").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify("correct horse battery", &h));
        assert!(!verify("wrong", &h));
        assert!(!verify("x", "not a hash"));
    }
}
