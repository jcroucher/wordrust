//! [`oauth_as::Storage`] on Postgres (E13-09), for [`super::embedded::Embedded`].
//!
//! - **No secret at rest.** Codes, access and refresh tokens are keyed by the
//!   SHA-256 of the secret and the record's own copy is blanked; a read puts
//!   back the secret the caller looked it up with. A consumed code remembers
//!   what it minted (replay revokes those) as [`MARK`]`<sha256>` references,
//!   which `get_refresh_token` and `delete_token` resolve. The wire never
//!   reaches the store with one: the adapter accepts only the crate's 64-hex
//!   secrets ([`super::embedded`]), so a leaked hash isn't a token.
//! - **Atomicity** comes from the database: every write runs in a
//!   `SERIALIZABLE` transaction, retried on serialization failures, so a
//!   revocation and an issuance in flight can't both win, and `take_*` is one
//!   `DELETE … RETURNING`.
//! - **Instants** are nanoseconds since the epoch, so barrier comparisons are
//!   the crate's to the nanosecond.
//! - **Device grants** stay in an in-process [`MemoryStorage`]: the device flow
//!   isn't offered (no endpoint, no client may use the grant), so nothing ever
//!   writes one; the delegate only keeps the trait whole.
//! - Refresh retry windows (`ServerConfig::refresh_retry_window`) stay off: a
//!   retry record carries the reissued tokens in plaintext, so one is refused.
//!
//! Checked by the crate's own conformance harness
//! (`crates/cms-core/tests/oauth_store.rs`).

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use oauth_as::{
    AuthorizationCodeRecord, AuthorizationCodeState, Client, ClientId, DeviceGrant,
    DeviceGrantState, IssuedToken, MemoryStorage, RefreshTokenRecord, RevocationWindow, Storage,
    StorageError, WriteOutcome,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};

/// How a consumed code refers to the tokens it minted.
pub const MARK: &str = "sha256:";

const RETRIES: u32 = 16;

#[derive(Clone)]
pub struct PgStore {
    pool: PgPool,
    devices: Arc<MemoryStorage>,
}

impl PgStore {
    pub fn new(pool: PgPool) -> Self {
        PgStore {
            pool,
            devices: Arc::default(),
        }
    }
}

