//! [`AuthorizationServer`] on the `oauth-as` crate, in process (E13-07).
//!
//! The crate does the protocol: S256-only PKCE, exact redirect matching,
//! single-use codes, refresh rotation with reuse detection, `iss` on every
//! authorization response. This adapter adds what it leaves to the host:
//!
//! - **Consent narrowing.** The crate approves a validated request as it
//!   stands, and every field of that request is public. Only `scope` is ever
//!   changed here, and only to a subset of what was asked.
//! - **Audience.** `validate` refuses a token whose `resource` doesn't include
//!   the resource asking, including one bound to no resource at all.
//! - **Form parsing** for the token and revocation endpoints. Client secrets
//!   come as `client_secret` form fields; the endpoint turns HTTP Basic into
//!   those ([`super::http`]).
//! - **Secret shape.** Codes and tokens from the wire must look like the
//!   crate's own (64 lowercase hex characters) before they reach the store.
//!   The store resolves `sha256:` references a consumed code keeps
//!   ([`super::store`]); this keeps a leaked hash from working as a token.
//!
//! - **Client registration** (E13-11, [`Options`]): a `client_id` that's an
//!   `https` URL is resolved as a client ID metadata document
//!   ([`super::cimd`]) before the request is validated; RFC 7591 dynamic
//!   registration through [`AuthorizationServer::register`]. Both off by
//!   default here; the site turns them on from `[oauth]`.
//! - **The client policy** ([`super::policy`]): a denied client is refused at
//!   registration, authorization, the token endpoint and `/mcp`.
//!
//! Not here yet: shared rate limits (E13-14).
//! The store is [`super::store::PgStore`] in the site, `MemoryStorage` in
//! the adapter tests.

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use oauth_as::server::UserApproval;
use oauth_as::{
    AuthorizationError, AuthorizationRequest, Client, ClientCredential, ClientId, Clock, ScopeSet,
    ServerConfig, Storage, SystemClock, TokenRequest, TokenRequestContext, TokenTypeHint,
};
use serde_json::Value;
use uuid::Uuid;

use super::cimd::{Cimd, Fetcher, is_document_url};
use super::policy::{ClientPolicy, Origin};
use super::{
    AsFuture, AuthorizationServer, AuthorizeError, Consent, Grant, OAuthError, Params, param,
};

/// Where the site's authorization server lives.
#[derive(Debug, Clone)]
pub struct Endpoints {
    /// The issuer: the site origin, without a trailing slash.
    pub issuer: String,
    /// The one resource tokens are for: `{issuer}/mcp`.
    pub resource: String,
    pub scopes: Vec<String>,
}

impl Endpoints {
    pub fn for_site(origin: &str, scopes: Vec<String>) -> Self {
        let issuer = origin.trim_end_matches('/').to_string();
        Endpoints {
            resource: format!("{issuer}/mcp"),
            issuer,
            scopes,
        }
    }
}

/// How clients get here, and which may. [`Default`]: only clients put in
/// the store directly, all of them allowed.
#[derive(Default)]
pub struct Options {
    /// Resolve `https` client IDs as metadata documents with this fetcher.
    pub cimd: Option<Arc<dyn Fetcher>>,
    /// Offer RFC 7591 dynamic registration.
    pub dcr: bool,
    pub policy: ClientPolicy,
}

pub struct Embedded<S: Storage, C: Clock = SystemClock> {
    server: oauth_as::AuthorizationServer<S, C>,
    endpoints: Endpoints,
    /// The server's clock, for sweeping.
    clock: C,
    cimd: Option<Cimd>,
    policy: ClientPolicy,
}

/// The crate's registration hook: refuses what the client policy denies
/// before anything is validated or stored.
struct RegistrationGate(ClientPolicy);

impl oauth_as::RegistrationPolicy for RegistrationGate {
    fn authorize(
        &self,
        attempt: &oauth_as::RegistrationAttempt<'_>,
    ) -> oauth_as::RegistrationDecision {
        // The client_id isn't minted yet; the redirect hosts are what's known.
        if self
            .0
            .permits("", &attempt.metadata.redirect_uris, Origin::SelfRegistered)
        {
            oauth_as::RegistrationDecision::Allow
        } else {
            oauth_as::RegistrationDecision::Deny
        }
    }
}

