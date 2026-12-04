//! User accounts, and the admin operations on them (E02-09): role changes,
//! deactivation and reactivation. Handlers check permissions and step-up;
//! these functions enforce the invariants (there is always an active admin)
//! and write the audit rows.

use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use serde_json::json;

use crate::audit;
use crate::auth::{Role, password};
use crate::error::{ApiError, ApiResult, pg_code};
use crate::extension::events;

/// The columns every `User` query selects.
const COLUMNS: &str = "id, email, display_name, role, created_at, password_hash, status, email_verified_at, deactivated_at";

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub role: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    #[serde(skip)]
    pub password_hash: Option<String>,
    /// `active`, `unverified` (registered, email not confirmed) or `deactivated`.
    #[sqlx(default)]
    pub status: String,
    #[sqlx(default)]
    pub email_verified_at: Option<chrono::DateTime<chrono::Utc>>,
    #[sqlx(default)]
    pub deactivated_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub struct NewUser<'a> {
    pub email: &'a str,
    pub display_name: &'a str,
    pub role: Role,
    /// `None` creates an account with no usable password (e.g. imported authors).
    pub password: Option<&'a str>,
}

pub async fn create(pool: &PgPool, new: NewUser<'_>) -> ApiResult<User> {
    insert(pool, new, "active").await
}

/// A self-registered account (E02-08): it can't log in until the email
/// address is confirmed.
pub async fn create_unverified(pool: &PgPool, new: NewUser<'_>) -> ApiResult<User> {
    insert(pool, new, "unverified").await
}

/// Checks a new password against the policy.
pub fn check_password(pw: &str) -> ApiResult<()> {
    if pw.chars().count() < password::MIN_LEN {
        return Err(ApiError::field(
            "password",
            format!("Use at least {} characters.", password::MIN_LEN),
        ));
    }
    if pw.len() > 1024 {
        return Err(ApiError::field("password", "Use at most 1024 characters."));
    }
    Ok(())
}

/// Hashes off the async runtime (argon2id is deliberately slow).
pub async fn hash_password(pw: &str) -> ApiResult<String> {
    let pw = pw.to_string();
    tokio::task::spawn_blocking(move || password::hash(&pw))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)
}

async fn insert(pool: &PgPool, new: NewUser<'_>, status: &str) -> ApiResult<User> {
    let email = new.email.trim();
    if !crate::email::valid_address(email) {
        return Err(ApiError::field("email", "Enter a valid email address."));
    }
    let hash = match new.password {
        Some(pw) => {
            check_password(pw)?;
            Some(hash_password(pw).await?)
        }
        None => None,
    };
    let display_name = match new.display_name.trim() {
        "" => email.split('@').next().unwrap_or(email),
        name => name,
    };
    if display_name.chars().count() > 200 {
        return Err(ApiError::field(
            "display_name",
            "Use at most 200 characters.",
        ));
    }
    let mut tx = pool.begin().await?;
    let user: User = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO users (id, email, display_name, role, password_hash, status)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING {COLUMNS}"
    )))
    .bind(Uuid::now_v7())
    .bind(email)
    .bind(display_name)
    .bind(new.role.as_str())
    .bind(hash)
    .bind(status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if pg_code(&e).as_deref() == Some("23505") {
            ApiError::conflict("email_taken", "A user with that email already exists.")
        } else {
            e.into()
        }
    })?;
    // The payload carries the id and role only: email and name are personal data
    // a subscriber can read through `objects:core.user:r` if it's granted.
    events::emit(
        &mut *tx,
        "user.registered@1",
        &json!({ "user_id": user.id, "role": user.role }),
    )
    .await?;
    tx.commit().await?;
    Ok(user)
}

pub async fn find_by_email(pool: &PgPool, email: &str) -> sqlx::Result<Option<User>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM users WHERE lower(email) = lower($1)"
    )))
    .bind(email.trim())
    .fetch_optional(pool)
    .await
}

pub async fn find(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<User>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM users WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Every user, staff first then by email (the users admin; sites with many
/// members get paging when it's needed [I]).
pub async fn list(pool: &PgPool, limit: i64) -> sqlx::Result<Vec<User>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM users
          ORDER BY (role = 'subscriber'), lower(email) LIMIT $1"
    )))
    .bind(limit.clamp(1, 1000))
    .fetch_all(pool)
    .await
}

/// Admins other than `except` who can actually log in: active, with a
/// password set (an invited admin who never accepted doesn't count).
async fn other_active_admins(conn: &mut sqlx::PgConnection, except: Uuid) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM users
          WHERE role = 'admin' AND status = 'active' AND password_hash IS NOT NULL AND id <> $1",
    )
    .bind(except)
    .fetch_one(conn)
    .await
}

fn last_admin() -> ApiError {
    ApiError::conflict(
        "last_admin",
        "This is the only active admin. Make someone else an admin first.",
    )
}

/// Changes `id`'s role. Refuses to demote the last active admin. Audited as
/// `user.role_changed` with the old and new role.
pub async fn set_role(pool: &PgPool, actor: Uuid, id: Uuid, role: Role) -> ApiResult<User> {
    update(pool, actor, id, None, Some(role)).await
}