impl PgStore {
    /// Whether a live refresh or access token was issued to `client_id`.
    pub async fn client_has_grants(&self, client_id: &str) -> Result<bool, StorageError> {
        let now = ns(SystemTime::now());
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM oauth_refresh_tokens
                             WHERE client_id = $1 AND (expires_ns IS NULL OR expires_ns > $2))
                 OR EXISTS (SELECT 1 FROM oauth_access_tokens
                             WHERE client_id = $1 AND expires_ns > $2)",
        )
        .bind(client_id)
        .bind(now)
        .fetch_one(&self.pool)
        .await
        .map_err(storage)
    }

    /// Deletes self-registered clients that no code or token refers to:
    /// metadata-document clients last stored over a day ago (the next
    /// sign-in fetches them again), and dynamically registered clients over
    /// [`IDLE_DCR_DAYS`] old (the client registers again). Bounds what minting
    /// document URLs or registrations can leave behind (E13-11, E13-14).
    /// `created_at` is when a client's record was last written (`put_client`
    /// updates it). Clients an operator added are never swept.
    pub async fn sweep_idle_clients(&self) -> Result<u64, StorageError> {
        sqlx::query(
            "DELETE FROM oauth_clients c
              WHERE ((c.client_id LIKE 'https://%' AND c.created_at < now() - interval '1 day')
                  OR (jsonb_typeof(c.record->'registration') = 'object'
                      AND c.created_at < now() - make_interval(days => $1)))
                AND NOT EXISTS (SELECT 1 FROM oauth_codes WHERE client_id = c.client_id)
                AND NOT EXISTS (SELECT 1 FROM oauth_access_tokens WHERE client_id = c.client_id)
                AND NOT EXISTS (SELECT 1 FROM oauth_refresh_tokens WHERE client_id = c.client_id)",
        )
        .bind(IDLE_DCR_DAYS)
        .execute(&self.pool)
        .await
        .map(|r| r.rows_affected())
        .map_err(storage)
    }

    /// The apps `subject` has a live grant with ("connected apps", E13-14),
    /// one per client, oldest grant first.
    pub async fn grants(&self, subject: &str) -> Result<Vec<GrantInfo>, StorageError> {
        let now = ns(SystemTime::now());
        let rows: Vec<(String, Value, Option<Value>)> = sqlx::query_as(
            "SELECT t.client_id, t.record, c.record
               FROM (SELECT client_id, record FROM oauth_refresh_tokens
                      WHERE subject = $1 AND (expires_ns IS NULL OR expires_ns > $2)
                     UNION ALL
                     SELECT client_id, record FROM oauth_access_tokens
                      WHERE subject = $1 AND expires_ns > $2) t
               LEFT JOIN oauth_clients c ON c.client_id = t.client_id",
        )
        .bind(subject)
        .bind(now)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        let mut out: Vec<GrantInfo> = Vec::new();
        for (client_id, record, client) in rows {
            // Both record types carry these three.
            #[derive(serde::Deserialize)]
            struct Grant {
                scope: oauth_as::ScopeSet,
                grant_established_at: SystemTime,
            }
            let g: Grant = from_json(record)?;
            let name = client
                .and_then(|c| from_json::<Client>(c).ok())
                .and_then(|c| c.name);
            let since = chrono::DateTime::<chrono::Utc>::from(g.grant_established_at);
            let scopes = g.scope.iter().map(|s| s.to_string());
            match out.iter_mut().find(|i| i.client_id == client_id) {
                Some(i) => {
                    i.since = i.since.min(since);
                    i.scopes.extend(scopes);
                }
                None => out.push(GrantInfo {
                    client_id,
                    client_name: name,
                    scopes: scopes.collect(),
                    since,
                }),
            }
        }
        for i in &mut out {
            i.scopes.sort();
            i.scopes.dedup();
        }
        out.sort_by(|a, b| a.since.cmp(&b.since).then(a.client_id.cmp(&b.client_id)));
        Ok(out)
    }
}

/// Days an unused dynamically registered client is kept.
pub const IDLE_DCR_DAYS: i32 = 7;

/// One connected app, as its user sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GrantInfo {
    pub client_id: String,
    /// The client's own claim; wordrust doesn't vouch for it.
    pub client_name: Option<String>,
    pub scopes: Vec<String>,
    /// When the user first consented (refreshes don't move it).
    pub since: chrono::DateTime<chrono::Utc>,
}

/// A client's record, refusing one that carries its secret in plaintext:
/// confidential clients are stored with `ConfidentialSecretHash` only.
fn client_json(client: &Client) -> Result<Value, StorageError> {
    if matches!(client.auth, oauth_as::ClientAuth::ConfidentialSecret { .. }) {
        return Err(StorageError::new(
            "a client secret is stored only as its hash (ClientAuth::ConfidentialSecretHash)",
        ));
    }
    to_json(client)
}

/// A public client (PKCE, no secret) allowed every scope wordrust offers and
/// defaulting to `content:read`, for `cms oauth client add`. Until E13-11 this
/// is how a client gets registered.
pub fn public_client(
    id: &str,
    name: Option<&str>,
    redirect_uris: &[String],
) -> Result<Client, StorageError> {
    let all: Vec<&str> = crate::mcp::tokens::Scope::ALL
        .iter()
        .map(|s| s.as_str())
        .collect();
    let scopes =
        |s: &str| oauth_as::ScopeSet::parse(s).map_err(|e| StorageError::new(e.to_string()));
    if super::cimd::is_document_url(id) {
        return Err(StorageError::new(
            "an https client ID is a client ID metadata document; such clients register themselves",
        ));
    }
    if id.is_empty() || redirect_uris.is_empty() {
        return Err(StorageError::new(
            "a client needs an id and at least one redirect URI",
        ));
    }
    Ok(Client {
        client_id: ClientId::new(id),
        auth: oauth_as::ClientAuth::Public,
        grant_types: vec![
            oauth_as::GrantType::AuthorizationCode,
            oauth_as::GrantType::RefreshToken,
        ],
        redirect_uris: redirect_uris.to_vec(),
        allowed_scopes: scopes(&all.join(" "))?,
        default_scopes: scopes("content:read")?,
        name: name.map(str::to_owned),
        registration: None,
    })
}