/// Whether anyone holds a live grant from a client. A metadata-document
/// client with one re-validates outside the shared fetch budget, which only
/// a user's consent can earn ([`super::cimd`]).
pub trait Grants: Send + Sync {
    fn has_grants<'a>(&'a self, client_id: &'a str) -> AsFuture<'a, Result<bool, OAuthError>>;
}

impl Grants for super::store::PgStore {
    fn has_grants<'a>(&'a self, client_id: &'a str) -> AsFuture<'a, Result<bool, OAuthError>> {
        Box::pin(async move {
            self.client_has_grants(client_id)
                .await
                .map_err(|e| OAuthError::new(500, "server_error", e.to_string()))
        })
    }
}

/// The adapter tests' store: nobody counts as holding a grant, so every
/// fetch is charged to the shared budget.
impl Grants for oauth_as::MemoryStorage {
    fn has_grants<'a>(&'a self, _client_id: &'a str) -> AsFuture<'a, Result<bool, OAuthError>> {
        Box::pin(async { Ok(false) })
    }
}

/// Who registered `client`, for the allow list.
fn origin(client: &Client) -> Origin {
    if client.registration.is_some() || is_document_url(client.client_id.as_str()) {
        Origin::SelfRegistered
    } else {
        Origin::Operator
    }
}

fn blocked() -> OAuthError {
    OAuthError::new(
        400,
        "unauthorized_client",
        "This app isn't allowed to connect to this site.",
    )
}

/// A refresh chain's absolute lifetime: rotation never extends it, so a
/// leaked refresh token is good for at most this long (E13-08 M1). Matches
/// the longest a personal access token may live.
pub const REFRESH_CHAIN: std::time::Duration = std::time::Duration::from_secs(90 * 24 * 3600);

/// The crate's config for the site: authorization code and refresh only,
/// tokens bound to the site's one resource.
fn config(e: &Endpoints, cimd: Option<&Cimd>, dcr: bool) -> ServerConfig {
    // `verification_uri` belongs to the device grant, which no client here is
    // registered for; the crate requires one anyway.
    let mut cfg = ServerConfig::new(e.issuer.clone(), format!("{}/oauth/device", e.issuer));
    cfg.authorization_endpoint = Some(format!("{}/oauth/authorize", e.issuer));
    cfg.token_endpoint = Some(format!("{}/oauth/token", e.issuer));
    cfg.revocation_endpoint = Some(format!("{}/oauth/revoke", e.issuer));
    cfg.scopes_supported = Some(e.scopes.clone());
    cfg.allowed_resources = Some(vec![e.resource.clone().into_boxed_str()].into_boxed_slice());
    cfg.refresh_token_ttl = Some(REFRESH_CHAIN);
    cfg.cimd = cimd.map(|c| Box::new(c.policy().clone()));
    if dcr {
        let mut reg = oauth_as::RegistrationConfig::new();
        reg.registration_endpoint = Some(format!("{}/oauth/register", e.issuer));
        reg.allowed_scopes = ScopeSet::parse(&e.scopes.join(" ")).unwrap_or_default();
        // No RFC 7592 read/update/delete routes are served.
        reg.management_enabled = false;
        cfg.registration = Some(Box::new(reg));
    }
    cfg
}

impl<S: Storage + Grants> Embedded<S> {
    pub fn new(endpoints: Endpoints, store: S) -> Self {
        Self::with_options(endpoints, store, Options::default())
    }

    pub fn with_options(endpoints: Endpoints, store: S, options: Options) -> Self {
        Self::with_clock(endpoints, store, SystemClock, options)
    }
}

impl<S: Storage + Grants, C: Clock + Clone> Embedded<S, C> {
    pub fn with_clock(endpoints: Endpoints, store: S, clock: C, options: Options) -> Self {
        let cimd = options
            .cimd
            .map(|fetcher| Cimd::new(fetcher, &endpoints.scopes));
        let mut server = oauth_as::AuthorizationServer::with_clock(
            config(&endpoints, cimd.as_ref(), options.dcr),
            store,
            clock.clone(),
        );
        if options.dcr {
            server =
                server.with_registration_policy(Box::new(RegistrationGate(options.policy.clone())));
        }
        Embedded {
            server,
            endpoints,
            clock,
            cimd,
            policy: options.policy,
        }
    }

