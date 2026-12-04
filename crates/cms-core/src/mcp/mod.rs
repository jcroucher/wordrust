//! The MCP server (E13, ADR-010): rmcp's Streamable HTTP service at `/mcp`,
//! authenticated with personal access tokens.
//!
//! - **Transport.** One `StreamableHttpService` serves both protocol revisions:
//!   2026-07-28 (stateless, `server/discover`) and 2025-11-25 (`initialize` and
//!   `Mcp-Session-Id`; needs sticky sessions on more than one node) (S5).
//! - **Auth** ([`authenticate`]). Every request needs `Authorization: Bearer`
//!   with a PAT (`wrpat_…`) or an OAuth access token from the site's own
//!   authorization server ([`crate::oauth`]) whose audience is this `/mcp`
//!   (RFC 8707). Missing → 401 with a `WWW-Authenticate` challenge naming the
//!   protected-resource metadata; invalid, revoked, expired or for another
//!   resource → 401 `invalid_token`; too many failures from one address → 429.
//!   An OAuth caller acts as the user who consented, with their current role
//!   and the scopes they granted. Either kind of token can use only the
//!   scopes its role can ([`tokens::effective`], E13-12). A 2026-07-28
//!   `tools/call` whose `Mcp-Name` needs a scope the token lacks → 403
//!   `insufficient_scope`; older clients get the same refusal from the handler.
//! - **Tools** ([`tools`]) come from the active release's types and registry.
//!   Each call runs the same service functions as REST, as the token's user
//!   with the token's effective role. There is no deploy, approve, release or
//!   user tool, and a token is never a session, so it can't step up.
//! - **Confirmations** ([`confirm`]). Publishing, changing or trashing live
//!   content, and destructive module commands, wait for the user to confirm:
//!   MRTR `input_required` on 2026-07-28, `elicitation/create` on 2025-11-25.
//! - **Audit** ([`audit_call`]). Every `tools/call` writes one `mcp.call` row:
//!   tool, token id, user, outcome, duration and a SHA-256 of the arguments
//!   (never the arguments themselves).
//!
//! REST (`/api/v1`) does not accept PATs: its extractor reads only the session
//! cookie, so a PAT gets 401 there.

pub mod confirm;
pub mod tokens;
pub mod tools;

use std::borrow::Cow;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    Implementation, InputRequests, InputRequiredResult, ListResourcesResult, ListToolsResult,
    PaginatedRequestParams, ProtocolVersion, ReadResourceRequestParams, ReadResourceResponse,
    ReadResourceResult, Resource, ResourceContents, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::audit;
use crate::error::{ApiError, ApiResult};
use crate::extension::dispatch;
use crate::objects::{self, ListQuery};
use crate::state::AppState;
use tokens::{Principal, Refused, Scope};
use tools::{Action, ToolDef};

/// The audit action of an MCP tool call.
pub const AUDIT_ACTION: &str = "mcp.call";
const REGISTRY_URI: &str = "wordrust://registry";
const TYPES_URI: &str = "wordrust://types";

/// `/mcp` plus the RFC 9728 metadata documents. Mounted by [`crate::server::app`].
pub fn router(state: &AppState) -> Router<AppState> {
    let service_state = state.clone();
    let mcp = StreamableHttpService::new(
        move || Ok(Server(service_state.clone())),
        Arc::new(LocalSessionManager::default()),
        transport_config(state),
    );
    let protected = Router::new()
        .nest_service("/mcp", mcp)
        .layer(middleware::from_fn_with_state(state.clone(), authenticate));
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(protected_resource_metadata),
        )
        .merge(protected)
}

/// rmcp checks `Host` against `allowed_hosts` (DNS-rebinding defence, S5): the
/// site's own host plus loopback, so local clients and healthchecks work.
fn transport_config(state: &AppState) -> StreamableHttpServerConfig {
    let mut hosts = vec!["localhost".to_string(), "127.0.0.1".into(), "::1".into()];
    if let Ok(url) = url::Url::parse(&state.config.base_url)
        && let Some(host) = url.host_str()
        && !hosts.iter().any(|h| h == host)
    {
        hosts.push(host.to_string());
    }
    StreamableHttpServerConfig::default().with_allowed_hosts(hosts)
}

fn origin(state: &AppState) -> String {
    state.config.base_url.trim_end_matches('/').to_string()
}

fn resource_metadata_url(state: &AppState) -> String {
    format!("{}/.well-known/oauth-protected-resource/mcp", origin(state))
}