/// `PATCH /users/{id}`: the display name and the role in one transaction, so
/// a refused role change (the last admin) leaves the name unchanged too.
pub async fn update(
    pool: &PgPool,
    actor: Uuid,
    id: Uuid,
    display_name: Option<&str>,
    role: Option<Role>,
) -> ApiResult<User> {
    let mut tx = pool.begin().await?;
    if let Some(name) = display_name {
        write_display_name(&mut tx, id, name).await?;
    }
    if let Some(role) = role {
        change_role(&mut tx, actor, id, role).await?;
    }
    tx.commit().await?;
    find(pool, id).await?.ok_or_else(ApiError::not_found)
}

async fn write_display_name(conn: &mut sqlx::PgConnection, id: Uuid, name: &str) -> ApiResult<()> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(ApiError::field("display_name", "Use 1 to 200 characters."));
    }
    let n = sqlx::query("UPDATE users SET display_name = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(name)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(())
}

async fn change_role(
    tx: &mut sqlx::PgConnection,
    actor: Uuid,
    id: Uuid,
    role: Role,
) -> ApiResult<()> {
    // Lock the admins so two concurrent demotions can't both pass the check.
    sqlx::query("SELECT id FROM users WHERE role = 'admin' FOR UPDATE")
        .execute(&mut *tx)
        .await?;
    let current: Option<(String, String)> =
        sqlx::query_as("SELECT role, status FROM users WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let (from, status) = current.ok_or_else(ApiError::not_found)?;
    if from == role.as_str() {
        return Ok(());
    }
    if from == "admin" && status == "active" && other_active_admins(&mut *tx, id).await? == 0 {
        return Err(last_admin());
    }
    sqlx::query("UPDATE users SET role = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(role.as_str())
        .execute(&mut *tx)
        .await?;
    // MCP tokens are capped by the user's current role on every request, so a
    // demotion takes effect on them immediately.
    audit::record(
        &mut *tx,
        Some(actor),
        "user.role_changed",
        Some(&id.to_string()),
        json!({ "from": from, "to": role.as_str() }),
    )
    .await?;
    Ok(())
}

/// Deactivates `id`: it can't log in, and its sessions, MCP tokens, OAuth
/// grants and pending emailed links are revoked. Refuses the last active admin and the
/// actor's own account. Audited as `user.deactivated`.
pub async fn deactivate(pool: &PgPool, actor: Uuid, id: Uuid) -> ApiResult<User> {
    if actor == id {
        return Err(ApiError::conflict(
            "cannot_deactivate_self",
            "You can't deactivate your own account.",
        ));
    }
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM users WHERE role = 'admin' FOR UPDATE")
        .execute(&mut *tx)
        .await?;
    let current: Option<(String, String)> =
        sqlx::query_as("SELECT role, status FROM users WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let (role, status) = current.ok_or_else(ApiError::not_found)?;
    if status == "deactivated" {
        tx.rollback().await?;
        // Again, in case the first attempt stopped before it got this far.
        revoke_oauth(pool, id).await?;
        return find(pool, id).await?.ok_or_else(ApiError::not_found);
    }
    if role == "admin" && status == "active" && other_active_admins(&mut tx, id).await? == 0 {
        return Err(last_admin());
    }
    sqlx::query(
        "UPDATE users SET status = 'deactivated', status_before_deactivation = status,
                deactivated_at = now(), updated_at = now()
          WHERE id = $1",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    let sessions = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let tokens = sqlx::query(
        "UPDATE mcp_tokens SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    sqlx::query("UPDATE account_tokens SET used_at = now() WHERE user_id = $1 AND used_at IS NULL")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut *tx,
        Some(actor),
        "user.deactivated",
        Some(&id.to_string()),
        json!({ "sessions_revoked": sessions, "tokens_revoked": tokens }),
    )
    .await?;
    tx.commit().await?;
    revoke_oauth(pool, id).await?;
    find(pool, id).await?.ok_or_else(ApiError::not_found)
}

/// Ends the user's OAuth grants. Its own transaction (the store's writes are
/// `SERIALIZABLE`), run after the user's status has changed; `/mcp` also
/// refuses a token whose user isn't active, so there's no gap in between.
pub(crate) async fn revoke_oauth(pool: &PgPool, id: Uuid) -> ApiResult<u64> {
    crate::oauth::store::PgStore::new(pool.clone())
        .revoke_subject(&id.to_string())
        .await
        .map_err(|e| ApiError::internal(format!("revoking OAuth grants: {e}")))
}

/// Undoes a deactivation: the account gets back the status it had (an
/// unverified account stays unverified, it doesn't become active). Revoked
/// sessions, tokens and links stay revoked. Audited as `user.reactivated`.
/// Accounts deactivated before the previous status was recorded come back
/// active, unless they look self-registered and never verified (a subscriber
/// with a password and no verified address).
pub async fn reactivate(pool: &PgPool, actor: Uuid, id: Uuid) -> ApiResult<User> {
    let mut tx = pool.begin().await?;
    let n = sqlx::query(
        "UPDATE users
            SET status = COALESCE(status_before_deactivation,
                   CASE WHEN role = 'subscriber' AND email_verified_at IS NULL
                             AND password_hash IS NOT NULL
                        THEN 'unverified' ELSE 'active' END),
                status_before_deactivation = NULL, deactivated_at = NULL, updated_at = now()
          WHERE id = $1 AND status = 'deactivated'",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n > 0 {
        audit::record(
            &mut *tx,
            Some(actor),
            "user.reactivated",
            Some(&id.to_string()),
            json!({}),
        )
        .await?;
    }
    tx.commit().await?;
    find(pool, id).await?.ok_or_else(ApiError::not_found)
}
