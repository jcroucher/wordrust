//! S5 spike: rmcp 3.5.1 Streamable HTTP server on axum with PAT bearer auth on the
//! resource-server side. Throwaway (E00-13); verdict in docs/research/spikes/s5-mcp.md.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use rand::RngCore;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListResourcesResult, ListToolsResult, PaginatedRequestParams, ReadResourceRequestParams,
    ReadResourceResponse, ReadResourceResult, Resource, ResourceContents, ServerCapabilities,
    ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use serde_json::json;
use sha2::{Digest, Sha256};

pub const SCOPE_READ: &str = "content:read";
pub const SCOPE_WRITE: &str = "content:write";

/// The authenticated caller, inserted into request extensions by the auth middleware.
#[derive(Clone, Debug)]
pub struct Principal {
    pub token_name: String,
    pub scopes: Vec<String>,
}

impl Principal {
    pub fn has(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }
}

/// PAT store. Tokens are 256-bit random secrets, so a fast SHA-256 digest is enough:
/// there is nothing to brute-force, and the digest doubles as an indexed lookup key
/// (a salted argon2 hash could not be looked up without the token id).
#[derive(Clone, Default)]
pub struct TokenStore {
    by_hash: Arc<RwLock<HashMap<String, Principal>>>,
}

pub const TOKEN_PREFIX: &str = "wrpat_";

impl TokenStore {
    /// Mints a token and returns the plaintext once; only its digest is kept.
    pub fn mint(&self, name: &str, scopes: &[&str]) -> String {
        let mut secret = [0u8; 32];
        rand::rng().fill_bytes(&mut secret);
        let token = format!("{TOKEN_PREFIX}{}", hex::encode(secret));
        let principal = Principal {
            token_name: name.into(),
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
        };
        self.by_hash
            .write()
            .unwrap()
            .insert(digest(&token), principal);
        token
    }

    pub fn revoke(&self, token: &str) {
        self.by_hash.write().unwrap().remove(&digest(token));
    }

    fn lookup(&self, token: &str) -> Option<Principal> {
        self.by_hash.read().unwrap().get(&digest(token)).cloned()
    }

    /// Stored form, for tests: the plaintext never appears.
    pub fn stored_keys(&self) -> Vec<String> {
        self.by_hash.read().unwrap().keys().cloned().collect()
    }
}

fn digest(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

#[derive(Clone)]
pub struct AppState {
    pub tokens: TokenStore,
    /// Canonical server URI (RFC 8707), e.g. `http://127.0.0.1:8787/mcp`.
    pub resource: String,
    /// Origin used to build metadata URLs, e.g. `http://127.0.0.1:8787`.
    pub origin: String,
}

impl AppState {
    fn resource_metadata_url(&self) -> String {
        format!("{}/.well-known/oauth-protected-resource/mcp", self.origin)
    }
}

/// Required scope per tool. Unknown tools need write (fail closed).
pub fn required_scope(tool: &str) -> &'static str {
    match tool {
        "content.search" => SCOPE_READ,
        _ => SCOPE_WRITE,
    }
}

fn challenge(state: &AppState, status: StatusCode, params: &str) -> Response {
    let value = format!(
        "Bearer resource_metadata=\"{}\", {params}",
        state.resource_metadata_url()
    );
    let mut resp = (status, Json(json!({ "error": params }))).into_response();
    resp.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_str(&value).unwrap(),
    );
    resp
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = v.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
}

/// Resource-server side of MCP authorization:
/// missing/unknown token -> 401; known token without the tool's scope -> 403
/// `insufficient_scope`, decided from the SEP-2243 `Mcp-Method`/`Mcp-Name` headers
/// when the client sends them (2026-07-28). Older clients are checked in the handler.
async fn auth(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let Some(token) = bearer(req.headers()) else {
        return challenge(
            &state,
            StatusCode::UNAUTHORIZED,
            &format!("scope=\"{SCOPE_READ}\""),
        );
    };
    let Some(principal) = state.tokens.lookup(token) else {
        return challenge(
            &state,
            StatusCode::UNAUTHORIZED,
            "error=\"invalid_token\", error_description=\"unknown or revoked token\"",
        );
    };
    let method = req
        .headers()
        .get("mcp-method")
        .and_then(|v| v.to_str().ok());
    let name = req.headers().get("mcp-name").and_then(|v| v.to_str().ok());
    if let (Some("tools/call"), Some(tool)) = (method, name) {
        let need = required_scope(tool);
        if !principal.has(need) {
            return challenge(
                &state,
                StatusCode::FORBIDDEN,
                &format!("error=\"insufficient_scope\", scope=\"{need}\""),
            );
        }
    }
    req.extensions_mut().insert(principal);
    next.run(req).await
}

