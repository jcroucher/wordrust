//! DB sessions. The cookie carries a random 256-bit token; the database stores only
//! its SHA-256, so a leaked `sessions` table can't be replayed.

use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

pub const COOKIE: &str = "cms_session";
pub const LIFETIME_DAYS: i64 = 14;

pub struct NewSession {
    /// The cookie value. Shown once, never stored or logged.
    pub token: String,
    pub csrf_token: String,
}

/// 256 random bits, hex-encoded.
pub fn random_token() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}

pub fn token_id(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub async fn create(pool: &PgPool, user_id: Uuid) -> sqlx::Result<NewSession> {
    let token = random_token();
    let csrf_token = random_token();
    sqlx::query(
        "INSERT INTO sessions (id, user_id, csrf_token, expires_at) VALUES ($1, $2, $3, $4)",
    )
    .bind(token_id(&token))
    .bind(user_id)
    .bind(&csrf_token)
    .bind(Utc::now() + Duration::days(LIFETIME_DAYS))
    .execute(pool)
    .await?;
    Ok(NewSession { token, csrf_token })
}

pub async fn destroy(pool: &PgPool, token: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE id = $1")
        .bind(token_id(token))
        .execute(pool)
        .await?;
    Ok(())
}

/// The `Set-Cookie` value for a new session.
pub fn cookie(token: &str, secure: bool) -> String {
    let max_age = LIFETIME_DAYS * 24 * 3600;
    let secure = if secure { "; Secure" } else { "" };
    format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}")
}

/// The `Set-Cookie` value that clears the session cookie.
pub fn clear_cookie(secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}")
}

/// Extracts the session token from a `Cookie` header.
pub fn token_from_cookie_header(header: &str) -> Option<&str> {
    header
        .split(';')
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v)
        .filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_parsing() {
        assert_eq!(
            token_from_cookie_header("a=1; cms_session=abc; b=2"),
            Some("abc")
        );
        assert_eq!(token_from_cookie_header("cms_session="), None);
        assert_eq!(token_from_cookie_header("x=y"), None);
    }

    #[test]
    fn tokens_are_random_and_hashed() {
        let a = random_token();
        assert_eq!(a.len(), 64);
        assert_ne!(a, random_token());
        assert_ne!(token_id(&a), a);
    }
}
