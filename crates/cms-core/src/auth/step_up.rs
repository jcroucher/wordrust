//! Step-up re-authentication (E02-04): re-entering the password marks the
//! session as elevated for [`STEP_UP_WINDOW`]. Approvals, rollbacks and the
//! PLAN §10.7 "always human + step-up" actions call [`require_step_up`].

use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use serde_json::json;

use super::{AuthUser, password};
use crate::audit;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::users;

/// How long a step-up lasts.
pub const STEP_UP_WINDOW: Duration = Duration::minutes(5);

/// Until when `user`'s session is elevated, if it is now.
pub fn stepped_up_until(user: &AuthUser) -> Option<DateTime<Utc>> {
    user.stepped_up_at
        .map(|at| at + STEP_UP_WINDOW)
        .filter(|until| *until > Utc::now())
}

/// 403 `step_up_required` unless the session re-entered its password within
/// the window.
pub fn require_step_up(user: &AuthUser) -> ApiResult<()> {
    if stepped_up_until(user).is_some() {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "step_up_required",
            "Confirm your password to continue.",
        ))
    }
}

/// Checks `password` for `user` and elevates the session. Failures count
/// against the login limiter, so step-up can't be used to guess passwords.
pub async fn step_up(
    state: &AppState,
    user: &AuthUser,
    password_text: &str,
) -> ApiResult<DateTime<Utc>> {
    let key = format!("step-up:{}", user.id);
    let limiter = &state.login_limiter;
    if !limiter.try_begin(&key, super::limiter::MAX_FAILURES) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "Too many failed attempts. Try again in 15 minutes.",
        ));
    }
    let stored = users::find(&state.pool, user.id)
        .await?
        .and_then(|u| u.password_hash);
    let check = match stored.clone() {
        Some(hash) => {
            let pw = password_text.to_string();
            tokio::task::spawn_blocking(move || password::check(&pw, &hash))
                .await
                .map_err(ApiError::internal)?
        }
        None => password::Check::Mismatch,
    };
    if check == password::Check::MatchRehash
        && let Some(old) = stored.as_deref()
    {
        password::rehash(&state.pool, user.id, password_text, old)
            .await
            .map_err(ApiError::internal)?;
    }
    let ok = check != password::Check::Mismatch;
    if !ok {
        audit::record(
            &state.pool,
            Some(user.id),
            "auth.step_up_failed",
            None,
            json!({}),
        )
        .await?;
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "That password isn't right.",
        ));
    }
    limiter.reset(&key);
    let at: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE sessions SET stepped_up_at = now() WHERE id = $1 RETURNING stepped_up_at",
    )
    .bind(&user.session_id)
    .fetch_one(&state.pool)
    .await?;
    audit::record(&state.pool, Some(user.id), "auth.step_up", None, json!({})).await?;
    Ok(at + STEP_UP_WINDOW)
}
