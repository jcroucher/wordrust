//! Account flows that go through email: password reset (E02-07),
//! registration with email verification (E02-08) and invitations (E02-09).
//!
//! Each flow mails a single-use link carrying a random 256-bit token. Only the
//! token's SHA-256 is stored (`account_tokens`), so a database leak can't be
//! replayed; consuming a token is one atomic `UPDATE … WHERE used_at IS NULL`,
//! so it works exactly once. None of the request endpoints reveal whether an
//! account exists: they answer the same way, and the unknown-account paths do
//! comparable work.
//!
//! The link itself is queued as a secret email value ([`email::enqueue_secret`]),
//! so the plaintext token never sits in `emails.data` or the admin log.
//!
//! Unverified accounts: whoever controls the mailbox wins. Registering again
//! with an address that has an unverified account, or asking for a password
//! reset for it, clears the stored password, kills the outstanding links and
//! mails a fresh "confirm your address" link that lets the mailbox owner
//! choose the password (it is a reset token on the reset-password page, and
//! confirming it also verifies the address). So a squatter who registered
//! someone else's address first can't keep a password on that account once
//! the owner acts.

use chrono::{Duration, Utc};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::json;
use sha2::Sha256;
use sqlx::PgPool;
use uuid::Uuid;

use crate::audit;
use crate::auth::{Role, password, session};
use crate::email;
use crate::error::{ApiError, ApiResult};
use crate::settings;
use crate::state::AppState;
use crate::users::{self, NewUser, User};

pub const RESET_TTL: Duration = Duration::hours(1);
pub const VERIFY_TTL: Duration = Duration::hours(24);
pub const INVITE_TTL: Duration = Duration::days(7);

/// The setting that turns on public registration (off by default).
pub const REGISTRATION_SETTING: &str = "auth.registration";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Reset,
    Verify,
    Invite,
}

impl Purpose {
    fn as_str(self) -> &'static str {
        match self {
            Purpose::Reset => "reset",
            Purpose::Verify => "verify",
            Purpose::Invite => "invite",
        }
    }

    fn ttl(self) -> Duration {
        match self {
            Purpose::Reset => RESET_TTL,
            Purpose::Verify => VERIFY_TTL,
            Purpose::Invite => INVITE_TTL,
        }
    }
}

/// Mints a token for `user` and stores its hash. Earlier unused tokens of the
/// same purpose stop working, so only the newest link is live.
pub async fn issue(
    conn: &mut sqlx::PgConnection,
    user: Uuid,
    purpose: Purpose,
) -> sqlx::Result<String> {
    issue_for(conn, user, purpose, purpose.ttl()).await
}

/// [`issue`] with a lifetime other than the purpose's default.
pub async fn issue_for(
    conn: &mut sqlx::PgConnection,
    user: Uuid,
    purpose: Purpose,
    ttl: Duration,
) -> sqlx::Result<String> {
    sqlx::query(
        "UPDATE account_tokens SET used_at = now()
          WHERE user_id = $1 AND purpose = $2 AND used_at IS NULL",
    )
    .bind(user)
    .bind(purpose.as_str())
    .execute(&mut *conn)
    .await?;
    let token = session::random_token();
    sqlx::query(
        "INSERT INTO account_tokens (token_hash, user_id, purpose, expires_at)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(session::token_id(&token))
    .bind(user)
    .bind(purpose.as_str())
    .bind(Utc::now() + ttl)
    .execute(&mut *conn)
    .await?;
    Ok(token)
}

/// Uses up `token` if it is live and has one of `purposes`; returns its user
/// and purpose. A second call with the same token returns `None`.
pub async fn consume(
    conn: &mut sqlx::PgConnection,
    token: &str,
    purposes: &[Purpose],
) -> sqlx::Result<Option<(Uuid, Purpose)>> {
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let names: Vec<&str> = purposes.iter().map(|p| p.as_str()).collect();
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "UPDATE account_tokens SET used_at = now()
          WHERE token_hash = $1 AND purpose = ANY($2) AND used_at IS NULL AND expires_at > now()
          RETURNING user_id, purpose",
    )
    .bind(session::token_id(token))
    .bind(&names)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|(user, p)| {
        let purpose = match p.as_str() {
            "verify" => Purpose::Verify,
            "invite" => Purpose::Invite,
            _ => Purpose::Reset,
        };
        (user, purpose)
    }))
}

