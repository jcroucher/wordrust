//! Personal access tokens for MCP (E13-03).
//!
//! - A token is `wrpat_` + 64 hex characters (256 CSPRNG bits). The prefix lets
//!   secret scanners (gitleaks) catch a leaked token.
//! - Only the SHA-256 digest is stored; the plaintext is returned once.
//! - A token carries a role ceiling (at most the user's role) and a set of
//!   [`Scope`]s. On every request the effective role is the lower of the
//!   ceiling and the user's *current* role, so demoting a user demotes their
//!   tokens.
//! - Tokens expire (at most [`MAX_DAYS`]) and can be revoked; both take effect on
//!   the next request.
//! - A token is never a session: it can't step up, so it can never approve,
//!   deploy or roll back (those need [`crate::auth::step_up::require_step_up`]
//!   on a cookie session).

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::Role;
use crate::error::{ApiError, ApiResult};
use crate::extension::permission::rank;
use crate::objects::Actor;

pub const TOKEN_PREFIX: &str = "wrpat_";
/// Longest allowed lifetime.
pub const MAX_DAYS: i64 = 365;
/// Lifetime when none is given.
pub const DEFAULT_DAYS: i64 = 90;

/// What a token may be used for. Each scope is further limited by the token's
/// effective role, through the same checks REST uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub enum Scope {
    /// List and read content.
    #[serde(rename = "content:read")]
    ContentRead,
    /// Create, edit and trash content (drafts).
    #[serde(rename = "content:write")]
    ContentWrite,
    /// Make content public (status `published` or `scheduled`).
    #[serde(rename = "content:publish")]
    ContentPublish,
    /// Run module queries.
    #[serde(rename = "modules:query")]
    ModulesQuery,
    /// Run module commands.
    #[serde(rename = "modules:command")]
    ModulesCommand,
    /// Run module commands and queries whose contract permission is `admin`
    /// (E13-12). Admin tokens only: without it, an admin's token can't reach
    /// them, so a client given the editor scopes gets an editor's tools.
    #[serde(rename = "modules:admin")]
    ModulesAdmin,
    /// Read diagnostics: the email delivery log, status only (E09b-04).
    /// Admin tokens only.
    #[serde(rename = "diagnostics:read")]
    DiagnosticsRead,
    /// Ask the AI builder for a change (E13-05). Admin tokens only; it can't
    /// approve or deploy anything.
    #[serde(rename = "changes:create")]
    ChangesCreate,
}

impl Scope {
    pub const ALL: [Scope; 8] = [
        Scope::ContentRead,
        Scope::ContentWrite,
        Scope::ContentPublish,
        Scope::ModulesQuery,
        Scope::ModulesCommand,
        Scope::ModulesAdmin,
        Scope::DiagnosticsRead,
        Scope::ChangesCreate,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Scope::ContentRead => "content:read",
            Scope::ContentWrite => "content:write",
            Scope::ContentPublish => "content:publish",
            Scope::ModulesQuery => "modules:query",
            Scope::ModulesCommand => "modules:command",
            Scope::ModulesAdmin => "modules:admin",
            Scope::DiagnosticsRead => "diagnostics:read",
            Scope::ChangesCreate => "changes:create",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|x| x.as_str() == s)
    }

    /// Whether `role` can use this scope at all (E13-12). Admin-only module
    /// contracts, diagnostics and change requests are an admin's; the rest
    /// are open to every staff role,
    /// and the role checks REST applies narrow them further per tool.
    pub fn usable_by(self, role: Role) -> bool {
        match self {
            Scope::ModulesAdmin | Scope::DiagnosticsRead | Scope::ChangesCreate => {
                role == Role::Admin
            }
            _ => role.is_staff(),
        }
    }
}

/// The scopes `role` can use, of `scopes`: a token's effective permissions
/// are the intersection of its scopes and its role.
pub fn effective(scopes: impl IntoIterator<Item = Scope>, role: Role) -> Vec<Scope> {
    scopes.into_iter().filter(|s| s.usable_by(role)).collect()
}

