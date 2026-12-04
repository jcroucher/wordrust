//! `POST /forms/{slug}`: a visitor's submission ([`super::submit`]).
//!
//! The body is `application/x-www-form-urlencoded`, or `multipart/form-data`
//! when the form has a file. Answers:
//!
//! - with `Accept: application/json`: `{ok, message, errors?}`, 200 or 422
//!   (429 when rate-limited);
//! - otherwise a 303 back to the form's page ([`super::RETURN`], a local
//!   path) at `#form-<slug>-sent` or `#form-<slug>-invalid`, which the
//!   theme's form section shows with `:target` (no script needed).
//!
//! A spam trap gets exactly the success answer.

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use chrono::Utc;
use serde_json::json;

use super::{Incoming, MAX_FILE_BYTES, Outcome, RETURN};
use crate::state::AppState;

/// Requests a form takes a minute, from everyone, per submission it may
/// store: the cheap cap in front of parsing.
const REQUESTS_PER_STORED: u32 = 20;
/// Urlencoded bodies are small.
const FORM_BODY_LIMIT: usize = 256 * 1024;
/// Values per submission.
const MAX_VALUES: usize = 200;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/forms/{slug}", post(submit))
        // A multipart body may carry a few files.
        .layer(DefaultBodyLimit::max(
            3 * MAX_FILE_BYTES as usize + FORM_BODY_LIMIT,
        ))
}

fn wants_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json"))
}

/// A local path to return to: `/…`, never `//host` or `/\host`.
fn return_path(p: Option<&str>) -> String {
    match p {
        Some(p)
            if p.starts_with('/')
                && !p.starts_with("//")
                && !p.starts_with("/\\")
                && p.len() <= 2000
                && !p.chars().any(|c| c.is_control() || c == '\\' || c == '#') =>
        {
            p.to_string()
        }
        _ => "/".to_string(),
    }
}

