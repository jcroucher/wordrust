//! Public account endpoints (no session needed), all rate-limited per client
//! IP and, where there's an address, per address (E02-06):
//!
//! - `GET /auth/options`: what the login page may offer (`registration`).
//! - `POST /auth/password-reset {email}`: always 202 (E02-07).
//! - `POST /auth/password-reset/confirm {token, password}`: sets the password
//!   from a reset or invitation link and signs out every session.
//! - `GET /auth/register`: a time-trap form token; 404 when registration is off.
//! - `POST /auth/register {email, password, display_name, form_token, website}`:
//!   always 202 when registration is on (E02-08). `website` is the honeypot.
//! - `POST /auth/verify-email {token}`.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::JsonBody;
use crate::accounts::{self, Registration};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Reset requests per address per window, and per client IP.
pub const RESET_PER_EMAIL: u32 = 5;
pub const RESET_PER_IP: u32 = 10;
/// Token submissions (reset confirm, verify) per client IP per window.
pub const TOKEN_PER_IP: u32 = 20;
/// Registrations per client IP per window, and per address: re-registering
/// an unverified address sends a new link and cancels the older ones, so this
/// caps how often someone else can do that to a victim's pending sign-up.
pub const REGISTER_PER_IP: u32 = 10;
pub const REGISTER_PER_EMAIL: u32 = 3;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/auth/options", get(options))
        .route("/auth/password-reset", post(request_reset))
        .route("/auth/password-reset/confirm", post(confirm_reset))
        .route("/auth/register", get(register_form).post(register))
        .route("/auth/verify-email", post(verify_email))
}

type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

fn too_many() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "too_many_attempts",
        "Too many attempts. Try again in 15 minutes.",
    )
}

/// Reserves one attempt under `prefix` for the client IP (when the IP limit
/// is on, as for login) and, if given, for `address`. These go to the account
/// limiter, never the login one: a flood of reset requests for made-up
/// addresses must not crowd out login lockout keys.
fn limit(
    state: &AppState,
    peer: &Peer,
    prefix: &str,
    per_ip: u32,
    address: Option<(&str, u32)>,
) -> ApiResult<()> {
    let limiter = &state.account_limiter;
    if limiter.ip_limit().is_some()
        && let Some(Extension(ConnectInfo(addr))) = peer
        && !limiter.try_begin(&format!("{prefix}-ip:{}", addr.ip()), per_ip)
    {
        return Err(too_many());
    }
    if let Some((address, max)) = address
        && !limiter.try_begin(&format!("{prefix}:{}", address.trim().to_lowercase()), max)
    {
        return Err(too_many());
    }
    Ok(())
}

fn parse<T: serde::de::DeserializeOwned>(
    body: serde_json::Map<String, Value>,
    message: &str,
) -> ApiResult<T> {
    serde_json::from_value(Value::Object(body)).map_err(|_| ApiError::bad_request(message))
}

async fn options(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let registration = accounts::registration_enabled(&state.pool).await?;
    Ok(Json(json!({ "registration": registration })))
}

#[derive(Deserialize)]
struct ResetRequest {
    email: String,
}

async fn request_reset(
    State(state): State<AppState>,
    peer: Peer,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let body: ResetRequest = parse(body, "Send an email address.")?;
    limit(
        &state,
        &peer,
        "reset",
        RESET_PER_IP,
        Some((&body.email, RESET_PER_EMAIL)),
    )?;
    accounts::request_reset(&state, &body.email).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "message": "If that address has an account, we've sent it a link to reset the password."
        })),
    ))
}

#[derive(Deserialize)]
struct ResetConfirm {
    token: String,
    password: String,
}

async fn confirm_reset(
    State(state): State<AppState>,
    peer: Peer,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let body: ResetConfirm = parse(body, "Send the token and a new password.")?;
    limit(&state, &peer, "token", TOKEN_PER_IP, None)?;
    let user = accounts::confirm_reset(&state, &body.token, &body.password).await?;
    Ok(Json(json!({ "email": user.email })))
}

async fn require_registration(state: &AppState) -> ApiResult<()> {
    if accounts::registration_enabled(&state.pool).await? {
        Ok(())
    } else {
        Err(ApiError::not_found())
    }
}

async fn register_form(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    require_registration(&state).await?;
    let key = accounts::form_key(&state).map_err(ApiError::internal)?;
    let token = accounts::form_token(&key, chrono::Utc::now().timestamp());
    Ok(Json(json!({ "form_token": token })))
}

#[derive(Deserialize)]
struct RegisterBody {
    email: String,
    password: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    form_token: String,
    /// The honeypot: hidden from people, filled in by naive bots.
    #[serde(default)]
    website: String,
}

async fn register(
    State(state): State<AppState>,
    peer: Peer,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_registration(&state).await?;
    let body: RegisterBody = parse(body, "Send an email address and a password.")?;
    limit(&state, &peer, "register", REGISTER_PER_IP, None)?;
    let accepted = (
        StatusCode::ACCEPTED,
        Json(json!({
            "message": "Check your inbox: we've sent a link to confirm your email address."
        })),
    );
    let key = accounts::form_key(&state).map_err(ApiError::internal)?;
    let trapped = !body.website.trim().is_empty()
        || !accounts::form_token_ok(&key, &body.form_token, chrono::Utc::now().timestamp());
    if trapped {
        // Silently: a bot learns nothing from the answer.
        tracing::info!("registration dropped by the honeypot or time trap");
        return Ok(accepted);
    }
    // Invalid input is refused before the address budget is touched, so junk
    // requests can't use it up.
    crate::users::check_password(&body.password)?;
    if !crate::email::valid_address(body.email.trim()) {
        return Err(ApiError::field("email", "Enter a valid email address."));
    }
    // Per address, counted only for valid requests that passed the traps. Over the
    // limit the answer is the same 202 and nothing is sent: no visible lockout
    // of the address, no hint whether it has an account, and its owner still
    // holds the newest link.
    let address_key = format!("register:{}", body.email.trim().to_lowercase());
    if !state
        .account_limiter
        .try_begin(&address_key, REGISTER_PER_EMAIL)
    {
        tracing::info!("registration for an address over its limit dropped");
        return Ok(accepted);
    }
    accounts::register(
        &state,
        Registration {
            email: &body.email,
            display_name: &body.display_name,
            password: &body.password,
        },
    )
    .await?;
    Ok(accepted)
}

#[derive(Deserialize)]
struct VerifyBody {
    token: String,
}

async fn verify_email(
    State(state): State<AppState>,
    peer: Peer,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let body: VerifyBody = parse(body, "Send the token.")?;
    limit(&state, &peer, "token", TOKEN_PER_IP, None)?;
    let user = accounts::verify_email(&state, &body.token).await?;
    Ok(Json(json!({ "email": user.email })))
}
