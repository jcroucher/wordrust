//! The fallback [`AuthorizationServer`]: an Ory Hydra sidecar (ADR-010). A
//! stub until the E13-08 review decides between it and [`super::embedded`].
//!
//! With Hydra the protocol endpoints are Hydra's own (`/oauth2/auth`,
//! `/oauth2/token`, `/oauth2/revoke`), so this adapter publishes Hydra's
//! metadata and refuses the calls wordrust would otherwise serve. A real
//! adapter would instead:
//!
//! - `authorize`/`approve`/`deny`: answer Hydra's login and consent
//!   challenges through its admin API (`/admin/oauth2/auth/requests/login`,
//!   `…/consent`, accept or reject), with the user picking the scopes;
//! - `validate`: call admin introspection (`/admin/oauth2/introspect`) and
//!   check `aud` against the resource;
//! - `register`: Hydra's own DCR, or admin client creation for CIMD.

use serde_json::{Value, json};
use uuid::Uuid;

use super::{AsFuture, AuthorizationServer, AuthorizeError, Consent, Grant, OAuthError, Params};

#[derive(Debug, Clone)]
pub struct Hydra {
    /// Hydra's public URL (the issuer), without a trailing slash.
    pub public_url: String,
    /// Hydra's admin URL; never exposed to clients.
    pub admin_url: String,
}

fn stub() -> OAuthError {
    OAuthError::unavailable("The Hydra adapter isn't implemented yet.")
}

impl AuthorizationServer for Hydra {
    fn name(&self) -> &'static str {
        "hydra"
    }

    fn metadata(&self) -> Value {
        let base = self.public_url.trim_end_matches('/');
        json!({
            "issuer": base,
            "authorization_endpoint": format!("{base}/oauth2/auth"),
            "token_endpoint": format!("{base}/oauth2/token"),
            "revocation_endpoint": format!("{base}/oauth2/revoke"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "authorization_response_iss_parameter_supported": true,
        })
    }

    fn authorize<'a>(&'a self, _: &'a Params) -> AsFuture<'a, Result<Consent, AuthorizeError>> {
        Box::pin(async { Err(AuthorizeError::Direct(stub())) })
    }

    fn approve<'a>(
        &'a self,
        _: &'a Params,
        _: Uuid,
        _: &'a [String],
    ) -> AsFuture<'a, Result<String, AuthorizeError>> {
        Box::pin(async { Err(AuthorizeError::Direct(stub())) })
    }

    fn deny<'a>(&'a self, _: &'a Params) -> AsFuture<'a, Result<String, AuthorizeError>> {
        Box::pin(async { Err(AuthorizeError::Direct(stub())) })
    }

    fn token<'a>(&'a self, _: &'a Params) -> AsFuture<'a, Result<Value, OAuthError>> {
        Box::pin(async { Err(stub()) })
    }

    fn revoke<'a>(&'a self, _: &'a Params) -> AsFuture<'a, Result<(), OAuthError>> {
        Box::pin(async { Err(stub()) })
    }

    /// Hydra's own janitor (`hydra janitor`) reclaims its tables.
    fn sweep(&self) -> AsFuture<'_, Result<u64, OAuthError>> {
        Box::pin(async { Ok(0) })
    }

    fn validate<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
    ) -> AsFuture<'a, Result<Option<Grant>, OAuthError>> {
        Box::pin(async { Err(stub()) })
    }
}