/// The lookup key for a secret (or for a [`MARK`] reference to one).
pub fn key(secret: &str) -> String {
    match secret.strip_prefix(MARK) {
        Some(hash) => hash.to_string(),
        None => hex::encode(Sha256::digest(secret.as_bytes())),
    }
}

fn mark(secret: &str) -> String {
    if secret.starts_with(MARK) {
        secret.to_string()
    } else {
        format!("{MARK}{}", key(secret))
    }
}

fn marked(state: &AuthorizationCodeState) -> AuthorizationCodeState {
    let m = |t: &Option<String>| t.as_deref().map(mark);
    match state {
        AuthorizationCodeState::Issued => AuthorizationCodeState::Issued,
        AuthorizationCodeState::Consumed {
            access_token,
            refresh_token,
        } => AuthorizationCodeState::Consumed {
            access_token: m(access_token),
            refresh_token: m(refresh_token),
        },
        AuthorizationCodeState::Replayed {
            access_token,
            refresh_token,
        } => AuthorizationCodeState::Replayed {
            access_token: m(access_token),
            refresh_token: m(refresh_token),
        },
    }
}

/// Signed nanoseconds since the epoch, saturating.
fn ns(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_nanos()).unwrap_or(i64::MAX),
        Err(e) => i64::try_from(e.duration().as_nanos()).map_or(i64::MIN, |n| -n),
    }
}

fn storage(e: impl std::fmt::Display) -> StorageError {
    StorageError::new(e.to_string())
}

fn to_json<T: Serialize>(v: &T) -> Result<Value, StorageError> {
    serde_json::to_value(v).map_err(storage)
}

fn from_json<T: DeserializeOwned>(v: Value) -> Result<T, StorageError> {
    serde_json::from_value(v).map_err(storage)
}

fn reject_empty(what: &str, value: &str) -> Result<(), StorageError> {
    if value.is_empty() {
        return Err(StorageError::new(format!(
            "a revocation needs a non-empty {what}"
        )));
    }
    Ok(())
}

fn code_row(record: &AuthorizationCodeRecord) -> Result<Value, StorageError> {
    let mut r = record.clone();
    r.code = String::new();
    r.state = marked(&r.state);
    to_json(&r)
}

fn token_row(token: &IssuedToken) -> Result<Value, StorageError> {
    let mut t = token.clone();
    t.access_token = String::new();
    to_json(&t)
}

fn refresh_row(record: &RefreshTokenRecord) -> Result<Value, StorageError> {
    if record.retry.is_some() {
        return Err(StorageError::new(
            "refresh retry records hold reissued tokens and aren't stored",
        ));
    }
    let mut r = record.clone();
    r.refresh_token = String::new();
    to_json(&r)
}

fn code_from(v: Value, code: &str) -> Result<AuthorizationCodeRecord, StorageError> {
    let mut r: AuthorizationCodeRecord = from_json(v)?;
    r.code = code.to_string();
    Ok(r)
}

fn token_from(v: Value, access_token: &str) -> Result<IssuedToken, StorageError> {
    let mut t: IssuedToken = from_json(v)?;
    t.access_token = access_token.to_string();
    Ok(t)
}

fn refresh_from(v: Value, refresh_token: &str) -> Result<RefreshTokenRecord, StorageError> {
    let mut r: RefreshTokenRecord = from_json(v)?;
    r.refresh_token = refresh_token.to_string();
    Ok(r)
}

fn retryable(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .and_then(|d| d.code())
        .is_some_and(|c| c == "40001" || c == "40P01")
}