/// RFC 9728 metadata, naming the site's authorization server by its issuer
/// (its RFC 8414 metadata is at `{issuer}/.well-known/oauth-authorization-server`).
/// Clients configured with a static PAT header never start discovery.
async fn protected_resource_metadata(State(state): State<AppState>) -> Json<Value> {
    let scopes: Vec<&str> = Scope::ALL.iter().map(|s| s.as_str()).collect();
    let issuer = state.oauth.metadata()["issuer"]
        .as_str()
        .map_or_else(|| origin(&state), str::to_string);
    Json(json!({
        "resource": format!("{}/mcp", origin(&state)),
        "authorization_servers": [issuer],
        "scopes_supported": scopes,
        "bearer_methods_supported": ["header"],
        "resource_name": "wordrust",
    }))
}

fn challenge(state: &AppState, status: StatusCode, params: &str) -> Response {
    let value = format!(
        "Bearer resource_metadata=\"{}\", {params}",
        resource_metadata_url(state)
    );
    let code = match status {
        StatusCode::FORBIDDEN => "insufficient_scope",
        _ => "invalid_token",
    };
    let mut res = (
        status,
        Json(json!({ "error": { "code": code, "message": params } })),
    )
        .into_response();
    if let Ok(v) = HeaderValue::from_str(&value) {
        res.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
    res
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = v.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
}

/// Failed bearer attempts allowed per client address per window (the login
/// limiter's window). `CMS_LOGIN_IP_LIMIT=0` turns it off, as for logins.
fn failure_key(req: &Request) -> String {
    let ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(a)| a.ip().to_string())
        .unwrap_or_else(|| "unknown".into());
    format!("mcp-ip:{ip}")
}

/// The resource-server side of MCP auth (see the module docs).
async fn authenticate(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let limit = state.login_limiter.ip_limit();
    let key = failure_key(&req);
    if let Some(max) = limit
        && state.login_limiter.exhausted(&key, max)
    {
        let mut res = ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "Too many failed attempts. Try again in 15 minutes.",
        )
        .into_response();
        res.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("900"));
        return res;
    }
    let Some(token) = bearer(req.headers()).map(str::to_string) else {
        return challenge(
            &state,
            StatusCode::UNAUTHORIZED,
            &format!("scope=\"{}\"", Scope::ContentRead.as_str()),
        );
    };
    let principal = if token.starts_with(tokens::TOKEN_PREFIX) {
        tokens::authenticate(&state.pool, &token).await
    } else {
        oauth_principal(&state, &token).await
    };
    let principal = match principal {
        Ok(Ok(p)) => p,
        Ok(Err(Refused::Invalid)) => {
            if let Some(max) = limit {
                state.login_limiter.try_begin(&key, max);
            }
            return challenge(
                &state,
                StatusCode::UNAUTHORIZED,
                "error=\"invalid_token\", error_description=\"The token is unknown, revoked or expired.\"",
            );
        }
        Err(e) => return e.into_response(),
    };
    if let Some(res) = rate_limited(&state, &principal) {
        return res;
    }
    // 2026-07-28 clients name the tool in a header (SEP-2243), so the scope can
    // be refused before the body is read.
    let method = req
        .headers()
        .get("mcp-method")
        .and_then(|v| v.to_str().ok());
    let name = req.headers().get("mcp-name").and_then(|v| v.to_str().ok());
    if let (Some("tools/call"), Some(tool)) = (method, name)
        && let Some(def) = tools::find(&state, tool)
        && !principal.has(def.scope)
    {
        let tool = tool.to_string();
        audit_call(
            &state,
            &principal,
            &tool,
            None,
            false,
            "insufficient_scope",
            Instant::now(),
        )
        .await;
        return challenge(
            &state,
            StatusCode::FORBIDDEN,
            &format!(
                "error=\"insufficient_scope\", scope=\"{}\"",
                def.scope.as_str()
            ),
        );
    }
    req.extensions_mut().insert(principal);
    next.run(req).await
}

