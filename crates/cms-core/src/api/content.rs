//! The content REST API (E04-12): `wp/v2`-like CRUD for every content type of
//! the active release, at `/api/v1/content/{type}`, described by the OpenAPI
//! document at `/api/v1/openapi.json` (built from the type registry, so it
//! follows releases without a rebuild).
//!
//! Three kinds of caller:
//! - **Visitors** (no credentials): `GET` only, and only public items.
//! - **Session** (the admin's cookie): every status; unsafe methods need the
//!   `X-CSRF-Token` header, as everywhere under `/api/v1`.
//! - **Personal access token** (`Authorization: Bearer wrpat_…`, the MCP
//!   tokens): `content:read` to read every status, `content:write` to create,
//!   edit and trash drafts, and `content:publish` to make content public or
//!   change public content. A token acts with its effective role, so the
//!   objects service's role checks apply exactly as for the session.
//!
//! Every branch calls the same objects functions as the admin API and MCP.

use axum::extract::{FromRequestParts, OptionalFromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::mcp::tokens::{self, Principal, Refused, Scope};
use crate::objects::rest::{RestQuery, Visibility, list_rest};
use crate::objects::{self, Actor};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/content/{type_id}", get(list).post(create))
        .route(
            "/content/{type_id}/{id}",
            get(read).patch(update).delete(trash),
        )
        .route("/openapi.json", get(openapi))
}

/// The caller of a content request.
pub enum Caller {
    Visitor,
    Session(Actor),
    Token(Principal),
}

impl Caller {
    fn actor(&self) -> Option<Actor> {
        match self {
            Caller::Visitor => None,
            Caller::Session(a) => Some(*a),
            Caller::Token(p) => Some(p.actor()),
        }
    }

    /// The scope check for tokens; sessions pass.
    fn require(&self, scope: Scope) -> ApiResult<()> {
        match self {
            Caller::Token(p) if !p.has(scope) => Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "insufficient_scope",
                format!("This token lacks the {} scope.", scope.as_str()),
            )),
            _ => Ok(()),
        }
    }

    /// Who may write: a session, or a token with `content:write`.
    fn writer(&self) -> ApiResult<Actor> {
        let actor = self.actor().ok_or_else(ApiError::unauthorized)?;
        self.require(Scope::ContentWrite)?;
        Ok(actor)
    }

    /// Staff read every status; a token needs `content:read` for that.
    fn visibility(&self) -> ApiResult<Visibility> {
        match self {
            Caller::Visitor => Ok(Visibility::Public),
            Caller::Session(_) => Ok(Visibility::Staff),
            Caller::Token(_) => {
                self.require(Scope::ContentRead)?;
                Ok(Visibility::Staff)
            }
        }
    }
}

fn bearer(parts: &Parts) -> Option<&str> {
    let v = parts.headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = v.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
}

/// Failed bearer attempts are limited per client address, as for MCP.
fn failure_key(parts: &Parts) -> String {
    let ip = parts
        .extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|axum::extract::ConnectInfo(a)| a.ip().to_string())
        .unwrap_or_else(|| "unknown".into());
    format!("rest-ip:{ip}")
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        // A bearer token wins over a cookie: it isn't ambient, so it needs no CSRF check.
        if let Some(token) = bearer(parts).map(str::to_string) {
            let key = failure_key(parts);
            let limit = state.login_limiter.ip_limit();
            if let Some(max) = limit
                && state.login_limiter.exhausted(&key, max)
            {
                return Err(ApiError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "too_many_attempts",
                    "Too many failed attempts. Try again in 15 minutes.",
                )
                .into_response());
            }
            return match tokens::authenticate(&state.pool, &token).await {
                Ok(Ok(p)) => Ok(Caller::Token(p)),
                Ok(Err(Refused::Invalid)) => {
                    if let Some(max) = limit {
                        state.login_limiter.try_begin(&key, max);
                    }
                    let mut res = ApiError::new(
                        StatusCode::UNAUTHORIZED,
                        "invalid_token",
                        "The token is unknown, revoked or expired.",
                    )
                    .into_response();
                    res.headers_mut().insert(
                        header::WWW_AUTHENTICATE,
                        HeaderValue::from_static("Bearer error=\"invalid_token\""),
                    );
                    Err(res)
                }
                Err(e) => Err(e.into_response()),
            };
        }
        match <AuthUser as OptionalFromRequestParts<AppState>>::from_request_parts(parts, state)
            .await
        {
            Ok(Some(user)) => Ok(Caller::Session(Actor::from(&user))),
            Ok(None) => Ok(Caller::Visitor),
            Err(e) => Err(e.into_response()),
        }
    }
}