/// A failure inside a transaction body: database errors are kept apart so
/// serialization failures can be retried.
enum Fail {
    Db(sqlx::Error),
    Store(StorageError),
}

impl From<sqlx::Error> for Fail {
    fn from(e: sqlx::Error) -> Self {
        Fail::Db(e)
    }
}

impl From<StorageError> for Fail {
    fn from(e: StorageError) -> Self {
        Fail::Store(e)
    }
}

/// Constrains an async block's output so `?` inside it converts to [`Fail`].
fn body<T>(f: impl Future<Output = Result<T, Fail>>) -> impl Future<Output = Result<T, Fail>> {
    f
}

/// Runs `$body` in a `SERIALIZABLE` transaction with `$c: &mut PgConnection`,
/// retrying serialization failures. `$body` evaluates to `Result<T, Fail>`;
/// an `Err` or an early `return` rolls back. Yields `Result<T, StorageError>`.
macro_rules! tx {
    ($self:ident, |$c:ident| $body:block) => {{
        let mut attempt = 0u32;
        loop {
            let run = async {
                let mut tx = $self.pool.begin().await?;
                sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
                    .execute(&mut *tx)
                    .await?;
                let out = {
                    let $c: &mut PgConnection = &mut tx;
                    body(async { $body }).await?
                };
                tx.commit().await?;
                Ok::<_, Fail>(out)
            };
            match run.await {
                Ok(v) => break Ok(v),
                Err(Fail::Db(e)) if retryable(&e) && attempt < RETRIES => {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_millis(
                        u64::from(attempt) + rand::random::<u64>() % 4,
                    ))
                    .await;
                }
                Err(Fail::Db(e)) => break Err(storage(e)),
                Err(Fail::Store(e)) => break Err(e),
            }
        }
    }};
}

impl PgStore {
    /// Ends every grant `subject` (a user id) holds, for every client: codes,
    /// access and refresh tokens go, and a consent barrier per client refuses
    /// any issuance already in flight (E13-08 M1/M2). Called wherever a user's
    /// sessions and personal access tokens are revoked. Its own `SERIALIZABLE`
    /// transaction, so it and an issuance can't both win.
    pub async fn revoke_subject(&self, subject: &str) -> Result<u64, StorageError> {
        reject_empty("subject", subject)?;
        let now = SystemTime::now();
        let window = RevocationWindow {
            recorded_at: now,
            // Outlives anything an in-flight request could still write.
            until: now + super::embedded::REFRESH_CHAIN + Duration::from_secs(24 * 3600),
        };
        tx!(self, |c| {
            let clients: Vec<String> = sqlx::query_scalar("SELECT client_id FROM oauth_clients")
                .fetch_all(&mut *c)
                .await?;
            for client in &clients {
                record_barrier(c, "consent", client, subject, window).await?;
            }
            let mut n = 0;
            for table in ["oauth_access_tokens", "oauth_refresh_tokens", "oauth_codes"] {
                n += sqlx::query(sqlx::AssertSqlSafe(format!(
                    "DELETE FROM {table} WHERE subject = $1"
                )))
                .bind(subject)
                .execute(&mut *c)
                .await?
                .rows_affected();
            }
            Ok(n)
        })
    }

    /// Ends `subject`'s grant with one client: its codes and tokens go, and
    /// a consent barrier stops an issuance in flight from bringing one back
    /// (as [`PgStore::revoke_subject`], for one client). The client stays
    /// registered; signing in again asks for consent again.
    pub async fn revoke_grant(&self, subject: &str, client_id: &str) -> Result<u64, StorageError> {
        reject_empty("subject", subject)?;
        reject_empty("client_id", client_id)?;
        let now = SystemTime::now();
        let window = RevocationWindow {
            recorded_at: now,
            until: now + super::embedded::REFRESH_CHAIN + Duration::from_secs(24 * 3600),
        };
        tx!(self, |c| {
            record_barrier(c, "consent", client_id, subject, window).await?;
            let mut n = 0;
            for table in ["oauth_access_tokens", "oauth_refresh_tokens", "oauth_codes"] {
                n += sqlx::query(sqlx::AssertSqlSafe(format!(
                    "DELETE FROM {table} WHERE subject = $1 AND client_id = $2"
                )))
                .bind(subject)
                .bind(client_id)
                .execute(&mut *c)
                .await?
                .rows_affected();
            }
            Ok(n)
        })
    }
}