/// Per-token and per-client request limits ([`crate::auth::rate`], E13-14):
/// a PAT, or an OAuth grant (client and user), and then the OAuth client
/// across all its users.
fn rate_limited(state: &AppState, p: &Principal) -> Option<Response> {
    let limiter = &state.rate_limiter;
    let limits = limiter.limits();
    let token = match (&p.token_id, &p.client_id) {
        (Some(id), _) => format!("mcp-token:{id}"),
        (None, Some(client)) => format!("mcp-grant:{client}:{}", p.user_id),
        (None, None) => format!("mcp-user:{}", p.user_id),
    };
    let refused = limiter.check(&token, limits.mcp_token).err().or_else(|| {
        p.client_id.as_ref().and_then(|c| {
            limiter
                .check(&format!("mcp-client:{c}"), limits.mcp_client)
                .err()
        })
    })?;
    let mut res = ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "rate_limited",
        "Too many requests. Slow down and retry after the time in Retry-After.",
    )
    .into_response();
    res.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(refused));
    Some(res)
}

/// Resolves an OAuth access token: live, issued for this `/mcp`, and its user
/// still an active staff account. The role is the user's current one; the
/// scopes are what they granted.
async fn oauth_principal(state: &AppState, token: &str) -> ApiResult<Result<Principal, Refused>> {
    let resource = format!("{}/mcp", origin(state));
    let grant = match state.oauth.validate(token, &resource).await {
        Ok(Some(g)) => g,
        Ok(None) => return Ok(Err(Refused::Invalid)),
        Err(e) => {
            tracing::error!(error = %e.error, "validating an OAuth access token failed");
            return Err(ApiError::internal("The token couldn't be checked."));
        }
    };
    let role: Option<String> =
        sqlx::query_scalar("SELECT role FROM users WHERE id = $1 AND status = 'active'")
            .bind(grant.user_id)
            .fetch_optional(&state.pool)
            .await?;
    let Some(role) = role.as_deref().and_then(crate::auth::Role::parse) else {
        return Ok(Err(Refused::Invalid));
    };
    if !role.is_staff() {
        return Ok(Err(Refused::Invalid));
    }
    Ok(Ok(Principal {
        token_id: None,
        client_id: Some(grant.client_id),
        user_id: grant.user_id,
        role,
        scopes: tokens::effective(grant.scopes.iter().filter_map(|s| Scope::parse(s)), role),
    }))
}

/// Writes the audit row for one tool call. Never fails the call: the action
/// has already happened, so a write error is logged instead.
async fn audit_call(
    state: &AppState,
    p: &Principal,
    tool: &str,
    args: Option<&Map<String, Value>>,
    confirmed: bool,
    outcome: &str,
    started: Instant,
) {
    let args_sha256 =
        args.map(|a| hex::encode(Sha256::digest(serde_json::to_vec(a).unwrap_or_default())));
    let details = json!({
        "tool": tool,
        "token_id": p.token_id,
        "client_id": p.client_id,
        "role": p.role.as_str(),
        "outcome": outcome,
        "duration_ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "args_sha256": args_sha256,
        "confirmed": confirmed,
    });
    if let Err(e) = audit::record(
        &state.pool,
        Some(p.user_id),
        AUDIT_ACTION,
        Some(tool),
        details,
    )
    .await
    {
        tracing::error!(tool, error = %e, "writing the MCP audit row failed");
    }
}

/// One MCP audit row, for the admin list.
#[derive(Debug, serde::Serialize, sqlx::FromRow)]
pub struct CallRow {
    pub id: i64,
    pub at: chrono::DateTime<chrono::Utc>,
    pub user_id: Option<Uuid>,
    pub user_email: Option<String>,
    pub tool: Option<String>,
    pub details: Value,
}

/// The newest MCP calls, newest first.
pub async fn recent_calls(state: &AppState, limit: i64) -> sqlx::Result<Vec<CallRow>> {
    sqlx::query_as(
        "SELECT a.id, a.at, a.actor AS user_id, u.email AS user_email, a.target AS tool, a.details
           FROM audit_log a LEFT JOIN users u ON u.id = a.actor
          WHERE a.action = $1
          ORDER BY a.at DESC, a.id DESC
          LIMIT $2",
    )
    .bind(AUDIT_ACTION)
    .bind(limit.clamp(1, 500))
    .fetch_all(&state.pool)
    .await
}

/// The rmcp handler. Holds the app state; the caller arrives per request.
#[derive(Clone)]
pub struct Server(AppState);

fn principal(ctx: &RequestContext<RoleServer>) -> Result<Principal, McpError> {
    ctx.extensions
        .get::<axum::http::request::Parts>()
        .and_then(|parts| parts.extensions.get::<Principal>())
        .cloned()
        .ok_or_else(|| McpError::invalid_request("unauthenticated", None))
}

