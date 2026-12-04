//! The OAuth 2.1 authorization server for MCP (E13 stage 2, ADR-010), behind
//! the [`AuthorizationServer`] trait so the implementation can change without
//! touching the endpoints or the `/mcp` middleware.
//!
//! - [`embedded::Embedded`] runs the `oauth-as` crate in process (chosen in
//!   the E13-08 review, docs/security/oauth-as-review.md), on the Postgres
//!   [`store::PgStore`].
//! - [`hydra::Hydra`] is the fallback: an Ory Hydra sidecar. A stub for now
//!   that publishes Hydra's metadata and refuses everything else.
//!
//! The trait speaks the wire: query and form pairs in, redirect locations and
//! JSON documents out, so the axum handlers stay thin and every adapter is
//! tested the same way. What only wordrust knows (who is logged in, which
//! scopes they pick on the consent screen) comes in as arguments.
//!
//! Evaluation: [docs/research/oauth-as-evaluation.md](../../../../docs/research/oauth-as-evaluation.md).

pub mod cimd;
pub mod embedded;
pub mod http;
pub mod hydra;
pub mod policy;
pub mod store;

use std::future::Future;
use std::pin::Pin;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

/// The job that sweeps expired codes, tokens and barriers (every 10 minutes).
pub const SWEEP_JOB: &str = "core.oauth.sweep";

pub type AsFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Query or form parameters in wire order (`resource` may repeat, RFC 8707).
pub type Params = [(String, String)];

/// An OAuth error document (RFC 6749 §5.2) and its HTTP status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OAuthError {
    #[serde(skip)]
    pub status: u16,
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_description: Option<String>,
}

impl OAuthError {
    pub fn new(status: u16, error: &str, description: impl Into<String>) -> Self {
        OAuthError {
            status,
            error: error.into(),
            error_description: Some(description.into()),
        }
    }

    pub fn invalid_request(description: impl Into<String>) -> Self {
        Self::new(400, "invalid_request", description)
    }

    /// For a feature the adapter doesn't offer.
    pub fn unavailable(description: impl Into<String>) -> Self {
        Self::new(503, "temporarily_unavailable", description)
    }

    pub fn body(&self) -> Value {
        json!(self)
    }
}

/// Why an authorization request didn't reach the consent screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthorizeError {
    /// The client or its redirect URI couldn't be trusted: show the error to
    /// the user and never redirect (RFC 6749 §4.1.2.1).
    Direct(OAuthError),
    /// Anything else: send the user back to the client with the error (and
    /// `iss`, RFC 9207). The value is the full `Location`.
    Redirect(String),
}

/// A validated authorization request: what the consent screen shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Consent {
    pub client_id: String,
    /// The client's own name, when it gave one. Shown as the client's claim,
    /// never as something wordrust vouches for.
    pub client_name: Option<String>,
    pub redirect_uri: String,
    /// Scopes the client asked for (or its defaults); the user picks a subset.
    pub scopes: Vec<String>,
    /// RFC 8707 resources the token will be bound to.
    pub resource: Vec<String>,
}

/// An access token that's valid for the resource that asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub user_id: Uuid,
    pub client_id: String,
    pub scopes: Vec<String>,
    pub expires_at: DateTime<Utc>,
}

/// The authorization server, as wordrust uses it. Object safe, so the site
/// picks an adapter at startup and holds `Arc<dyn AuthorizationServer>`.
pub trait AuthorizationServer: Send + Sync {
    /// Short name for logs and diagnostics.
    fn name(&self) -> &'static str;

    /// The RFC 8414 metadata document.
    fn metadata(&self) -> Value;

    /// Validates an authorization request (the `/authorize` query). `Ok` means
    /// show the consent screen.
    fn authorize<'a>(&'a self, query: &'a Params) -> AsFuture<'a, Result<Consent, AuthorizeError>>;

    /// The user approved. `query` is the original request, validated again
    /// here (nothing the consent form carried is trusted); `granted` must be a
    /// non-empty subset of the scopes the request asked for. Returns the
    /// redirect `Location` with the code, `state` and `iss`.
    fn approve<'a>(
        &'a self,
        query: &'a Params,
        user_id: Uuid,
        granted: &'a [String],
    ) -> AsFuture<'a, Result<String, AuthorizeError>>;

    /// The user refused: the `Location` carrying `access_denied`.
    fn deny<'a>(&'a self, query: &'a Params) -> AsFuture<'a, Result<String, AuthorizeError>>;

    /// The token endpoint: the form in, the JSON token response out.
    fn token<'a>(&'a self, form: &'a Params) -> AsFuture<'a, Result<Value, OAuthError>>;

    /// RFC 7009 revocation. Unknown tokens succeed, as the RFC says.
    fn revoke<'a>(&'a self, form: &'a Params) -> AsFuture<'a, Result<(), OAuthError>>;

    /// The resource server's check: `Some` only for a live access token whose
    /// audience includes `resource` (RFC 8707: a token for anything else is
    /// refused, never passed through).
    fn validate<'a>(
        &'a self,
        access_token: &'a str,
        resource: &'a str,
    ) -> AsFuture<'a, Result<Option<Grant>, OAuthError>>;

    /// Removes expired codes, tokens and revocation barriers; returns how
    /// many. Run by the `core.oauth.sweep` job.
    fn sweep(&self) -> AsFuture<'_, Result<u64, OAuthError>>;

    /// RFC 7591 dynamic registration, deprecated by MCP 2026-07-28 and kept
    /// only for older clients (E13-11). Off unless an adapter offers it.
    fn register<'a>(&'a self, _metadata: &'a Value) -> AsFuture<'a, Result<Value, OAuthError>> {
        Box::pin(async {
            Err(OAuthError::new(
                400,
                "invalid_request",
                "Dynamic client registration isn't offered.",
            ))
        })
    }
}

/// The value of the first `key` in `params`.
pub(crate) fn param<'a>(params: &'a Params, key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}
