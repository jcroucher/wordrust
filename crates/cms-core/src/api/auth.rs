//! `POST /auth/login`, `POST /auth/logout`, `GET /auth/me`.

use std::net::SocketAddr;

use axum::Extension;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use super::JsonBody;
use crate::audit;
use crate::auth::limiter::MAX_FAILURES;
use crate::auth::{AuthUser, password, session, step_up};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::users;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/auth/step-up", post(step_up))
}

#[derive(Deserialize)]
struct Login {
    email: String,
    password: String,
}

async fn login(
    State(state): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    JsonBody(body): JsonBody,
) -> ApiResult<Response> {
    let body: Login = serde_json::from_value(serde_json::Value::Object(body))
        .map_err(|_| ApiError::bad_request("Send an email and a password."))?;
    let key = body.email.trim().to_lowercase();
    // Behind a reverse proxy every request shares the proxy's address, so the IP
    // limit is only as good as the deployment; the per-email limit always applies.
    let limiter = &state.login_limiter;
    let ip_limit = limiter.ip_limit();
    let ip_key = peer
        .filter(|_| ip_limit.is_some())
        .map(|Extension(ConnectInfo(addr))| format!("ip:{}", addr.ip()));
    let ip_ok = match (ip_key.as_deref(), ip_limit) {
        (Some(k), Some(max)) => limiter.try_begin(k, max),
        _ => true,
    };
    let email_ok = ip_ok && limiter.try_begin(&key, MAX_FAILURES);
    if !email_ok {
        if ip_ok && let Some(k) = ip_key.as_deref() {
            limiter.release(k);
        }
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "Too many failed attempts. Try again in 15 minutes.",
        ));
    }
    let user = users::find_by_email(&state.pool, &key).await?;
    let stored = user.as_ref().and_then(|u| u.password_hash.clone());
    let ok = {
        let pw = body.password.clone();
        let hash = stored
            .clone()
            .unwrap_or_else(|| password::dummy_hash().to_string());
        tokio::task::spawn_blocking(move || password::check(&pw, &hash))
            .await
            .map_err(ApiError::internal)?
    };
    // A deactivated account answers like a wrong password: the response
    // never says which accounts exist (E02-06).
    let (Some(user), true, true) = (user, stored.is_some(), ok != password::Check::Mismatch) else {
        return Err(invalid_credentials());
    };
    if user.status == "deactivated" {
        return Err(invalid_credentials());
    }
    if user.status == "unverified" {
        // Only after the right password, so this reveals nothing new.
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "email_unverified",
            "Confirm your email address first: use the link we sent you.",
        ));
    }
    limiter.reset(&key);
    if let Some(k) = ip_key.as_deref() {
        limiter.release(k);
    }
    // An account imported from WordPress: its hash becomes argon2id now (E02-10).
    if ok == password::Check::MatchRehash
        && let Some(old) = stored.as_deref()
        && password::rehash(&state.pool, user.id, &body.password, old)
            .await
            .map_err(ApiError::internal)?
    {
        audit::record(
            &state.pool,
            Some(user.id),
            "auth.password_rehashed",
            None,
            json!({ "from": "wordpress" }),
        )
        .await?;
    }
    let new = session::create(&state.pool, user.id).await?;
    audit::record(&state.pool, Some(user.id), "auth.login", None, json!({})).await?;
    let mut headers = HeaderMap::new();
    let cookie = session::cookie(&new.token, state.config.secure_cookies());
    headers.insert(
        header::SET_COOKIE,
        cookie.parse().map_err(ApiError::internal)?,
    );
    let body = json!({ "user": user, "csrf_token": new.csrf_token });
    Ok((headers, Json(body)).into_response())
}

fn invalid_credentials() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "invalid_credentials",
        "That email and password don't match an account.",
    )
}

async fn logout(
    user: AuthUser,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    if let Some(token) = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(session::token_from_cookie_header)
    {
        session::destroy(&state.pool, token).await?;
    }
    audit::record(&state.pool, Some(user.id), "auth.logout", None, json!({})).await?;
    let cookie = session::clear_cookie(state.config.secure_cookies());
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

async fn me(user: AuthUser) -> Json<serde_json::Value> {
    let csrf = user.csrf_token.clone();
    let until = step_up::stepped_up_until(&user);
    Json(json!({ "user": user, "csrf_token": csrf, "stepped_up_until": until }))
}

#[derive(Deserialize)]
struct StepUp {
    password: String,
}

/// `POST /auth/step-up {password}`: re-enter the password to approve, deploy or
/// roll back for the next five minutes (E02-04).
async fn step_up(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<serde_json::Value>> {
    let body: StepUp = serde_json::from_value(serde_json::Value::Object(body))
        .map_err(|_| ApiError::field("password", "Enter your password."))?;
    let until = step_up::step_up(&state, &user, &body.password).await?;
    Ok(Json(json!({ "stepped_up_until": until })))
}