    /// Whether the policy lets the stored client `client_id` connect. An
    /// unknown client passes: the crate refuses it on its own terms.
    async fn permitted(&self, client_id: &str) -> Result<bool, OAuthError> {
        if self.policy.is_open() {
            return Ok(true);
        }
        let client = self
            .server
            .store()
            .get_client(&ClientId::new(client_id))
            .await
            .map_err(|e| OAuthError::new(500, "server_error", e.to_string()))?;
        Ok(client.is_none_or(|c| self.policy.permits(client_id, &c.redirect_uris, origin(&c))))
    }

    /// Fetches a metadata document client into the store when it's due.
    async fn resolve_document(&self, client_id: &str) -> Result<(), AuthorizeError> {
        let Some(cimd) = &self.cimd else {
            return Ok(());
        };
        if !is_document_url(client_id) {
            return Ok(());
        }
        let refused = |d: String| AuthorizeError::Direct(OAuthError::new(400, "invalid_client", d));
        let over = |r: super::cimd::Refusal| {
            AuthorizeError::Direct(match r.status {
                429 => OAuthError::new(429, "temporarily_unavailable", r.message),
                status => OAuthError::new(status, "invalid_client", r.message),
            })
        };
        if self.policy.denies(client_id, &[]) {
            return Err(AuthorizeError::Direct(blocked()));
        }
        let granted = self
            .server
            .store()
            .has_grants(client_id)
            .await
            .map_err(AuthorizeError::Direct)?;
        if let Some(client) = cimd.resolve(client_id, granted).await.map_err(over)? {
            if !self
                .policy
                .permits(client_id, &client.redirect_uris, Origin::SelfRegistered)
            {
                return Err(AuthorizeError::Direct(blocked()));
            }
            self.server
                .register_client(client)
                .await
                .map_err(|e| refused(e.to_string()))?;
        }
        Ok(())
    }

    pub fn store(&self) -> &S {
        self.server.store()
    }

    /// Adds or replaces a client (pre-registered, or from CIMD in E13-11).
    pub async fn register_client(&self, client: Client) -> Result<(), OAuthError> {
        self.server
            .register_client(client)
            .await
            .map_err(|e| OAuthError::new(500, "server_error", e.to_string()))
    }

    async fn validated(
        &self,
        query: &Params,
    ) -> Result<oauth_as::ValidatedAuthorizationRequest, AuthorizeError> {
        if let Some(id) = param(query, "client_id") {
            self.resolve_document(id).await?;
            if !self.permitted(id).await.map_err(AuthorizeError::Direct)? {
                return Err(AuthorizeError::Direct(blocked()));
            }
        }
        let mut request =
            AuthorizationRequest::from_pairs(query.iter().map(|(k, v)| (k, v.clone())));
        // MCP clients must send `resource` (RFC 8707); one that doesn't still
        // gets a token for the site's only resource, never an unbound one.
        if request.resource.is_empty() {
            request
                .resource
                .push(self.endpoints.resource.clone().into());
        }
        self.server
            .validate_authorization_request(&request)
            .await
            .map_err(authorize_error)
    }
}

fn authorize_error(e: AuthorizationError) -> AuthorizeError {
    match e {
        AuthorizationError::Direct(e) => AuthorizeError::Direct(OAuthError {
            status: e.error.http_status(),
            error: e.error.as_str().into(),
            error_description: e.error_description.map(|d| d.into_owned()),
        }),
        AuthorizationError::Redirect(r) => AuthorizeError::Redirect(r.location()),
    }
}

fn wire_error(e: oauth_as::ErrorResponse) -> OAuthError {
    OAuthError {
        status: e.http_status(),
        error: e.error.as_str().into(),
        error_description: e.error_description.map(|d| d.into_owned()),
    }
}

fn scopes(set: &ScopeSet) -> Vec<String> {
    set.iter().map(|s| s.as_str().to_string()).collect()
}

fn resources(form: &Params) -> Vec<String> {
    form.iter()
        .filter(|(k, _)| k == "resource")
        .map(|(_, v)| v.clone())
        .collect()
}

