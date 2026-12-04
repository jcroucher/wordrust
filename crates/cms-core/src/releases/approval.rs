//! Approval tokens (E10-02, `docs/ops/releases.md` §3).
//!
//! A token is minted only by an admin who stepped up within the last five
//! minutes (or, from the CLI, re-entered their password). It binds the change
//! request, the commit and the artifact hash, expires after [`TOKEN_TTL`], and
//! is single-use. It's signed with `data/secrets/approval.key`, which only
//! `cms` reads: the builder and MCP have no way to mint one.
//!
//! Format: `wra1.<base64url(claims JSON)>.<base64url(HMAC-SHA256)>`.

use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;
use uuid::Uuid;

use super::change_requests;
use crate::audit;
use crate::auth::step_up::require_step_up;
use crate::auth::{AuthUser, Role, password};
use crate::error::{ApiError, ApiResult};
use crate::secrets;
use crate::state::AppState;
use crate::users;

type HmacSha256 = Hmac<Sha256>;

const PREFIX: &str = "wra1";
/// How long a token is valid.
pub const TOKEN_TTL: Duration = Duration::minutes(15);

/// What a token says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claims {
    /// Change request id.
    pub cr: String,
    pub commit: String,
    /// SHA-256 of the artifact's `manifest.json`.
    pub artifact: String,
    pub approver: Uuid,
    /// Issued at / expires at, Unix seconds.
    pub iat: i64,
    pub exp: i64,
    pub nonce: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Minted {
    pub token: String,
    pub expires_at: DateTime<Utc>,
    pub change_request_id: String,
    pub commit_sha: String,
    pub artifact_hash: String,
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "approval_invalid", message)
}

/// Mints a token for change request `cr_id` as `user`: an admin whose session
/// stepped up within the window.
pub async fn mint(
    state: &AppState,
    user: &AuthUser,
    cr_id: &str,
    confirm_purge: &[String],
) -> ApiResult<Minted> {
    if user.role != Role::Admin {
        return Err(ApiError::forbidden("Only admins can approve releases."));
    }
    require_step_up(user)?;
    mint_for(state, user.id, cr_id, TOKEN_TTL, confirm_purge).await
}

/// The CLI's approval (`cms approve`): the admin's password stands in for the
/// session step-up. Never exposed over HTTP.
pub async fn mint_with_password(
    state: &AppState,
    email: &str,
    password_text: &str,
    cr_id: &str,
    confirm_purge: &[String],
) -> ApiResult<Minted> {
    let user = users::find_by_email(&state.pool, &email.trim().to_lowercase()).await?;
    let ok = match user.as_ref().and_then(|u| u.password_hash.clone()) {
        Some(hash) => {
            let pw = password_text.to_string();
            tokio::task::spawn_blocking(move || password::verify(&pw, &hash))
                .await
                .map_err(ApiError::internal)?
        }
        None => false,
    };
    let Some(user) = user.filter(|_| ok) else {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "That email and password don't match an account.",
        ));
    };
    if Role::parse(&user.role) != Some(Role::Admin) {
        return Err(ApiError::forbidden("Only admins can approve releases."));
    }
    mint_for(state, user.id, cr_id, TOKEN_TTL, confirm_purge).await
}

/// Mints without checking who asks. Callers above enforce admin + step-up.
/// A release that removes a module whose data is set to be purged needs
/// that module's id in `confirm_purge`: approving it erases the data.
pub(crate) async fn mint_for(
    state: &AppState,
    approver: Uuid,
    cr_id: &str,
    ttl: Duration,
    confirm_purge: &[String],
) -> ApiResult<Minted> {
    let cr = change_requests::get(&state.pool, cr_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let (Some(commit), Some(artifact)) = (cr.commit_sha.clone(), cr.artifact_hash.clone()) else {
        return Err(ApiError::conflict(
            "not_built",
            "This change hasn't been built yet, so there's nothing to approve.",
        ));
    };
    // `open`: a manual change; `ready`: the agent's, reviewed and green;
    // `approved`/`merged`: approved before (an expired or used token).
    if !matches!(cr.status.as_str(), "open" | "ready" | "approved" | "merged") {
        return Err(ApiError::conflict(
            "not_approvable",
            format!("This change is {} and can't be approved.", cr.status),
        ));
    }
    // Only a manual change (`cms release activate`) is approved straight from
    // `open`. Anything else, external commits in particular (E09c-04), must
    // pass the checks gate and the review first (`ready`).
    if cr.status == "open" {
        let source: String = sqlx::query_scalar("SELECT source FROM change_requests WHERE id = $1")
            .bind(&cr.id)
            .fetch_one(&state.pool)
            .await?;
        if source != "manual" {
            return Err(ApiError::conflict(
                "checks_required",
                "This change hasn't passed the checks gate yet, so it can't be approved.",
            ));
        }
    }
    let purges = crate::extension::lifecycle::purged_by(&state.pool, &super::dir(state, &commit))
        .await
        .map_err(ApiError::internal)?;
    let unconfirmed: Vec<&String> = purges
        .iter()
        .filter(|m| !confirm_purge.iter().any(|c| c.trim() == m.as_str()))
        .collect();
    if !unconfirmed.is_empty() {
        let names = unconfirmed
            .iter()
            .map(|m| m.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(ApiError::conflict(
            "purge_confirmation_required",
            format!(
                "This release removes {names}, whose data is set to be purged: deploying it \
                 erases that data for good. Confirm by typing the module id ({names}), or set \
                 its retention to keep first."
            ),
        ));
    }
    if cr.status == "ready" {
        crate::agent::prepare_approval(state, &cr.id).await?;
    }
    let now = Utc::now();
    let expires_at = now + ttl;
    let claims = Claims {
        cr: cr.id.clone(),
        commit: commit.clone(),
        artifact: artifact.clone(),
        approver,
        iat: now.timestamp(),
        exp: expires_at.timestamp(),
        nonce: hex::encode(rand::random::<[u8; 16]>()),
    };
    let key = secrets::approval_key(&state.config.data_root()).map_err(ApiError::internal)?;
    let token = encode(&key, &claims);
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO approvals (nonce, change_request_id, commit_sha, artifact_hash, approved_by, expires_at)
         VALUES ($1, $2, $3, $4, $5, to_timestamp($6))",
    )
    .bind(&claims.nonce)
    .bind(&claims.cr)
    .bind(&claims.commit)
    .bind(&claims.artifact)
    .bind(approver)
    .bind(claims.exp as f64)
    .execute(&mut *tx)
    .await?;
    if cr.status == "open" {
        change_requests::set_status(&mut tx, &cr.id, "approved").await?;
    } else if cr.status == "ready" {
        crate::agent::approved_in_tx(&mut tx, &cr.id, approver).await?;
    }
    audit::record(
        &mut *tx,
        Some(approver),
        "release.approve",
        Some(&cr.id),
        json!({ "commit": commit, "artifact": artifact, "expires_at": expires_at, "purges": purges }),
    )
    .await?;
    tx.commit().await?;
    Ok(Minted {
        token,
        expires_at,
        change_request_id: cr.id,
        commit_sha: commit,
        artifact_hash: artifact,
    })
}

fn encode(key: &[u8], claims: &Claims) -> String {
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).expect("claims serialise"));
    let signed = format!("{PREFIX}.{payload}");
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(signed.as_bytes());
    format!(
        "{signed}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    )
}