fn no_store(mut res: Response) -> Response {
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn answer(json: bool, status: StatusCode, body: serde_json::Value, to: &str) -> Response {
    no_store(if json {
        (status, axum::Json(body)).into_response()
    } else {
        let mut res = StatusCode::SEE_OTHER.into_response();
        if let Ok(v) = HeaderValue::from_str(to) {
            res.headers_mut().insert(header::LOCATION, v);
        }
        res
    })
}

/// Reads the body: multipart only for a form with file fields, and then at
/// most `file_bytes` of files and [`FORM_BODY_LIMIT`] of values.
async fn read(req: Request, inc: &mut Incoming, file_bytes: u64) -> Result<(), StatusCode> {
    let multipart = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.starts_with("multipart/form-data"));
    let mut count = 0;
    if multipart && file_bytes == 0 {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    if multipart {
        let (mut files_total, mut values_total) = (0u64, 0usize);
        let mut mp = Multipart::from_request(req, &())
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        while let Some(mut field) = mp.next_field().await.map_err(|_| StatusCode::BAD_REQUEST)? {
            count += 1;
            if count > MAX_VALUES {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            let name = field.name().unwrap_or_default().to_string();
            let file = field.file_name().map(str::to_string);
            // Read in chunks, stopping as soon as a cap is passed.
            let mut bytes = Vec::new();
            while let Some(chunk) = field.chunk().await.map_err(|_| StatusCode::BAD_REQUEST)? {
                let over = if file.is_some() {
                    files_total += chunk.len() as u64;
                    files_total > file_bytes
                } else {
                    values_total += chunk.len();
                    values_total > FORM_BODY_LIMIT
                };
                if over {
                    return Err(StatusCode::PAYLOAD_TOO_LARGE);
                }
                bytes.extend_from_slice(&chunk);
            }
            match file {
                Some(file) => inc.files.push((name, file, bytes)),
                None => {
                    let text = String::from_utf8(bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
                    inc.values.entry(name).or_default().push(text);
                }
            }
        }
    } else {
        let body = Bytes::from_request(req, &())
            .await
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
        if body.len() > FORM_BODY_LIMIT {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        for (k, v) in url::form_urlencoded::parse(&body) {
            count += 1;
            if count > MAX_VALUES {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            inc.values
                .entry(k.into_owned())
                .or_default()
                .push(v.into_owned());
        }
    }
    Ok(())
}

fn too_many(retry: u64) -> Response {
    let mut res = no_store(
        (
            StatusCode::TOO_MANY_REQUESTS,
            axum::Json(json!({ "ok": false, "message": "Too many submissions. Please try again in a minute." })),
        )
            .into_response(),
    );
    res.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(retry));
    res
}

fn form_rate() -> Option<u32> {
    let n = std::env::var("CMS_FORM_RATE")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(super::DEFAULT_RATE);
    (n > 0).then_some(n)
}

async fn submit(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    req: Request,
) -> Response {
    let json = wants_json(req.headers());
    let ip = peer.map(|axum::Extension(axum::extract::ConnectInfo(a))| a.ip());
    // Per address, like the token endpoint; off where a proxy hides
    // addresses (`CMS_LOGIN_IP_LIMIT=0`), since every visitor would share one.
    let by_address = state.login_limiter.ip_limit().is_some() && ip.is_some();
    if by_address
        && let Some(ip) = ip
        && let Err(retry) = state
            .form_rate_limiter
            .check(&crate::auth::rate::address_key(ip), form_rate())
    {
        return too_many(retry);
    }
    let form = match super::find_by_slug(&state.pool, &slug).await {
        Ok(Some(f)) => f,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return crate::error::ApiError::from(e).into_response(),
    };
    // Before reading the body:
    // - a form over its cap of stored submissions refuses everything, trapped
    //   or not, so the 429 can't tell a bot it got past the traps;
    // - where addresses are hidden (so the per-address limit above is off),
    //   a looser cap on all requests to the form keeps a flood from costing
    //   a parse each. It's address-blind, so a flood can hold the form for
    //   a minute [I]; where addresses are known it isn't applied, and no one
    //   client can lock a form for everyone.
    if let Err(retry) = state
        .form_rate_limiter
        .peek(&super::cap_key(&form), super::site_rate())
    {
        return too_many(retry);
    }
    if !by_address
        && let Err(retry) = state.form_rate_limiter.check(
            &format!("form-requests:{}", form.id),
            super::site_rate().map(|n| n.saturating_mul(REQUESTS_PER_STORED)),
        )
    {
        return too_many(retry);
    }
    let page_url = req
        .headers()
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut inc = Incoming {
        ip,
        page_url,
        ..Incoming::default()
    };
    let file_bytes: u64 = form
        .fields
        .iter()
        .filter(|f| f.kind == "file")
        .map(|f| f.max_bytes.unwrap_or(MAX_FILE_BYTES).min(MAX_FILE_BYTES))
        .sum();
    if let Err(status) = read(req, &mut inc, file_bytes).await {
        return status.into_response();
    }
    let back = return_path(
        inc.values
            .get(RETURN)
            .and_then(|v| v.first())
            .map(String::as_str),
    );
    let sent = json!({ "ok": true, "message": form.messages.sent });
    let sent_to = format!("{back}#form-{slug}-sent");
    match super::submit(&state, &form, &inc, Utc::now()).await {
        Ok(Outcome::Stored(_)) => answer(json, StatusCode::OK, sent, &sent_to),
        Ok(Outcome::Trapped(trap)) => {
            tracing::info!(form = %slug, trap, "form submission refused by a spam trap");
            answer(json, StatusCode::OK, sent, &sent_to)
        }
        Ok(Outcome::Limited(retry)) => too_many(retry),
        Ok(Outcome::Invalid(errors)) => answer(
            json,
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "ok": false, "message": form.messages.invalid, "errors": errors }),
            &format!("{back}#form-{slug}-invalid"),
        ),
        Err(e) => e.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_return_paths() {
        assert_eq!(return_path(Some("/contact/")), "/contact/");
        for bad in [
            "//evil.example",
            "/\\evil.example",
            "https://evil.example/",
            "/a#b",
            "/a\nb",
        ] {
            assert_eq!(return_path(Some(bad)), "/", "{bad}");
        }
        assert_eq!(return_path(None), "/");
    }

    #[test]
    fn json_is_asked_for() {
        let mut h = HeaderMap::new();
        assert!(!wants_json(&h));
        h.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
        assert!(wants_json(&h));
    }
}