/// The token request a form describes. Only the grants clients here use.
fn token_request(form: &Params) -> Result<TokenRequest, OAuthError> {
    let client_id = ClientId::new(
        param(form, "client_id")
            .ok_or_else(|| OAuthError::invalid_request("client_id is missing."))?,
    );
    let client_secret = param(form, "client_secret").map(str::to_string);
    let owned = |k: &str| param(form, k).map(str::to_string);
    match param(form, "grant_type") {
        Some("authorization_code") => Ok(TokenRequest::AuthorizationCode {
            client_id,
            client_secret,
            code: owned("code")
                .ok_or_else(|| OAuthError::invalid_request("code is missing."))
                .and_then(|c| issued_shape(&c).then_some(c).ok_or_else(unknown_grant))?,
            redirect_uri: owned("redirect_uri"),
            code_verifier: owned("code_verifier"),
        }),
        Some("refresh_token") => Ok(TokenRequest::RefreshToken {
            client_id,
            client_secret,
            refresh_token: owned("refresh_token")
                .ok_or_else(|| OAuthError::invalid_request("refresh_token is missing."))
                .and_then(|t| issued_shape(&t).then_some(t).ok_or_else(unknown_grant))?,
            scope: match param(form, "scope") {
                Some(s) => Some(ScopeSet::parse(s).map_err(|_| {
                    OAuthError::new(400, "invalid_scope", "The scope isn't valid.")
                })?),
                None => None,
            },
        }),
        Some(_) => Err(OAuthError::new(
            400,
            "unsupported_grant_type",
            "Only authorization_code and refresh_token are offered.",
        )),
        None => Err(OAuthError::invalid_request("grant_type is missing.")),
    }
}

/// The crate issues codes and tokens as 256 random bits in lowercase hex.
/// Has the shape of an issued secret but was never issued (32 random bytes
/// are never all zero in practice), for a revocation of a foreign value.
const NEVER_ISSUED: &str = "0000000000000000000000000000000000000000000000000000000000000000";