/// The crate's revocation predicate (`MemoryStorage::is_revoked`): a client
/// barrier covers grants made at or before it, and every grant while the
/// client is gone; a consent barrier covers that user's grants made at or
/// before it; a family barrier covers its family always.
async fn revoked(
    conn: &mut PgConnection,
    client_id: &str,
    family_id: Option<&str>,
    subject: Option<&str>,
    established: SystemTime,
) -> Result<bool, Fail> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM oauth_barriers
                         WHERE kind = 'client' AND scope = $1 AND subject = ''
                           AND (recorded_ns >= $4
                                OR NOT EXISTS (SELECT 1 FROM oauth_clients WHERE client_id = $1)))
             OR ($3::text IS NOT NULL AND EXISTS (
                   SELECT 1 FROM oauth_barriers
                    WHERE kind = 'consent' AND scope = $1 AND subject = $3 AND recorded_ns >= $4))
             OR ($2::text IS NOT NULL AND EXISTS (
                   SELECT 1 FROM oauth_barriers WHERE kind = 'family' AND scope = $2))",
    )
    .bind(client_id)
    .bind(family_id)
    .bind(subject)
    .bind(ns(established))
    .fetch_one(conn)
    .await?)
}

async fn record_barrier(
    conn: &mut PgConnection,
    kind: &str,
    scope: &str,
    subject: &str,
    window: RevocationWindow,
) -> Result<(), Fail> {
    sqlx::query(
        "INSERT INTO oauth_barriers (kind, scope, subject, recorded_ns, until_ns)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (kind, scope, subject) DO UPDATE
            SET recorded_ns = GREATEST(oauth_barriers.recorded_ns, EXCLUDED.recorded_ns),
                until_ns = GREATEST(oauth_barriers.until_ns, EXCLUDED.until_ns)",
    )
    .bind(kind)
    .bind(scope)
    .bind(subject)
    .bind(ns(window.recorded_at))
    .bind(ns(window.until))
    .execute(conn)
    .await?;
    Ok(())
}

async fn upsert_token(conn: &mut PgConnection, token: &IssuedToken) -> Result<(), Fail> {
    sqlx::query(
        "INSERT INTO oauth_access_tokens (token_hash, client_id, subject, family_id, record, expires_ns)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (token_hash) DO UPDATE
            SET client_id = EXCLUDED.client_id, subject = EXCLUDED.subject,
                family_id = EXCLUDED.family_id, record = EXCLUDED.record,
                expires_ns = EXCLUDED.expires_ns",
    )
    .bind(key(&token.access_token))
    .bind(token.client_id.as_str())
    .bind(token.subject.as_deref())
    .bind(token.family_id.as_deref())
    .bind(token_row(token)?)
    .bind(ns(token.expires_at))
    .execute(conn)
    .await?;
    Ok(())
}

async fn upsert_refresh(conn: &mut PgConnection, record: &RefreshTokenRecord) -> Result<(), Fail> {
    sqlx::query(
        "INSERT INTO oauth_refresh_tokens (token_hash, client_id, subject, family_id, record, expires_ns)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (token_hash) DO UPDATE
            SET client_id = EXCLUDED.client_id, subject = EXCLUDED.subject,
                family_id = EXCLUDED.family_id, record = EXCLUDED.record,
                expires_ns = EXCLUDED.expires_ns",
    )
    .bind(key(&record.refresh_token))
    .bind(record.client_id.as_str())
    .bind(record.subject.as_deref())
    .bind(&record.family_id)
    .bind(refresh_row(record)?)
    .bind(record.expires_at.map(ns))
    .execute(conn)
    .await?;
    Ok(())
}

