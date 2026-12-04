//! Site settings (`settings` table): small JSON values keyed by name.

use serde_json::Value;
use sqlx::PgPool;

pub async fn get(pool: &PgPool, key: &str) -> sqlx::Result<Option<Value>> {
    sqlx::query_scalar("SELECT value FROM settings WHERE key = $1")
        .bind(key)
        .fetch_optional(pool)
        .await
}

/// A string setting, or `default` when unset or not a string.
pub async fn get_str(pool: &PgPool, key: &str, default: &str) -> sqlx::Result<String> {
    Ok(get(pool, key)
        .await?
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| default.to_string()))
}

/// Several settings in one round trip, by key (missing keys are absent).
pub async fn get_many(
    pool: &PgPool,
    keys: &[&str],
) -> sqlx::Result<std::collections::HashMap<String, Value>> {
    let rows: Vec<(String, Value)> =
        sqlx::query_as("SELECT key, value FROM settings WHERE key = ANY($1)")
            .bind(keys)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().collect())
}

pub async fn set(pool: &PgPool, key: &str, value: &Value) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES ($1, $2)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}

/// Removes a setting (it goes back to its default).
pub async fn delete(pool: &PgPool, key: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM settings WHERE key = $1")
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}