fn issued_shape(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn unknown_grant() -> OAuthError {
    OAuthError::new(
        400,
        "invalid_grant",
        "The grant is invalid, expired or revoked.",
    )
}

fn utc(t: std::time::SystemTime) -> DateTime<Utc> {
    let d = t.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    DateTime::from_timestamp(d.as_secs() as i64, d.subsec_nanos()).unwrap_or_default()
}

impl<S: Storage + Grants + 'static, C: Clock + Clone + 'static> AuthorizationServer
    for Embedded<S, C>
{
    fn name(&self) -> &'static str {
        "oauth-as"
    }

    /// The crate's document, minus what the site doesn't serve: it lists the
    /// device and client-credentials grants whatever the clients use.
    fn metadata(&self) -> Value {
        let mut m = serde_json::to_value(self.server.metadata()).unwrap_or_default();
        if let Some(m) = m.as_object_mut() {
            m.remove("device_authorization_endpoint");
            m.insert(
                "grant_types_supported".into(),
                serde_json::json!(["authorization_code", "refresh_token"]),
            );
        }
        m
    }

    fn authorize<'a>(&'a self, query: &'a Params) -> AsFuture<'a, Result<Consent, AuthorizeError>> {
        Box::pin(async move {
            let v = self.validated(query).await?;
            let client = self
                .server
                .store()
                .get_client(&v.client_id)
                .await
                .ok()
                .flatten();
            Ok(Consent {
                client_id: v.client_id.as_str().to_string(),
                client_name: client.and_then(|c| c.name.clone()),
                redirect_uri: v.redirect_uri.clone(),
                scopes: scopes(&v.scope),
                resource: v.resource.clone(),
            })
        })
    }

    fn approve<'a>(
        &'a self,
        query: &'a Params,
        user_id: Uuid,
        granted: &'a [String],
    ) -> AsFuture<'a, Result<String, AuthorizeError>> {
        Box::pin(async move {
            let mut v = self.validated(query).await?;
            // Only ever narrow, and only `scope`: the rest of the validated
            // request is what the crate checked.
            if granted.is_empty() || granted.iter().any(|s| !v.scope.contains(s)) {
                return Err(AuthorizeError::Direct(OAuthError::invalid_request(
                    "Choose at least one of the requested permissions.",
                )));
            }
            v.scope = ScopeSet::parse(&granted.join(" ")).map_err(|_| {
                AuthorizeError::Direct(OAuthError::invalid_request("The scope isn't valid."))
            })?;
            let redirect = v.redirect_uri.clone();
            let response = self
                .server
                .issue_authorization_code(UserApproval::granted(&v, user_id.to_string()))
                .await
                .map_err(authorize_error)?;
            Ok(response.location(&redirect))
        })
    }

    fn deny<'a>(&'a self, query: &'a Params) -> AsFuture<'a, Result<String, AuthorizeError>> {
        Box::pin(async move { Ok(self.validated(query).await?.denied().location()) })
    }

    fn token<'a>(&'a self, form: &'a Params) -> AsFuture<'a, Result<Value, OAuthError>> {
        Box::pin(async move {
            let request = token_request(form)?;
            if let Some(id) = param(form, "client_id")
                && !self.permitted(id).await?
            {
                return Err(blocked());
            }
            let resources = resources(form);
            let context =
                TokenRequestContext::new(ClientCredential::secret(param(form, "client_secret")))
                    .with_resources(&resources);
            let response = self
                .server
                .token_with_context(request, context)
                .await
                .map_err(wire_error)?;
            serde_json::to_value(response)
                .map_err(|e| OAuthError::new(500, "server_error", e.to_string()))
        })
    }

    fn revoke<'a>(&'a self, form: &'a Params) -> AsFuture<'a, Result<(), OAuthError>> {
        Box::pin(async move {
            let client_id = ClientId::new(
                param(form, "client_id")
                    .ok_or_else(|| OAuthError::invalid_request("client_id is missing."))?,
            );
            let token = param(form, "token")
                .ok_or_else(|| OAuthError::invalid_request("token is missing."))?;
            // Not one of ours: unknown tokens succeed (RFC 7009 §2.2), but only
            // once the client has authenticated (§2.1), so a value that can't
            // be a token goes on as one that was never issued.
            let token = if issued_shape(token) {
                token
            } else {
                NEVER_ISSUED
            };
            let hint = param(form, "token_type_hint").and_then(|h| h.parse::<TokenTypeHint>().ok());
            self.server
                .revoke(&client_id, param(form, "client_secret"), token, hint)
                .await
                .map_err(wire_error)
        })
    }

    fn sweep(&self) -> AsFuture<'_, Result<u64, OAuthError>> {
        Box::pin(async move {
            self.server
                .store()
                .sweep_expired(self.clock.now())
                .await
                .map_err(|e| OAuthError::new(500, "server_error", e.to_string()))
        })
    }

    fn register<'a>(&'a self, metadata: &'a Value) -> AsFuture<'a, Result<Value, OAuthError>> {
        Box::pin(async move {
            let mut m: oauth_as::ClientMetadata = serde_json::from_value(metadata.clone())
                .map_err(|_| {
                    OAuthError::new(
                        400,
                        "invalid_client_metadata",
                        "The registration isn't valid client metadata.",
                    )
                })?;
            // A client that names no scope may ask for any; the user chooses.
            if m.scope.is_none() {
                m.scope = Some(self.endpoints.scopes.join(" "));
            }
            let info = self
                .server
                .register_dynamic_client(&m, None)
                .await
                .map_err(|f| match f {
                    oauth_as::RegistrationFailure::Disabled => OAuthError::new(
                        404,
                        "invalid_request",
                        "Dynamic client registration isn't offered.",
                    ),
                    oauth_as::RegistrationFailure::Unauthorized => OAuthError::new(
                        400,
                        "invalid_redirect_uri",
                        "This site doesn't accept registrations for these redirect URIs.",
                    ),
                    oauth_as::RegistrationFailure::Invalid(e) => OAuthError {
                        status: 400,
                        error: e.error.as_str().into(),
                        error_description: e.error_description.map(|d| d.into_owned()),
                    },
                    other => OAuthError::new(500, "server_error", other.to_string()),
                })?;
            serde_json::to_value(info)
                .map_err(|e| OAuthError::new(500, "server_error", e.to_string()))
        })
    }

    fn validate<'a>(
        &'a self,
        access_token: &'a str,
        resource: &'a str,
    ) -> AsFuture<'a, Result<Option<Grant>, OAuthError>> {
        Box::pin(async move {
            if !issued_shape(access_token) {
                return Ok(None);
            }
            let Some(t) = self
                .server
                .introspect(access_token)
                .await
                .map_err(|e| OAuthError::new(500, "server_error", e.to_string()))?
            else {
                return Ok(None);
            };
            if !t.resource.iter().any(|r| r == resource) {
                return Ok(None);
            }
            // Every token here comes from a user's consent: no subject, no grant.
            let Some(user_id) = t.subject.as_deref().and_then(|s| Uuid::parse_str(s).ok()) else {
                return Ok(None);
            };
            if !self.permitted(t.client_id.as_str()).await? {
                return Ok(None);
            }
            Ok(Some(Grant {
                user_id,
                client_id: t.client_id.as_str().to_string(),
                scopes: scopes(&t.scope),
                expires_at: utc(t.expires_at),
            }))
        })
    }
}
