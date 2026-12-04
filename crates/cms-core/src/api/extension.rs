//! Commands, queries and the registry over REST (E08-02, E08-03, E08-04), plus
//! the captured-email list for development (E09-07).
//!
//! - `POST /commands/{name}`: JSON in, JSON out. Optional `Idempotency-Key` header.
//! - `GET /queries/{name}?k=v` (string inputs) or `POST /queries/{name}` (JSON body).
//! - `GET /commands?type=<id>`: the admin actions the caller may run, with their
//!   input forms (E07-04); `type` keeps the ones shown on that type's screens.
//! - `GET /registry`: `.cms/registry.json` for the active release.
//! - `GET /dev/emails`: captured emails (admins only). The dev and e2e
//!   mailbox: a captured email's body, single-use links included, is shown
//!   only while capture is the effective transport; otherwise (and for sent
//!   or dead email) bodies that carried a secret are left out.
//!
//! Permissions are checked before any guest code runs, in
//! [`crate::extension::dispatch`] (shared with MCP). Module domain errors
//! become 422 with the module's code; traps become 500 and are logged with the
//! module's name.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::auth::{AuthUser, Role};
use crate::email;
use crate::error::{ApiError, ApiResult};
use crate::extension::dispatch;
use crate::extension::permission::Permission;
use crate::extension::registry::{CommandEntry, Registry};
use crate::objects::Actor;
use crate::state::AppState;

pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/commands", get(list_commands))
        .route("/commands/{name}", post(command))
        .route("/queries/{name}", get(query_get).post(query_post))
        .route("/registry", get(registry))
        .route("/dev/emails", get(emails))
}

/// Parses a JSON request body; an empty body is `null`.
fn json_input(body: &Bytes) -> ApiResult<Value> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(body).map_err(|e| ApiError::bad_request(format!("Invalid JSON: {e}")))
}

async fn command(
    State(state): State<AppState>,
    Path(name): Path<String>,
    user: Option<AuthUser>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let caller = user.as_ref().map(Actor::from);
    let entry = dispatch::command_entry(&state, &name, caller.as_ref())?;
    let input = json_input(&body)?;
    let key = headers
        .get(IDEMPOTENCY_HEADER)
        .map(|v| v.to_str().map(str::to_string))
        .transpose()
        .map_err(|_| ApiError::bad_request("The Idempotency-Key header must be text."))?;
    let result = dispatch::run_command(&state, &name, &entry, caller.as_ref(), key, input).await?;
    let mut res = (result.status, Json(result.body)).into_response();
    if result.replay {
        res.headers_mut().insert(
            "idempotent-replay",
            axum::http::HeaderValue::from_static("true"),
        );
    }
    Ok(res)
}

async fn query_get(
    State(state): State<AppState>,
    Path(name): Path<String>,
    user: Option<AuthUser>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let input = if params.is_empty() {
        Value::Null
    } else {
        Value::Object(
            params
                .into_iter()
                .map(|(k, v)| (k, Value::String(v)))
                .collect(),
        )
    };
    run_query(state, name, user, Ok(input)).await
}

async fn query_post(
    State(state): State<AppState>,
    Path(name): Path<String>,
    user: Option<AuthUser>,
    body: Bytes,
) -> ApiResult<Response> {
    run_query(state, name, user, json_input(&body)).await
}

/// `input` is parsed by the caller but only looked at after the permission
/// check, so an unauthorised caller learns nothing from a bad body.
async fn run_query(
    state: AppState,
    name: String,
    user: Option<AuthUser>,
    input: ApiResult<Value>,
) -> ApiResult<Response> {
    let caller = user.as_ref().map(Actor::from);
    let entry = dispatch::query_entry(&state, &name, caller.as_ref())?;
    let result = dispatch::run_query(&state, &name, &entry, caller.as_ref(), input?).await?;
    Ok((result.status, Json(result.body)).into_response())
}

#[derive(serde::Deserialize)]
struct CommandsQuery {
    #[serde(rename = "type")]
    type_id: Option<String>,
}

/// The screens a command appears on: the target type of each `ref` input
/// field (that field is prefilled with the object's id), or, with no `ref`
/// field, the owning module's types.
fn command_targets(registry: &Registry, entry: &CommandEntry) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    for (name, f) in &entry.fields {
        if f.ty == "ref"
            && let Some(to) = &f.to
            && !out.iter().any(|(t, _)| t == to)
        {
            out.push((to.clone(), Some(name.clone())));
        }
    }
    if out.is_empty()
        && let Some(m) = registry.manifests.iter().find(|m| m.id == entry.owner)
    {
        out.extend(m.provides.object_types.iter().map(|t| (t.clone(), None)));
    }
    out
}

/// Admin actions (E07-04). Commands the caller's role can't run are left out;
/// `POST /commands/{name}` refuses them as well.
async fn list_commands(
    user: AuthUser,
    State(state): State<AppState>,
    Query(q): Query<CommandsQuery>,
) -> Json<Value> {
    let registry = state.registry();
    let mut items = Vec::new();
    for (name, entry) in &registry.commands {
        if Permission::parse(&entry.permission)
            .check_role(Some(user.role))
            .is_err()
        {
            continue;
        }
        let targets = command_targets(&registry, entry);
        let target_field = match &q.type_id {
            Some(t) => match targets.iter().find(|(ty, _)| ty == t) {
                Some((_, field)) => field.clone(),
                None => continue,
            },
            None => None,
        };
        let fields: Vec<Value> = entry
            .fields
            .iter()
            .map(|(n, f)| {
                let mut v = json!(f);
                v["name"] = json!(n);
                v
            })
            .collect();
        items.push(json!({
            "name": name,
            "label": entry.label.clone().unwrap_or_else(|| name.clone()),
            "owner": entry.owner,
            "destructive": entry.destructive,
            "errors": entry.errors,
            "fields": fields,
            "targets": targets.iter().map(|(t, f)| json!({ "type": t, "field": f })).collect::<Vec<_>>(),
            "target_field": target_field,
        }));
    }
    Json(json!({ "items": items }))
}

async fn registry(_user: AuthUser, State(state): State<AppState>) -> Json<Value> {
    Json(state.registry().to_json())
}

async fn emails(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    if user.role != Role::Admin {
        return Err(ApiError::forbidden("Only admins can see sent email."));
    }
    let capturing = matches!(
        email::transport_for(&state).await,
        Ok(email::Mailer::Capture)
    );
    let list: Vec<email::Email> = email::list(&state.pool, 100)
        .await?
        .into_iter()
        .map(|e| {
            if capturing && e.status == "captured" {
                e
            } else {
                e.without_secrets()
            }
        })
        .collect();
    Ok(Json(json!({ "items": list })))
}