/// Checks a token's signature and expiry and returns its claims. Doesn't
/// consume it: [`consume`] does, in the deployer's transaction.
pub fn verify(key: &[u8], token: &str, now: DateTime<Utc>) -> ApiResult<Claims> {
    let mut parts = token.trim().split('.');
    let (Some(prefix), Some(payload), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(invalid("That isn't an approval token."));
    };
    if prefix != PREFIX {
        return Err(invalid("That isn't an approval token."));
    }
    let sig = URL_SAFE_NO_PAD
        .decode(sig)
        .map_err(|_| invalid("The approval token's signature is malformed."))?;
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(format!("{prefix}.{payload}").as_bytes());
    mac.verify_slice(&sig)
        .map_err(|_| invalid("The approval token wasn't issued by this site."))?;
    let claims: Claims = URL_SAFE_NO_PAD
        .decode(payload)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| invalid("The approval token is malformed."))?;
    if claims.exp <= now.timestamp() {
        return Err(invalid(
            "The approval has expired. Approve the change again.",
        ));
    }
    Ok(claims)
}

/// Marks the token's approval used, inside the deployer's transaction. Fails
/// when it was already used, has expired, or doesn't match what was approved.
pub async fn consume(conn: &mut sqlx::PgConnection, claims: &Claims) -> ApiResult<()> {
    let done = sqlx::query(
        "UPDATE approvals SET used_at = now()
          WHERE nonce = $1 AND used_at IS NULL AND expires_at > now()
            AND change_request_id = $2 AND commit_sha = $3 AND artifact_hash = $4
            AND approved_by = $5",
    )
    .bind(&claims.nonce)
    .bind(&claims.cr)
    .bind(&claims.commit)
    .bind(&claims.artifact)
    .bind(claims.approver)
    .execute(&mut *conn)
    .await?;
    if done.rows_affected() != 1 {
        return Err(invalid(
            "This approval was already used or has expired. Approve the change again.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims(exp: i64) -> Claims {
        Claims {
            cr: "cr_1".into(),
            commit: "abcdef0".into(),
            artifact: "00".repeat(32),
            approver: Uuid::nil(),
            iat: 0,
            exp,
            nonce: "n".into(),
        }
    }

    #[test]
    fn round_trip_and_tamper() {
        let key = [7u8; 32];
        let now = Utc::now();
        let c = claims(now.timestamp() + 60);
        let token = encode(&key, &c);
        assert_eq!(verify(&key, &token, now).unwrap(), c);
        // Another key.
        assert!(verify(&[8u8; 32], &token, now).is_err());
        // A changed payload with the old signature.
        let mut other = c.clone();
        other.commit = "1234567".into();
        let forged = encode(&key, &other);
        let (head, _) = forged.rsplit_once('.').unwrap();
        let (_, sig) = token.rsplit_once('.').unwrap();
        assert!(verify(&key, &format!("{head}.{sig}"), now).is_err());
        // Expired.
        assert!(verify(&key, &encode(&key, &claims(now.timestamp() - 1)), now).is_err());
        // Garbage.
        for bad in ["", "wra1", "wra1.a.b.c", "jwt.a.b"] {
            assert!(verify(&key, bad, now).is_err(), "{bad}");
        }
    }
}