fn tool_error(e: &ApiError) -> CallToolResult {
    let mut err = json!({ "code": e.code, "message": e.message, "status": e.status.as_u16() });
    if !e.fields.is_empty() {
        err["fields"] = json!(e.fields);
    }
    CallToolResult::structured_error(json!({ "error": err }))
}

fn success(value: Value) -> CallToolResult {
    if value.is_object() {
        CallToolResult::structured(value)
    } else {
        CallToolResult::success(vec![ContentBlock::text(value.to_string())])
    }
}

fn str_arg<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn id_arg(args: &Map<String, Value>) -> ApiResult<Uuid> {
    str_arg(args, "id")
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ApiError::field("id", "Send the item's id."))
}

/// Whether a write's input makes the item public (or scheduled).
fn needs_publish(args: &Map<String, Value>) -> bool {
    matches!(str_arg(args, "status"), Some("published" | "scheduled"))
}

/// Whether an item is public or scheduled to become public.
fn is_live(item: &Value) -> bool {
    matches!(item["status"].as_str(), Some("published" | "scheduled"))
}

/// The scope check. It only ever restricts: the objects service still applies
/// the role checks REST applies (`can_create`, `can_edit`, ownership).
fn require(p: &Principal, scope: Scope) -> ApiResult<()> {
    if p.has(scope) {
        Ok(())
    } else {
        Err(insufficient(scope))
    }
}

fn insufficient(scope: Scope) -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "insufficient_scope",
        format!("This token lacks the {} scope.", scope.as_str()),
    )
}

impl Server {
    /// Runs `def` for `p`. Every branch calls the function REST calls.
    async fn run(
        &self,
        def: &ToolDef,
        p: &Principal,
        mut args: Map<String, Value>,
    ) -> ApiResult<Value> {
        let state = &self.0;
        let actor = p.actor();
        match &def.action {
            Action::List(t) => {
                let q: ListQuery = serde_json::from_value(Value::Object(args))
                    .map_err(|e| ApiError::bad_request(format!("Invalid list arguments: {e}")))?;
                Ok(json!(objects::list(state, t, &q).await?))
            }
            Action::Get(t) => objects::get(state, t, id_arg(&args)?).await,
            Action::Create(t) => {
                if needs_publish(&args) {
                    require(p, Scope::ContentPublish)?;
                }
                objects::create(state, &actor, t, &args).await
            }
            Action::Update(t) => {
                let id = id_arg(&args)?;
                // Editing live content (body, slug, date) changes the public
                // site, so it needs the publish scope as much as publishing does.
                if needs_publish(&args) || is_live(&objects::get(state, t, id).await?) {
                    require(p, Scope::ContentPublish)?;
                }
                args.remove("id");
                objects::update(state, &actor, t, id, &args).await
            }
            Action::Publish(t) => {
                let id = id_arg(&args)?;
                let current = objects::get(state, t, id).await?;
                let mut input = Map::new();
                input.insert("version".into(), current["version"].clone());
                let at = args.get("published_at").filter(|v| !v.is_null());
                let scheduled = at
                    .and_then(Value::as_str)
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .is_some_and(|d| d > chrono::Utc::now());
                input.insert(
                    "status".into(),
                    json!(if scheduled { "scheduled" } else { "published" }),
                );
                if let Some(at) = at {
                    input.insert("published_at".into(), at.clone());
                }
                objects::update(state, &actor, t, id, &input).await
            }
            Action::Trash(t) => {
                let id = id_arg(&args)?;
                // Trashing a live item unpublishes it.
                if is_live(&objects::get(state, t, id).await?) {
                    require(p, Scope::ContentPublish)?;
                }
                objects::trash(state, &actor, t, id).await
            }
            Action::Command(name) => {
                let entry = dispatch::command_entry(state, name, Some(&actor))?;
                let key = match args.remove("idempotency_key") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(k)) => Some(k),
                    Some(_) => {
                        return Err(ApiError::field("idempotency_key", "Expected text."));
                    }
                };
                let input = if args.is_empty() {
                    Value::Null
                } else {
                    Value::Object(args)
                };
                let r =
                    dispatch::run_command(state, name, &entry, Some(&actor), key, input).await?;
                contract_result(r)
            }
            Action::EmailDeliveries => {
                if p.role != crate::auth::Role::Admin {
                    return Err(ApiError::forbidden(
                        "Only admin tokens can read the delivery log.",
                    ));
                }
                let filter: crate::email::DeliveryFilter =
                    serde_json::from_value(Value::Object(args))
                        .map_err(|e| ApiError::bad_request(format!("Invalid arguments: {e}")))?;
                Ok(json!({ "deliveries": crate::email::deliveries(state, &filter).await? }))
            }
            Action::CreateChangeRequest => {
                let request = args
                    .get("request")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ApiError::field("request", "Say what should change."))?;
                let cr = crate::agent::create_from_mcp(state, p.user_id, p.role, request).await?;
                Ok(json!({
                    "id": cr.id,
                    "status": cr.status,
                    "next": "The builder plans it; an admin approves the plan, then the change, in the admin.",
                    "admin_url": format!("{}/admin/changes/{}", state.config.base(), cr.id),
                }))
            }
            Action::Query(name) => {
                let entry = dispatch::query_entry(state, name, Some(&actor))?;
                let input = if args.is_empty() {
                    Value::Null
                } else {
                    Value::Object(args)
                };
                contract_result(
                    dispatch::run_query(state, name, &entry, Some(&actor), input).await?,
                )
            }
        }
    }
}