fn admin_link(state: &AppState, page: &str, token: &str, extra: &str) -> String {
    format!("{}/admin/{page}?token={token}{extra}", state.config.base())
}

/// Mails an unverified account a fresh "confirm your address" link that also
/// sets the password (see the module docs), after killing its outstanding
/// links. The email carries no display name: it goes to an address nobody has
/// proved yet, so nothing a registrant typed is echoed to it.
async fn send_confirm_link(
    tx: &mut sqlx::PgConnection,
    state: &AppState,
    user: &User,
) -> ApiResult<()> {
    sqlx::query("UPDATE account_tokens SET used_at = now() WHERE user_id = $1 AND used_at IS NULL")
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    let token = issue_for(tx, user.id, Purpose::Reset, VERIFY_TTL).await?;
    email::enqueue_secret(
        tx,
        "core.verify-email",
        &user.email,
        &json!({ "expires_in_hours": VERIFY_TTL.num_hours() }),
        &json!({ "url": admin_link(state, "reset-password", &token, "&verify=1") }),
    )
    .await
    .map_err(ApiError::internal)?;
    Ok(())
}

/// `POST /auth/password-reset`: mails a reset link if `email` belongs to an
/// account that may log in, or a fresh confirmation link if it belongs to an
/// unverified one. Says nothing either way (the caller always answers 202).
/// Deactivated accounts get nothing.
pub async fn request_reset(state: &AppState, email_addr: &str) -> ApiResult<()> {
    let user = users::find_by_email(&state.pool, email_addr).await?;
    let Some(user) = user.filter(|u| u.status == "active" || u.status == "unverified") else {
        return Ok(());
    };
    let mut tx = state.pool.begin().await?;
    if user.status == "unverified" {
        sqlx::query(
            "UPDATE users SET password_hash = NULL, updated_at = now()
              WHERE id = $1 AND status = 'unverified'",
        )
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
        send_confirm_link(&mut tx, state, &user).await?;
        audit::record(
            &mut *tx,
            Some(user.id),
            "auth.verification_resent",
            None,
            json!({ "via": "password_reset" }),
        )
        .await?;
        tx.commit().await?;
        return Ok(());
    }
    let token = issue(&mut tx, user.id, Purpose::Reset).await?;
    email::enqueue_secret(
        &mut tx,
        "core.password-reset",
        &user.email,
        &json!({
            "display_name": user.display_name,
            "expires_in_minutes": RESET_TTL.num_minutes(),
        }),
        &json!({ "url": admin_link(state, "reset-password", &token, "") }),
    )
    .await
    .map_err(ApiError::internal)?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "auth.password_reset_requested",
        None,
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// `POST /auth/password-reset/confirm`: sets a new password with a reset or
/// invitation token, then signs the user out everywhere: sessions are deleted,
/// MCP personal access tokens and OAuth grants revoked (as deactivation does), other emailed
/// links killed, and the login lockout for the address cleared. An invitation
/// (and any reset: it proves the inbox) also confirms the email address, and
/// activates an unverified account.
pub async fn confirm_reset(state: &AppState, token: &str, new_password: &str) -> ApiResult<User> {
    users::check_password(new_password)?;
    let hash = users::hash_password(new_password).await?;
    let mut tx = state.pool.begin().await?;
    let Some((user_id, purpose)) =
        consume(&mut tx, token, &[Purpose::Reset, Purpose::Invite]).await?
    else {
        return Err(invalid_link());
    };
    let n = sqlx::query(
        "UPDATE users SET password_hash = $2, email_verified_at = COALESCE(email_verified_at, now()),
                status = 'active', updated_at = now()
          WHERE id = $1 AND status IN ('active', 'unverified')",
    )
    .bind(user_id)
    .bind(&hash)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(invalid_link());
    }
    let sessions = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let tokens = sqlx::query(
        "UPDATE mcp_tokens SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    sqlx::query("UPDATE account_tokens SET used_at = now() WHERE user_id = $1 AND used_at IS NULL")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let action = match purpose {
        Purpose::Invite => "auth.invite_accepted",
        _ => "auth.password_reset",
    };
    audit::record(
        &mut *tx,
        Some(user_id),
        action,
        None,
        json!({ "sessions_revoked": sessions, "tokens_revoked": tokens }),
    )
    .await?;
    tx.commit().await?;
    users::revoke_oauth(&state.pool, user_id).await?;
    let user = users::find(&state.pool, user_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    // The owner proved the inbox: whatever locked the account out is moot.
    state.login_limiter.reset(&user.email.trim().to_lowercase());
    state.login_limiter.reset(&format!("step-up:{}", user.id));
    Ok(user)
}

fn invalid_link() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::BAD_REQUEST,
        "invalid_token",
        "This link is invalid or has expired. Ask for a new one.",
    )
}

