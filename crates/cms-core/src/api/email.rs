//! Email settings, test-send and the delivery log (E09b-01, E09b-04). Admins only.
//!
//! - `GET /email/settings`: the effective transport and the SMTP settings
//!   (the password only as set/unset).
//! - `PATCH /email/settings {transport}`: `capture` or `smtp`. Choosing
//!   `smtp` sends to real recipients, so it needs a fresh step-up.
//! - `POST /email/test {to?}`: sends `core.test` now (default: to yourself)
//!   and reports the transport's error readably.
//! - `GET /emails?status=&limit=`: the delivery log, recipients masked.
//! - `GET /emails/{id}`: one email in full, except that an email queued with
//!   secret values (a single-use account link) never shows its body
//!   (`body_redacted: true`); the link is never in `data`.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::JsonBody;
use crate::audit;
use crate::auth::step_up::require_step_up;
use crate::auth::{AuthUser, Role};
use crate::email::{self, TRANSPORT_SETTING};
use crate::error::{ApiError, ApiResult};
use crate::settings;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/email/settings", get(get_settings).patch(set_settings))
        .route("/email/test", post(test_send))
        .route("/emails", get(log))
        .route("/emails/{id}", get(one))
}

fn require_admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden("Only admins can manage email."))
    }
}

async fn describe(state: &AppState) -> ApiResult<Value> {
    let cfg = &state.config.email;
    let setting = settings::get(&state.pool, TRANSPORT_SETTING)
        .await?
        .and_then(|v| v.as_str().map(str::to_string));
    let forced = state.email_capture_only() || cfg.capture_only;
    let selected = setting.clone().unwrap_or_else(|| cfg.transport.clone());
    Ok(json!({
        "transport": if forced { "capture" } else { selected.as_str() },
        "selected": selected,
        "configured": cfg.transport,
        "capture_only": forced,
        "smtp": {
            "host": cfg.smtp_host,
            "port": cfg.smtp_port,
            "tls": cfg.smtp_tls,
            "username": cfg.smtp_username,
            "password_set": cfg.smtp_password.is_some(),
            "from": cfg.from,
        },
    }))
}

async fn get_settings(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    Ok(Json(describe(&state).await?))
}

#[derive(Deserialize)]
struct SettingsBody {
    transport: String,
}

async fn set_settings(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let body: SettingsBody = serde_json::from_value(Value::Object(body))
        .map_err(|_| ApiError::bad_request("Send a transport."))?;
    match body.transport.as_str() {
        "capture" => {}
        "smtp" => {
            // Real recipients from here on: always a human with step-up (§10.7).
            require_step_up(&user)?;
            email::smtp::SmtpMailer::from_config(&state.config.email, state.config.base())
                .map_err(|e| ApiError::field("transport", e))?;
        }
        _ => return Err(ApiError::field("transport", "Choose capture or smtp.")),
    }
    settings::set(&state.pool, TRANSPORT_SETTING, &json!(body.transport)).await?;
    audit::record(
        &state.pool,
        Some(user.id),
        "email.transport_changed",
        None,
        json!({ "transport": body.transport }),
    )
    .await?;
    Ok(Json(describe(&state).await?))
}

#[derive(Deserialize)]
struct TestBody {
    to: Option<String>,
}

async fn test_send(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let body: TestBody = serde_json::from_value(Value::Object(body))
        .map_err(|_| ApiError::bad_request("Send an optional `to` address."))?;
    let to = body.to.unwrap_or_else(|| user.email.clone());
    if !email::valid_address(to.trim()) {
        return Err(ApiError::field("to", "Enter a valid email address."));
    }
    let sent_by = if user.display_name.is_empty() {
        user.email.clone()
    } else {
        user.display_name.clone()
    };
    let result = email::send_now(&state, "core.test", &to, &json!({ "sent_by": sent_by })).await;
    audit::record(
        &state.pool,
        Some(user.id),
        "email.test_sent",
        None,
        json!({ "ok": result.is_ok() }),
    )
    .await?;
    match result {
        Ok(e) => Ok(Json(json!({
            "id": e.id, "status": e.status, "transport": e.transport,
        }))),
        Err(message) => Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "send_failed",
            message,
        )),
    }
}

#[derive(Deserialize)]
struct LogQuery {
    status: Option<String>,
    limit: Option<i64>,
}

async fn log(
    user: AuthUser,
    State(state): State<AppState>,
    Query(q): Query<LogQuery>,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let status = q.status.as_deref().filter(|s| !s.is_empty());
    let items = email::log(&state.pool, status, q.limit.unwrap_or(100)).await?;
    Ok(Json(json!({ "items": items })))
}

async fn one(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let id = id.parse().map_err(|_| ApiError::not_found())?;
    let e = email::find(&state.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let redacted = e.carried_secret();
    let mut body = json!(e.without_secrets());
    body["body_redacted"] = json!(redacted);
    Ok(Json(body))
}