/// What a call does before it runs ([`confirm`]).
enum Gate {
    /// Run it; `confirmed` when the user confirmed it.
    Go { confirmed: bool },
    /// Ask the user first (2026-07-28 MRTR).
    Ask(InputRequiredResult),
}

impl Server {
    /// Why `def` with `args` needs the user's confirmation, if it does: it
    /// changes the public site, or its module marks it destructive.
    async fn confirmation(
        &self,
        def: &ToolDef,
        args: &Map<String, Value>,
    ) -> ApiResult<Option<String>> {
        let state = &self.0;
        let item = |t: &str| {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("?");
            format!("{t} {id}")
        };
        Ok(match &def.action {
            Action::Publish(t) => Some(format!(
                "Publish {}? It becomes public on the site.",
                item(t)
            )),
            Action::Create(t) if needs_publish(args) => {
                Some(format!("Create a {t} that is public on the site?"))
            }
            Action::Update(t) => {
                let live =
                    needs_publish(args) || is_live(&objects::get(state, t, id_arg(args)?).await?);
                live.then(|| format!("Change {}? It is live on the site.", item(t)))
            }
            Action::Trash(t) => is_live(&objects::get(state, t, id_arg(args)?).await?)
                .then(|| format!("Trash {}? It comes off the site.", item(t))),
            Action::Command(name)
                if def
                    .tool
                    .annotations
                    .as_ref()
                    .and_then(|a| a.destructive_hint)
                    == Some(true) =>
            {
                Some(format!("Run {name}? Its module marks it destructive."))
            }
            _ => None,
        })
    }

    async fn gate(
        &self,
        def: &ToolDef,
        p: &Principal,
        args: &Map<String, Value>,
        request_state: &Option<String>,
        input_responses: &Option<rmcp::model::InputResponses>,
        ctx: &RequestContext<RoleServer>,
    ) -> ApiResult<Gate> {
        // Only a call that would be allowed is worth confirming: the rest go
        // on to be refused as they always were.
        if !def.visible_to(p) {
            return Ok(Gate::Go { confirmed: false });
        }
        let Some(message) = self.confirmation(def, args).await? else {
            return Ok(Gate::Go { confirmed: false });
        };
        if !matches!(def.action, Action::Command(_)) {
            // A content call is confirmed because it touches the public site,
            // which needs the publish scope.
            require(p, Scope::ContentPublish)?;
        }
        let pool = &self.0.pool;
        let tool = def.name();
        let can_elicit = ctx
            .client_capabilities()
            .is_some_and(|c| c.elicitation.is_some());
        let mrtr = ctx
            .protocol_version()
            .is_some_and(|v| v >= ProtocolVersion::V_2026_07_28);
        if mrtr {
            if let Some(state) = request_state {
                // Spent before the answer is read, so it's single use.
                if !confirm::redeem(pool, p, tool, args, state).await? {
                    return Err(confirm::invalid());
                }
                return match confirm::answer(input_responses.as_ref()) {
                    Some(true) => Ok(Gate::Go { confirmed: true }),
                    _ => Err(confirm::declined()),
                };
            }
            if !can_elicit {
                return Err(confirm::unsupported());
            }
            let state = confirm::issue(pool, p, tool, args).await?;
            let mut requests = InputRequests::new();
            requests.insert(confirm::KEY.to_string(), confirm::input_request(&message));
            return Ok(Gate::Ask(InputRequiredResult::new(
                Some(requests),
                Some(state),
            )));
        }
        if !can_elicit {
            return Err(confirm::unsupported());
        }
        match ctx
            .peer
            .create_elicitation(confirm::request(&message))
            .await
        {
            Ok(r) if confirm::accepted(&r) => Ok(Gate::Go { confirmed: true }),
            Ok(_) => Err(confirm::declined()),
            Err(e) => {
                tracing::warn!(tool, error = %e, "asking for a confirmation failed");
                Err(confirm::declined())
            }
        }
    }
}