/// Whether public registration is on.
pub async fn registration_enabled(pool: &PgPool) -> sqlx::Result<bool> {
    Ok(settings::get(pool, REGISTRATION_SETTING)
        .await?
        .and_then(|v| v.as_bool())
        .unwrap_or(false))
}

pub struct Registration<'a> {
    pub email: &'a str,
    pub display_name: &'a str,
    pub password: &'a str,
}

/// Registers a subscriber and mails the verification link. An address that
/// already has an account gets the same answer and nothing is created; the
/// password is still hashed so both paths take as long. If that account is
/// still unverified, its stored password is cleared and the mailbox gets a
/// fresh link to confirm the address and choose the password (see the module
/// docs): neither registrant's password survives, the mailbox owner's wins.
pub async fn register(state: &AppState, r: Registration<'_>) -> ApiResult<()> {
    users::check_password(r.password)?;
    if !email::valid_address(r.email.trim()) {
        return Err(ApiError::field("email", "Enter a valid email address."));
    }
    if let Some(existing) = users::find_by_email(&state.pool, r.email).await? {
        let pw = r.password.to_string();
        let _ = tokio::task::spawn_blocking(move || password::hash(&pw)).await;
        if existing.status == "unverified" {
            let mut tx = state.pool.begin().await?;
            let n = sqlx::query(
                "UPDATE users SET password_hash = NULL, updated_at = now()
                  WHERE id = $1 AND status = 'unverified'",
            )
            .bind(existing.id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if n > 0 {
                send_confirm_link(&mut tx, state, &existing).await?;
                audit::record(
                    &mut *tx,
                    Some(existing.id),
                    "auth.verification_resent",
                    None,
                    json!({ "via": "registration" }),
                )
                .await?;
            }
            tx.commit().await?;
        }
        return Ok(());
    }
    let user = match users::create_unverified(
        &state.pool,
        NewUser {
            email: r.email,
            display_name: r.display_name,
            role: Role::Subscriber,
            password: Some(r.password),
        },
    )
    .await
    {
        Ok(u) => u,
        // A concurrent registration for the same address: same answer.
        Err(e) if e.code == "email_taken" => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut tx = state.pool.begin().await?;
    let token = issue(&mut tx, user.id, Purpose::Verify).await?;
    // No display name: the address isn't proved yet (see `send_confirm_link`).
    email::enqueue_secret(
        &mut tx,
        "core.verify-email",
        &user.email,
        &json!({ "expires_in_hours": VERIFY_TTL.num_hours() }),
        &json!({ "url": admin_link(state, "verify-email", &token, "") }),
    )
    .await
    .map_err(ApiError::internal)?;
    audit::record(&mut *tx, Some(user.id), "auth.registered", None, json!({})).await?;
    tx.commit().await?;
    Ok(())
}

/// `POST /auth/verify-email`: confirms the address and activates the account.
pub async fn verify_email(state: &AppState, token: &str) -> ApiResult<User> {
    let mut tx = state.pool.begin().await?;
    let Some((user_id, _)) = consume(&mut tx, token, &[Purpose::Verify]).await? else {
        return Err(invalid_link());
    };
    let n = sqlx::query(
        "UPDATE users SET status = 'active', email_verified_at = now(), updated_at = now()
          WHERE id = $1 AND status = 'unverified' AND password_hash IS NOT NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(invalid_link());
    }
    audit::record(
        &mut *tx,
        Some(user_id),
        "auth.email_verified",
        None,
        json!({}),
    )
    .await?;
    tx.commit().await?;
    users::find(&state.pool, user_id)
        .await?
        .ok_or_else(ApiError::not_found)
}

/// Invites a new user (E02-09): an account with no password, and an emailed
/// link to choose one. Audited as `user.invited`.
pub async fn invite(
    state: &AppState,
    actor: &crate::auth::AuthUser,
    email_addr: &str,
    display_name: &str,
    role: Role,
) -> ApiResult<User> {
    let user = users::create(
        &state.pool,
        NewUser {
            email: email_addr,
            display_name,
            role,
            password: None,
        },
    )
    .await?;
    let mut tx = state.pool.begin().await?;
    let token = issue(&mut tx, user.id, Purpose::Invite).await?;
    let inviter = if actor.display_name.is_empty() {
        actor.email.clone()
    } else {
        actor.display_name.clone()
    };
    email::enqueue_secret(
        &mut tx,
        "core.user-invite",
        &user.email,
        &json!({
            "display_name": user.display_name,
            "invited_by": inviter,
            "role": role.as_str(),
            "expires_in_days": INVITE_TTL.num_days(),
        }),
        &json!({ "url": admin_link(state, "reset-password", &token, "&invite=1") }),
    )
    .await
    .map_err(ApiError::internal)?;
    audit::record(
        &mut *tx,
        Some(actor.id),
        "user.invited",
        Some(&user.id.to_string()),
        json!({ "role": role.as_str() }),
    )
    .await?;
    tx.commit().await?;
    Ok(user)
}

/// The registration form's time trap (E02-08): `GET /auth/register` hands out
/// a signed timestamp, and a submission is accepted only between
/// [`FORM_MIN_SECS`] and [`FORM_MAX_SECS`] after it. Bots that post at once,
/// or replay an old form, fail it.
pub const FORM_MIN_SECS: i64 = 3;
pub const FORM_MAX_SECS: i64 = 24 * 3600;

fn form_mac(key: &[u8; 32], issued: i64) -> String {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(format!("register:{issued}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// A form token issued at `now` (unix seconds).
pub fn form_token(key: &[u8; 32], now: i64) -> String {
    format!("{now}.{}", form_mac(key, now))
}

/// Whether `token` is genuine and was issued between the time-trap bounds
/// before `now`.
pub fn form_token_ok(key: &[u8; 32], token: &str, now: i64) -> bool {
    let Some((issued, mac)) = token.split_once('.') else {
        return false;
    };
    let Ok(issued) = issued.parse::<i64>() else {
        return false;
    };
    let expected = form_mac(key, issued);
    let genuine = expected.len() == mac.len()
        && expected
            .bytes()
            .zip(mac.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    let age = now - issued;
    genuine && (FORM_MIN_SECS..=FORM_MAX_SECS).contains(&age)
}

/// The key that signs form tokens (`data/secrets/forms.key`).
pub fn form_key(state: &AppState) -> std::io::Result<[u8; 32]> {
    crate::secrets::key(&state.config.data_root().secrets().join("forms.key"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_trap_accepts_a_human_pace_only() {
        let key = [7u8; 32];
        let t = form_token(&key, 1_000);
        assert!(!form_token_ok(&key, &t, 1_000), "instant submit");
        assert!(!form_token_ok(&key, &t, 1_002), "under three seconds");
        assert!(form_token_ok(&key, &t, 1_003));
        assert!(form_token_ok(&key, &t, 1_000 + FORM_MAX_SECS));
        assert!(
            !form_token_ok(&key, &t, 1_001 + FORM_MAX_SECS),
            "stale form"
        );
        assert!(!form_token_ok(&key, &t, 999), "from the future");
        // Forged or tampered tokens fail.
        assert!(!form_token_ok(&[8u8; 32], &t, 1_010));
        let forged = format!("900.{}", t.split_once('.').unwrap().1);
        assert!(!form_token_ok(&key, &forged, 1_010));
        for junk in ["", "abc", "1000", "x.y", "1000."] {
            assert!(!form_token_ok(&key, junk, 1_010), "{junk:?}");
        }
    }
}