/// Parses scope names; unknown names are a field error on `scopes`.
pub fn parse_scopes<S: AsRef<str>>(names: &[S]) -> ApiResult<Vec<Scope>> {
    let mut out = Vec::new();
    for n in names {
        let s = Scope::parse(n.as_ref().trim()).ok_or_else(|| {
            ApiError::field("scopes", format!("Unknown scope {}.", n.as_ref().trim()))
        })?;
        if !out.contains(&s) {
            out.push(s);
        }
    }
    if out.is_empty() {
        return Err(ApiError::field("scopes", "Choose at least one scope."));
    }
    out.sort();
    Ok(out)
}

/// The caller behind a valid token, inserted into MCP request extensions.
#[derive(Debug, Clone)]
pub struct Principal {
    /// The PAT's id; `None` for an OAuth access token.
    pub token_id: Option<Uuid>,
    /// The OAuth client the access token was issued to; `None` for a PAT.
    pub client_id: Option<String>,
    pub user_id: Uuid,
    /// The lower of the token's ceiling and the user's current role.
    pub role: Role,
    /// The token's scopes that `role` can use ([`effective`]).
    pub scopes: Vec<Scope>,
}

impl Principal {
    pub fn has(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }

    /// The actor writes and invocations run as.
    pub fn actor(&self) -> Actor {
        Actor {
            id: self.user_id,
            role: self.role,
        }
    }
}

/// A token as listed (never the secret or its hash).
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct TokenInfo {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    /// Last four characters of the token.
    pub hint: String,
    pub role: String,
    pub scopes: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

/// A new token: the plaintext (shown once) and its listing.
#[derive(Debug, Clone, Serialize)]
pub struct Created {
    pub token: String,
    #[serde(flatten)]
    pub info: TokenInfo,
}

pub struct NewToken<'a> {
    pub name: &'a str,
    /// Defaults to the user's role; must not exceed it.
    pub role: Option<Role>,
    pub scopes: Vec<Scope>,
    /// Defaults to [`DEFAULT_DAYS`]; 1..=[`MAX_DAYS`].
    pub days: Option<i64>,
}

fn digest(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Mints a token for `user` (whose role is `user_role`). Callers check that the
/// request is allowed (a stepped-up session, or the operator CLI).
pub async fn create(
    pool: &PgPool,
    user_id: Uuid,
    user_role: Role,
    new: NewToken<'_>,
) -> ApiResult<Created> {
    let name = new.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::field(
            "name",
            "Give the token a name (1–100 characters).",
        ));
    }
    let role = new.role.unwrap_or(user_role);
    if rank(role) > rank(user_role) {
        return Err(ApiError::field(
            "role",
            "A token can't have a higher role than its owner.",
        ));
    }
    if new.scopes.is_empty() {
        return Err(ApiError::field("scopes", "Choose at least one scope."));
    }
    let days = new.days.unwrap_or(DEFAULT_DAYS);
    if !(1..=MAX_DAYS).contains(&days) {
        return Err(ApiError::field(
            "expires_in_days",
            format!("Choose between 1 and {MAX_DAYS} days."),
        ));
    }
    let token = format!("{TOKEN_PREFIX}{}", hex::encode(rand::random::<[u8; 32]>()));
    let hint = token[token.len() - 4..].to_string();
    let scopes: Vec<String> = new.scopes.iter().map(|s| s.as_str().to_string()).collect();
    let info: TokenInfo = sqlx::query_as(
        "INSERT INTO mcp_tokens (id, user_id, name, token_hash, hint, role, scopes, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING id, user_id, name, hint, role, scopes, created_at, expires_at,
                   last_used_at, revoked_at",
    )
    .bind(Uuid::now_v7())
    .bind(user_id)
    .bind(name)
    .bind(digest(&token))
    .bind(&hint)
    .bind(role.as_str())
    .bind(&scopes)
    .bind(Utc::now() + Duration::days(days))
    .fetch_one(pool)
    .await?;
    Ok(Created { token, info })
}

