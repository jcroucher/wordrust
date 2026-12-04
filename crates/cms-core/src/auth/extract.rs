//! The `AuthUser` extractor: resolves the session cookie and, for unsafe methods,
//! checks the `X-CSRF-Token` header against the session's token.
//!
//! Only active accounts resolve (deactivated ones lost their sessions anyway).
//! Subscribers (registered members, E02-08) resolve only on the routes meant
//! for them: `/auth/*`, `/commands/*` and `/queries/*`; elsewhere they get a
//! 403, so no admin endpoint has to remember to refuse them.

use axum::extract::{FromRequestParts, OptionalFromRequestParts, OriginalUri};
use axum::http::request::Parts;
use axum::http::{Method, header};
use serde::Serialize;
use uuid::Uuid;

use super::Role;
use super::session::{token_from_cookie_header, token_id};
use crate::error::ApiError;
use crate::state::AppState;

pub const CSRF_HEADER: &str = "x-csrf-token";

#[derive(Debug, Clone, Serialize)]
pub struct AuthUser {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub role: Role,
    #[serde(skip)]
    pub csrf_token: String,
    /// The session's id (the SHA-256 of its cookie token).
    #[serde(skip)]
    pub session_id: String,
    /// When this session last re-entered its password (E02-04).
    #[serde(skip)]
    pub stepped_up_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token = parts
            .headers
            .get(header::COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(token_from_cookie_header)
            .ok_or_else(ApiError::unauthorized)?;
        type Row = (
            Uuid,
            String,
            String,
            String,
            String,
            String,
            Option<chrono::DateTime<chrono::Utc>>,
        );
        let row: Option<Row> = sqlx::query_as(
            "SELECT u.id, u.email, u.display_name, u.role, s.csrf_token, s.id, s.stepped_up_at
               FROM sessions s JOIN users u ON u.id = s.user_id
              WHERE s.id = $1 AND s.expires_at > now() AND u.status = 'active'",
        )
        .bind(token_id(token))
        .fetch_optional(&state.pool)
        .await?;
        let (id, email, display_name, role, csrf_token, session_id, stepped_up_at) =
            row.ok_or_else(ApiError::unauthorized)?;
        let role = Role::parse(&role).ok_or_else(|| ApiError::internal("unknown role in users"))?;
        if !role.is_staff() && !member_route(parts) {
            return Err(ApiError::forbidden(
                "Your account can't use the admin or its API.",
            ));
        }
        if !is_safe(&parts.method) {
            let sent = parts
                .headers
                .get(CSRF_HEADER)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if !constant_time_eq(sent.as_bytes(), csrf_token.as_bytes()) {
                return Err(ApiError::forbidden(
                    "Missing or invalid CSRF token. Reload the page and try again.",
                ));
            }
        }
        Ok(AuthUser {
            id,
            email,
            display_name,
            role,
            csrf_token,
            session_id,
            stepped_up_at,
        })
    }
}

/// `Option<AuthUser>`: `None` for visitors without a valid session (no cookie, or
/// an expired one). A valid session still needs the CSRF header on unsafe methods.
impl OptionalFromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Option<Self>, ApiError> {
        match <AuthUser as FromRequestParts<AppState>>::from_request_parts(parts, state).await {
            Ok(user) => Ok(Some(user)),
            Err(e) if e.status == axum::http::StatusCode::UNAUTHORIZED => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// Whether the request is for a route subscribers may use.
fn member_route(parts: &Parts) -> bool {
    let path = parts
        .extensions
        .get::<OriginalUri>()
        .map_or_else(|| parts.uri.path(), |u| u.0.path());
    let path = path.strip_prefix("/api/v1").unwrap_or(path);
    ["/auth/", "/commands/", "/queries/"]
        .iter()
        .any(|p| path.starts_with(p))
}

fn is_safe(m: &Method) -> bool {
    matches!(*m, Method::GET | Method::HEAD | Method::OPTIONS)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ct_eq() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(!constant_time_eq(b"", b"a"));
    }
}