/// RFC 9728 metadata. The MCP spec requires `authorization_servers` with at least one
/// entry; stage 1 has no authorization server yet, so this names where the M4 one
/// will live (same origin). See the verdict for why this is a known gap.
async fn protected_resource_metadata(State(state): State<AppState>) -> impl IntoResponse {
    Json(json!({
        "resource": state.resource,
        "authorization_servers": [state.origin],
        "scopes_supported": [SCOPE_READ, SCOPE_WRITE],
        "bearer_methods_supported": ["header"],
        "resource_name": "wordrust (S5 spike)",
    }))
}

#[derive(Clone, Default)]
pub struct ContentServer;

fn principal(ctx: &RequestContext<RoleServer>) -> Option<Principal> {
    ctx.extensions
        .get::<axum::http::request::Parts>()?
        .extensions
        .get::<Principal>()
        .cloned()
}

fn schema(v: serde_json::Value) -> Arc<serde_json::Map<String, serde_json::Value>> {
    Arc::new(v.as_object().unwrap().clone())
}

pub fn all_tools() -> Vec<Tool> {
    vec![
        Tool::new(
            "content.search",
            "Search published content by keyword (stub).",
            schema(json!({"type": "object", "properties": {"q": {"type": "string"}}, "required": ["q"]})),
        )
        .with_annotations(ToolAnnotations::new().read_only(true).destructive(false)),
        Tool::new(
            "content.publish",
            "Publish a draft post by id (stub).",
            schema(json!({"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]})),
        )
        .with_annotations(ToolAnnotations::new().read_only(false).destructive(true)),
    ]
}

impl ServerHandler for ContentServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new("wordrust-s5", "0.0.0"))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let p =
            principal(&ctx).ok_or_else(|| McpError::invalid_request("unauthenticated", None))?;
        // Deterministic order (2026-07-28 SHOULD); filtered by the token's scopes.
        let tools = all_tools()
            .into_iter()
            .filter(|t| p.has(required_scope(&t.name)))
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let p =
            principal(&ctx).ok_or_else(|| McpError::invalid_request("unauthenticated", None))?;
        let need = required_scope(&request.name);
        if !p.has(need) {
            // Legacy clients (no Mcp-Name header) reach here; 2026-07-28 clients get HTTP 403.
            return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "insufficient_scope: needs {need}"
            ))])
            .into());
        }
        let args = request.arguments.unwrap_or_default();
        let text = match request.name.as_ref() {
            "content.search" => format!("0 results for {:?}", args.get("q")),
            "content.publish" => format!("published {:?} by {}", args.get("id"), p.token_name),
            other => {
                return Err(McpError::invalid_params(
                    format!("unknown tool {other}"),
                    None,
                ));
            }
        };
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]).into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _ctx: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        Ok(ListResourcesResult::with_all_items(vec![Resource::new(
            "wordrust://site/info",
            "site-info",
        )]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _ctx: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        if request.uri != "wordrust://site/info" {
            return Err(McpError::resource_not_found("no such resource", None));
        }
        Ok(ReadResourceResult::new(vec![ResourceContents::text(
            r#"{"name":"wordrust spike","version":"0.0.0"}"#,
            request.uri,
        )])
        .into())
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [rmcp::model::ProtocolVersion]> {
        Cow::Borrowed(rmcp::model::ProtocolVersion::KNOWN_VERSIONS)
    }
}

/// Builds the app: `/mcp` behind PAT auth, metadata at both RFC 9728 well-known paths.
pub fn app(state: AppState, allowed_hosts: Vec<String>) -> Router {
    let mut config = StreamableHttpServerConfig::default();
    config.allowed_hosts = allowed_hosts;
    let mcp = StreamableHttpService::new(
        || Ok(ContentServer),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let protected = Router::new()
        .nest_service("/mcp", mcp)
        .layer(middleware::from_fn_with_state(state.clone(), auth));
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(protected_resource_metadata),
        )
        .with_state(state)
        .merge(protected)
}
