//! SQL helpers for snapshots and restores: table and column lists, row
//! counts and checksums, sequences, emptiness. Everything here is our own
//! SQL against our own catalog; names are quoted identifiers.

use std::collections::BTreeMap;

use anyhow::{Context, bail};
use sqlx::{PgConnection, PgPool};

/// Core tables recreated by our migrations, never loaded from a snapshot.
pub const DERIVED: &[&str] = &["core_migrations", "object_types"];

/// Transaction-local settings that make `COPY` text and checksums
/// independent of the server's and role's defaults (time zone, date style,
/// float precision). Run inside a transaction.
pub const SESSION: &str = "SET LOCAL TIME ZONE 'UTC'; SET LOCAL DateStyle = 'ISO, YMD'; \
     SET LOCAL IntervalStyle = 'postgres'; SET LOCAL extra_float_digits = 3; \
     SET LOCAL bytea_output = 'hex'";

/// The server's major version (`server_version_num / 10000`).
pub async fn server_major(conn: &mut PgConnection) -> anyhow::Result<u32> {
    let num: String = sqlx::query_scalar("SELECT current_setting('server_version_num')")
        .fetch_one(conn)
        .await?;
    Ok(num.parse::<u32>().context("server_version_num")? / 10000)
}

pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Tables of the current schema, sorted.
pub async fn tables(conn: &mut PgConnection) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT tablename::text FROM pg_tables WHERE schemaname = current_schema() ORDER BY 1",
    )
    .fetch_all(conn)
    .await
}

/// A table's writable columns in order (generated columns are recomputed).
pub async fn columns(conn: &mut PgConnection, table: &str) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT a.attname::text FROM pg_attribute a
           JOIN pg_class c ON c.oid = a.attrelid
          WHERE c.relnamespace = current_schema()::regnamespace AND c.relname = $1
            AND a.attnum > 0 AND NOT a.attisdropped AND a.attgenerated = ''
          ORDER BY a.attnum",
    )
    .bind(table)
    .fetch_all(conn)
    .await
}

/// Each sequence of the current schema with its last value (`None`: never used).
pub async fn sequences(conn: &mut PgConnection) -> sqlx::Result<BTreeMap<String, Option<i64>>> {
    let rows: Vec<(String, Option<i64>)> = sqlx::query_as(
        "SELECT sequencename::text, last_value FROM pg_sequences
          WHERE schemaname = current_schema() ORDER BY 1",
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Row count of every table in the current schema.
pub async fn counts(conn: &mut PgConnection) -> sqlx::Result<BTreeMap<String, i64>> {
    let mut out = BTreeMap::new();
    for t in tables(&mut *conn).await? {
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) FROM {}",
            quote_ident(&t)
        )))
        .fetch_one(&mut *conn)
        .await?;
        out.insert(t, n);
    }
    Ok(out)
}

/// Row count and an order- and column-order-independent checksum (md5 of the
/// rows as JSON, in UTC, sorted bytewise: the two clusters' collations may
/// differ) of every table in the current schema. The
/// derived tables are compared by what they hold, not when it was applied.
/// Reads every row: for verification, not for nightly backups.
pub async fn checksums(conn: &mut PgConnection) -> anyhow::Result<BTreeMap<String, (i64, String)>> {
    use sqlx::Connection;
    let mut tx = conn.begin().await?;
    sqlx::raw_sql(SESSION).execute(&mut *tx).await?;
    let conn = &mut *tx;
    let mut out = BTreeMap::new();
    for t in tables(&mut *conn).await? {
        let row = match t.as_str() {
            "core_migrations" => "jsonb_build_array(r.version, r.name)",
            "object_types" => "jsonb_build_array(r.id, r.version, r.hash, r.schema)",
            _ => "to_jsonb(r)",
        };
        let (n, md5): (i64, Option<String>) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT count(*), md5(string_agg(({row})::text, E'\\n' ORDER BY ({row})::text COLLATE \"C\")) FROM {} r",
            quote_ident(&t)
        )))
        .fetch_one(&mut *conn)
        .await?;
        out.insert(t, (n, md5.unwrap_or_default()));
    }
    tx.commit().await?;
    Ok(out)
}

/// Tables whose rows mean "this database holds a site". Seed rows (settings,
/// taxonomies), bookkeeping (migrations, jobs, audit) and logs don't count, so
/// a database a fresh `cms` start has migrated is still empty.
const BOOKKEEPING: &[&str] = &[
    "settings",
    "core_migrations",
    "object_types",
    "taxonomies",
    "jobs",
    "event_outbox",
    "audit_log",
    "emails",
    "media_integrity_reports",
    "migration_runs",
    "command_idempotency",
    "log_events",
];

/// The tables (other than bookkeeping) that hold rows; empty means the
/// database can be restored into.
pub async fn populated_tables(conn: &mut PgConnection) -> sqlx::Result<Vec<String>> {
    let mut out = Vec::new();
    for t in tables(&mut *conn).await? {
        if BOOKKEEPING.contains(&t.as_str()) {
            continue;
        }
        let any: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT EXISTS (SELECT 1 FROM {})",
            quote_ident(&t)
        )))
        .fetch_one(&mut *conn)
        .await?;
        if any {
            out.push(t);
        }
    }
    Ok(out)
}

/// Empties the `public` schema (drop and recreate, with PostgreSQL 15+'s
/// default owner and grants). Only for a database [`populated_tables`] found
/// empty, before a restore builds the schema again.
pub async fn reset_public_schema(pool: &PgPool) -> anyhow::Result<()> {
    let schema: String = sqlx::query_scalar("SELECT current_schema()")
        .fetch_one(pool)
        .await?;
    if schema != "public" {
        bail!("the database's current schema is {schema}; restores need `public`");
    }
    sqlx::raw_sql(
        "DROP SCHEMA public CASCADE;
         CREATE SCHEMA public AUTHORIZATION pg_database_owner;
         GRANT USAGE ON SCHEMA public TO PUBLIC;",
    )
    .execute(pool)
    .await
    .context("emptying the public schema")?;
    Ok(())
}