async fn upsert_code(
    conn: &mut PgConnection,
    record: &AuthorizationCodeRecord,
) -> Result<(), Fail> {
    sqlx::query(
        "INSERT INTO oauth_codes (code_hash, client_id, subject, record, expires_ns)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (code_hash) DO UPDATE
            SET client_id = EXCLUDED.client_id, subject = EXCLUDED.subject,
                record = EXCLUDED.record, expires_ns = EXCLUDED.expires_ns",
    )
    .bind(key(&record.code))
    .bind(record.client_id.as_str())
    .bind(&record.subject)
    .bind(code_row(record)?)
    .bind(ns(record.expires_at))
    .execute(conn)
    .await?;
    Ok(())
}

impl Storage for PgStore {
    async fn get_client(&self, client_id: &ClientId) -> Result<Option<Arc<Client>>, StorageError> {
        let row: Option<Value> =
            sqlx::query_scalar("SELECT record FROM oauth_clients WHERE client_id = $1")
                .bind(client_id.as_str())
                .fetch_optional(&self.pool)
                .await
                .map_err(storage)?;
        row.map(|v| from_json(v).map(Arc::new)).transpose()
    }

    async fn put_client(&self, client: Client) -> Result<(), StorageError> {
        let record = client_json(&client)?;
        sqlx::query(
            "INSERT INTO oauth_clients (client_id, record) VALUES ($1, $2)
             ON CONFLICT (client_id) DO UPDATE SET record = EXCLUDED.record, created_at = now()",
        )
        .bind(client.client_id.as_str())
        .bind(record)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    async fn compare_and_swap_client(
        &self,
        expected: &Client,
        updated: Client,
    ) -> Result<bool, StorageError> {
        let record = client_json(&updated)?;
        let id = updated.client_id.as_str();
        tx!(self, |c| {
            let current: Option<Value> = sqlx::query_scalar(
                "SELECT record FROM oauth_clients WHERE client_id = $1 FOR UPDATE",
            )
            .bind(id)
            .fetch_optional(&mut *c)
            .await?;
            match current.map(from_json::<Client>).transpose()? {
                Some(current) if current == *expected => {}
                _ => return Ok(false),
            }
            sqlx::query("UPDATE oauth_clients SET record = $2 WHERE client_id = $1")
                .bind(id)
                .bind(&record)
                .execute(&mut *c)
                .await?;
            Ok(true)
        })
    }

    async fn delete_client(
        &self,
        client_id: &ClientId,
        window: RevocationWindow,
    ) -> Result<bool, StorageError> {
        reject_empty("client_id", client_id.as_str())?;
        let id = client_id.as_str();
        let existed = tx!(self, |c| {
            let n = sqlx::query("DELETE FROM oauth_clients WHERE client_id = $1")
                .bind(id)
                .execute(&mut *c)
                .await?
                .rows_affected();
            record_barrier(c, "client", id, "", window).await?;
            for table in ["oauth_access_tokens", "oauth_refresh_tokens", "oauth_codes"] {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "DELETE FROM {table} WHERE client_id = $1"
                )))
                .bind(id)
                .execute(&mut *c)
                .await?;
            }
            Ok(n > 0)
        })?;
        // The delegate's answer is about device grants only; ours is the record.
        let _ = self.devices.delete_client(client_id, window).await?;
        Ok(existed)
    }

    async fn put_device_grant(&self, grant: DeviceGrant) -> Result<(), StorageError> {
        self.devices.put_device_grant(grant).await
    }

    async fn get_device_grant(
        &self,
        device_code: &str,
    ) -> Result<Option<DeviceGrant>, StorageError> {
        self.devices.get_device_grant(device_code).await
    }

    async fn find_device_grant_by_user_code(
        &self,
        normalized_user_code: &str,
    ) -> Result<Option<DeviceGrant>, StorageError> {
        self.devices
            .find_device_grant_by_user_code(normalized_user_code)
            .await
    }

    async fn take_device_grant(
        &self,
        device_code: &str,
    ) -> Result<Option<DeviceGrant>, StorageError> {
        self.devices.take_device_grant(device_code).await
    }

    async fn compare_and_swap_device_grant(
        &self,
        expected: &DeviceGrantState,
        updated: DeviceGrant,
    ) -> Result<bool, StorageError> {
        self.devices
            .compare_and_swap_device_grant(expected, updated)
            .await
    }

    async fn put_authorization_code(
        &self,
        record: AuthorizationCodeRecord,
    ) -> Result<(), StorageError> {
        tx!(self, |c| { upsert_code(c, &record).await })
    }

    async fn compare_and_swap_authorization_code(
        &self,
        expected: &AuthorizationCodeState,
        updated: AuthorizationCodeRecord,
    ) -> Result<bool, StorageError> {
        let expected = marked(expected);
        let hash = key(&updated.code);
        tx!(self, |c| {
            let current: Option<Value> = sqlx::query_scalar(
                "SELECT record FROM oauth_codes WHERE code_hash = $1 FOR UPDATE",
            )
            .bind(&hash)
            .fetch_optional(&mut *c)
            .await?;
            match current.map(|v| code_from(v, &updated.code)).transpose()? {
                Some(current) if current.state == expected => {}
                _ => return Ok(false),
            }
            upsert_code(c, &updated).await?;
            Ok(true)
        })
    }

    async fn take_authorization_code(
        &self,
        code: &str,
    ) -> Result<Option<AuthorizationCodeRecord>, StorageError> {
        let hash = key(code);
        let row: Option<Value> = tx!(self, |c| {
            Ok(
                sqlx::query_scalar("DELETE FROM oauth_codes WHERE code_hash = $1 RETURNING record")
                    .bind(&hash)
                    .fetch_optional(&mut *c)
                    .await?,
            )
        })?;
        row.map(|v| code_from(v, code)).transpose()
    }

    async fn put_token(&self, token: IssuedToken) -> Result<WriteOutcome, StorageError> {
        tx!(self, |c| {
            if revoked(
                c,
                token.client_id.as_str(),
                token.family_id.as_deref(),
                token.subject.as_deref(),
                token.grant_established_at,
            )
            .await?
            {
                return Ok(WriteOutcome::RefusedRevoked);
            }
            upsert_token(c, &token).await?;
            Ok(WriteOutcome::Applied)
        })
    }

    async fn get_token(
        &self,
        access_token: &str,
    ) -> Result<Option<Arc<IssuedToken>>, StorageError> {
        let row: Option<Value> =
            sqlx::query_scalar("SELECT record FROM oauth_access_tokens WHERE token_hash = $1")
                .bind(key(access_token))
                .fetch_optional(&self.pool)
                .await
                .map_err(storage)?;
        row.map(|v| token_from(v, access_token).map(Arc::new))
            .transpose()
    }

    async fn delete_token(&self, access_token: &str) -> Result<(), StorageError> {
        let hash = key(access_token);
        tx!(self, |c| {
            sqlx::query("DELETE FROM oauth_access_tokens WHERE token_hash = $1")
                .bind(&hash)
                .execute(&mut *c)
                .await?;
            Ok(())
        })
    }

    async fn put_refresh_token(
        &self,
        record: RefreshTokenRecord,
    ) -> Result<WriteOutcome, StorageError> {
        tx!(self, |c| {
            if revoked(
                c,
                record.client_id.as_str(),
                Some(&record.family_id),
                record.subject.as_deref(),
                record.grant_established_at,
            )
            .await?
            {
                return Ok(WriteOutcome::RefusedRevoked);
            }
            upsert_refresh(c, &record).await?;
            Ok(WriteOutcome::Applied)
        })
    }

    async fn get_refresh_token(
        &self,
        refresh_token: &str,
    ) -> Result<Option<Arc<RefreshTokenRecord>>, StorageError> {
        let row: Option<Value> =
            sqlx::query_scalar("SELECT record FROM oauth_refresh_tokens WHERE token_hash = $1")
                .bind(key(refresh_token))
                .fetch_optional(&self.pool)
                .await
                .map_err(storage)?;
        row.map(|v| refresh_from(v, refresh_token).map(Arc::new))
            .transpose()
    }

    async fn rotate_refresh_token(
        &self,
        expected: &RefreshTokenRecord,
        spent: &RefreshTokenRecord,
        access: &IssuedToken,
        next: Option<&RefreshTokenRecord>,
    ) -> Result<bool, StorageError> {
        let hash = key(&expected.refresh_token);
        tx!(self, |c| {
            let current: Option<Value> = sqlx::query_scalar(
                "SELECT record FROM oauth_refresh_tokens WHERE token_hash = $1 FOR UPDATE",
            )
            .bind(&hash)
            .fetch_optional(&mut *c)
            .await?;
            match current
                .map(|v| refresh_from(v, &expected.refresh_token))
                .transpose()?
            {
                Some(current) if current == *expected => {}
                _ => return Ok(false),
            }
            if revoked(
                c,
                expected.client_id.as_str(),
                Some(&expected.family_id),
                expected.subject.as_deref(),
                expected.grant_established_at,
            )
            .await?
            {
                return Ok(false);
            }
            upsert_refresh(c, spent).await?;
            upsert_token(c, access).await?;
            if let Some(next) = next {
                upsert_refresh(c, next).await?;
            }
            Ok(true)
        })
    }

    async fn take_refresh_token(
        &self,
        refresh_token: &str,
    ) -> Result<Option<RefreshTokenRecord>, StorageError> {
        let hash = key(refresh_token);
        let row: Option<Value> = tx!(self, |c| {
            Ok(sqlx::query_scalar(
                "DELETE FROM oauth_refresh_tokens WHERE token_hash = $1 RETURNING record",
            )
            .bind(&hash)
            .fetch_optional(&mut *c)
            .await?)
        })?;
        row.map(|v| refresh_from(v, refresh_token)).transpose()
    }

    async fn revoke_token_family(
        &self,
        family_id: &str,
        window: RevocationWindow,
    ) -> Result<u64, StorageError> {
        reject_empty("family_id", family_id)?;
        tx!(self, |c| {
            record_barrier(c, "family", family_id, "", window).await?;
            let mut n = 0;
            for table in ["oauth_access_tokens", "oauth_refresh_tokens"] {
                n += sqlx::query(sqlx::AssertSqlSafe(format!(
                    "DELETE FROM {table} WHERE family_id = $1"
                )))
                .bind(family_id)
                .execute(&mut *c)
                .await?
                .rows_affected();
            }
            Ok(n)
        })
    }

    async fn sweep_expired(&self, now: SystemTime) -> Result<u64, StorageError> {
        let at = ns(now);
        let mut n = tx!(self, |c| {
            let mut n = 0;
            for sql in [
                "DELETE FROM oauth_codes WHERE expires_ns <= $1",
                "DELETE FROM oauth_access_tokens WHERE expires_ns <= $1",
                "DELETE FROM oauth_refresh_tokens WHERE expires_ns <= $1",
                "DELETE FROM oauth_barriers WHERE until_ns <= $1",
            ] {
                n += sqlx::query(sql)
                    .bind(at)
                    .execute(&mut *c)
                    .await?
                    .rows_affected();
            }
            Ok(n)
        })?;
        n += self.devices.sweep_expired(now).await?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_hide_the_secret_and_marks_resolve_to_the_same_key() {
        let secret = "ab".repeat(32);
        let k = key(&secret);
        assert_eq!(k.len(), 64);
        assert_ne!(k, secret);
        assert_eq!(key(&mark(&secret)), k);
        assert_eq!(mark(&mark(&secret)), mark(&secret));
    }

    #[test]
    fn nanoseconds_keep_order_around_the_epoch() {
        let t = UNIX_EPOCH + Duration::from_nanos(1);
        assert!(ns(UNIX_EPOCH) < ns(t));
        assert!(ns(UNIX_EPOCH - Duration::from_nanos(1)) < ns(UNIX_EPOCH));
    }
}