/// A module's domain error (422) becomes a tool error with the module's code.
fn contract_result(r: dispatch::CallResult) -> ApiResult<Value> {
    if r.status.is_success() {
        return Ok(r.body);
    }
    let code = r.body["error"]["code"]
        .as_str()
        .unwrap_or("module_error")
        .to_string();
    let message = r.body["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    Err(ApiError::with_code(r.status, code, message))
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new("wordrust", env!("CARGO_PKG_VERSION")))
        .with_instructions(
            "wordrust CMS. Content tools are named <type>_<op> (e.g. core_article_create, \
             core_article_publish); module commands and queries are named after their contract. \
             Read wordrust://types for field definitions. Deploys and approvals are not \
             available over MCP.",
        )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let p = principal(&ctx)?;
        let tools = tools::catalog(&self.0)
            .into_iter()
            .filter(|d| d.visible_to(&p))
            .map(|d| d.tool)
            .collect();
        // Filtered per token, so never cacheable by shared intermediaries (SEP-2549).
        Ok(ListToolsResult::with_all_items(tools)
            .with_ttl_ms(0)
            .with_cache_scope(CacheScope::Private))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let started = Instant::now();
        let p = principal(&ctx)?;
        let name = request.name.to_string();
        let request_state = request.request_state;
        let input_responses = request.input_responses;
        let args = request.arguments.unwrap_or_default();
        let Some(def) = tools::find(&self.0, &name) else {
            audit_call(
                &self.0,
                &p,
                &name,
                Some(&args),
                false,
                "unknown_tool",
                started,
            )
            .await;
            return Err(McpError::invalid_params(
                format!("unknown tool {name}"),
                None,
            ));
        };
        let mut confirmed = false;
        let result = if !p.has(def.scope) {
            // 2025-11-25 clients don't send Mcp-Name, so the middleware can't refuse.
            Err(insufficient(def.scope))
        } else {
            match self
                .gate(&def, &p, &args, &request_state, &input_responses, &ctx)
                .await
            {
                Ok(Gate::Ask(ask)) => {
                    audit_call(
                        &self.0,
                        &p,
                        &name,
                        Some(&args),
                        false,
                        "confirmation_required",
                        started,
                    )
                    .await;
                    return Ok(ask.into());
                }
                Ok(Gate::Go { confirmed: c }) => {
                    confirmed = c;
                    self.run(&def, &p, args.clone()).await
                }
                Err(e) => Err(e),
            }
        };
        let (outcome, out) = match result {
            Ok(v) => ("ok".to_string(), success(v)),
            Err(e) => (format!("error:{}", e.code), tool_error(&e)),
        };
        audit_call(
            &self.0,
            &p,
            &name,
            Some(&args),
            confirmed,
            &outcome,
            started,
        )
        .await;
        Ok(out.into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        let p = principal(&ctx)?;
        let items = if p.has(Scope::ContentRead) {
            vec![
                Resource::new(TYPES_URI, "types").with_mime_type("application/json"),
                Resource::new(REGISTRY_URI, "registry").with_mime_type("application/json"),
            ]
        } else {
            Vec::new()
        };
        Ok(ListResourcesResult::with_all_items(items)
            .with_ttl_ms(0)
            .with_cache_scope(CacheScope::Private))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let p = principal(&ctx)?;
        let body = match request.uri.as_str() {
            TYPES_URI if p.has(Scope::ContentRead) => self.0.types().describe(),
            REGISTRY_URI if p.has(Scope::ContentRead) => self.0.registry().to_json(),
            _ => return Err(McpError::resource_not_found("no such resource", None)),
        };
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(body.to_string(), request.uri)
                .with_mime_type("application/json"),
        ])
        .with_ttl_ms(0)
        .with_cache_scope(CacheScope::Private)
        .into())
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(ProtocolVersion::KNOWN_VERSIONS)
    }
}