/// Whether a write's input makes the item public (or scheduled).
fn needs_publish(body: &Map<String, Value>) -> bool {
    matches!(
        body.get("status").and_then(Value::as_str),
        Some("published" | "scheduled")
    )
}

/// Whether an item is public or scheduled to become public.
fn is_live(item: &Value) -> bool {
    matches!(item["status"].as_str(), Some("published" | "scheduled"))
}

async fn list(
    caller: Caller,
    State(state): State<AppState>,
    Path(type_id): Path<String>,
    Query(query): Query<RestQuery>,
) -> ApiResult<Json<Value>> {
    let visibility = caller.visibility()?;
    if visibility == Visibility::Public {
        publicly_readable(&state, &type_id)?;
    }
    let page = list_rest(&state, &type_id, &query, visibility).await?;
    Ok(Json(json!(page)))
}

async fn read(
    caller: Caller,
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, Uuid)>,
) -> ApiResult<Json<Value>> {
    match caller.visibility()? {
        Visibility::Staff => Ok(Json(objects::get(&state, &type_id, id).await?)),
        Visibility::Public => {
            publicly_readable(&state, &type_id)?;
            objects::get_public(&state, &type_id, id).await?
        }
        .map(Json)
        .ok_or_else(ApiError::not_found),
    }
}

/// Visitors only reach types whose read permission is `public…` (as the
/// public search does); any other type is a 404 to them, published or not.
fn publicly_readable(state: &AppState, type_id: &str) -> ApiResult<()> {
    let ty = objects::content_type(state, type_id)?;
    if ty
        .permissions
        .get("read")
        .is_some_and(|r| r.split(':').next() == Some("public"))
    {
        Ok(())
    } else {
        Err(ApiError::not_found())
    }
}

async fn create(
    caller: Caller,
    State(state): State<AppState>,
    Path(type_id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let actor = caller.writer()?;
    if needs_publish(&body) {
        caller.require(Scope::ContentPublish)?;
    }
    let created = objects::create(&state, &actor, &type_id, &body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn update(
    caller: Caller,
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, Uuid)>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let actor = caller.writer()?;
    // Editing live content changes the public site, so for a token it needs
    // the publish scope as much as publishing does (the MCP rule).
    if matches!(caller, Caller::Token(_))
        && (needs_publish(&body) || is_live(&objects::get(&state, &type_id, id).await?))
    {
        caller.require(Scope::ContentPublish)?;
    }
    Ok(Json(
        objects::update(&state, &actor, &type_id, id, &body).await?,
    ))
}

async fn trash(
    caller: Caller,
    State(state): State<AppState>,
    Path((type_id, id)): Path<(String, Uuid)>,
) -> ApiResult<StatusCode> {
    let actor = caller.writer()?;
    if matches!(caller, Caller::Token(_)) && is_live(&objects::get(&state, &type_id, id).await?) {
        caller.require(Scope::ContentPublish)?;
    }
    objects::trash(&state, &actor, &type_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The OpenAPI 3.1 document for the active release. Public: it describes
/// types and endpoints, never content.
async fn openapi(State(state): State<AppState>) -> Json<Value> {
    Json(super::openapi::document(
        &state.types(),
        state.config.base(),
    ))
}