/// `user`'s tokens, newest first (including revoked and expired ones).
pub async fn list(pool: &PgPool, user_id: Uuid) -> sqlx::Result<Vec<TokenInfo>> {
    sqlx::query_as(
        "SELECT id, user_id, name, hint, role, scopes, created_at, expires_at,
                last_used_at, revoked_at
           FROM mcp_tokens WHERE user_id = $1 ORDER BY created_at DESC, id DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn find(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<TokenInfo>> {
    sqlx::query_as(
        "SELECT id, user_id, name, hint, role, scopes, created_at, expires_at,
                last_used_at, revoked_at
           FROM mcp_tokens WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Revokes token `id`. Returns false if it doesn't exist or was already revoked.
pub async fn revoke(pool: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    let n = sqlx::query(
        "UPDATE mcp_tokens SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(id)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// Why a bearer token was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Not a `wrpat_` token, unknown, revoked or expired. Callers don't say which.
    Invalid,
}

/// Resolves a bearer token to its principal, or refuses it. Also records
/// last use.
pub async fn authenticate(pool: &PgPool, token: &str) -> ApiResult<Result<Principal, Refused>> {
    let Some(secret) = token.strip_prefix(TOKEN_PREFIX) else {
        return Ok(Err(Refused::Invalid));
    };
    if secret.len() != 64 || !secret.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(Err(Refused::Invalid));
    }
    let hash = digest(token);
    type Row = (
        Uuid,
        Uuid,
        String,
        String,
        Vec<String>,
        DateTime<Utc>,
        Option<DateTime<Utc>>,
        String,
    );
    // The lookup is by digest (indexed). The digest is compared again in
    // constant time below, so the match never rests on a short-circuiting
    // comparison of secret-derived bytes.
    let row: Option<Row> = sqlx::query_as(
        "SELECT t.id, t.user_id, t.token_hash, t.role, t.scopes, t.expires_at, t.revoked_at,
                u.role
           FROM mcp_tokens t JOIN users u ON u.id = t.user_id
          WHERE t.token_hash = $1",
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?;
    let Some((id, user_id, stored, ceiling, scopes, expires_at, revoked_at, user_role)) = row
    else {
        return Ok(Err(Refused::Invalid));
    };
    if !constant_time_eq(stored.as_bytes(), hash.as_bytes())
        || revoked_at.is_some()
        || expires_at <= Utc::now()
    {
        return Ok(Err(Refused::Invalid));
    }
    let (Some(ceiling), Some(user_role)) = (Role::parse(&ceiling), Role::parse(&user_role)) else {
        return Ok(Err(Refused::Invalid));
    };
    let role = if rank(ceiling) <= rank(user_role) {
        ceiling
    } else {
        user_role
    };
    let scopes = effective(scopes.iter().filter_map(|s| Scope::parse(s)), role);
    // Last use is advisory: at most one write a minute per token.
    sqlx::query(
        "UPDATE mcp_tokens SET last_used_at = now()
          WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(Ok(Principal {
        token_id: Some(id),
        client_id: None,
        user_id,
        role,
        scopes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_scopes_are_what_the_role_can_use() {
        let admin_only = [
            Scope::ModulesAdmin,
            Scope::DiagnosticsRead,
            Scope::ChangesCreate,
        ];
        assert_eq!(effective(Scope::ALL, Role::Admin), Scope::ALL);
        for role in [Role::Editor, Role::Author] {
            let e = effective(Scope::ALL, role);
            assert!(admin_only.iter().all(|s| !e.contains(s)), "{role:?}");
            assert_eq!(e.len(), Scope::ALL.len() - admin_only.len());
        }
        assert!(effective(Scope::ALL, Role::Subscriber).is_empty());
    }

    #[test]
    fn scopes_parse_dedupe_and_reject_unknown() {
        let s = parse_scopes(&["content:write", "content:read", "content:write"]).unwrap();
        assert_eq!(s, [Scope::ContentRead, Scope::ContentWrite]);
        assert!(parse_scopes(&["users:read"]).is_err());
        assert!(parse_scopes::<&str>(&[]).is_err());
        for s in Scope::ALL {
            assert_eq!(Scope::parse(s.as_str()), Some(s));
        }
    }

    #[test]
    fn digests_hide_the_secret() {
        let t = format!("{TOKEN_PREFIX}{}", "ab".repeat(32));
        let d = digest(&t);
        assert_eq!(d.len(), 64);
        assert!(!d.contains(&t[TOKEN_PREFIX.len()..]));
        assert!(constant_time_eq(d.as_bytes(), digest(&t).as_bytes()));
        assert!(!constant_time_eq(b"a", b"b"));
    }
}
