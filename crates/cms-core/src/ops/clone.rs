//! A production clone for migration dry runs (E11-12, data-model §12.1 step 5).
//!
//! The builder copies the production database into a scratch schema with the
//! snapshot machinery (rows as COPY text from one REPEATABLE READ READ ONLY
//! transaction, the schema rebuilt by our own code, see [`super::data`]),
//! applies a change request's migrations to the copy, and reports only
//! aggregates: counts, timings and error codes. Nothing here returns a row;
//! [`safe_error`] keeps database error text (which can quote values) out of
//! the report.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use super::{data, pg, snapshot};
use crate::backfill::BackfillOptions;
use crate::db;
use crate::types::TypeRegistry;

/// The JSON Schema every [`Report`] must satisfy (aggregates only).
pub const REPORT_SCHEMA: &str = include_str!("clone-report.schema.json");

/// Clones larger than this many bytes (tables and indexes of the source
/// schema) are refused unless the caller passes another limit [I].
pub const DEFAULT_MAX_BYTES: i64 = 2 << 30;

/// The source is larger than the clone limit.
#[derive(Debug, thiserror::Error)]
#[error("the database is {bytes} bytes, over the {limit}-byte limit for a clone")]
pub struct TooLarge {
    pub bytes: i64,
    pub limit: i64,
}

/// What the dry run reports: aggregates only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// `passed`, `failed` or `skipped`.
    pub status: String,
    /// Why it was skipped or failed, without data ([`safe_error`]).
    pub reason: Option<String>,
    /// Size of the source (tables and indexes).
    pub source_bytes: i64,
    pub clone: Option<CloneStats>,
    pub types: Vec<TypeReport>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloneStats {
    pub tables: usize,
    pub rows: i64,
    pub duration_ms: u64,
}

/// One object type's migration on the clone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeReport {
    pub type_id: String,
    /// `create`, `additive` or `backfill`.
    pub class: String,
    pub from_version: Option<u32>,
    pub to_version: u32,
    /// Rows in the type's table after the migration.
    pub rows: i64,
    /// Rows the backfill updated.
    pub backfilled_rows: i64,
    pub duration_ms: u64,
    /// `None` when it applied.
    pub error: Option<String>,
}

/// The size of the current schema of `pool`: every table with its indexes.
pub async fn source_bytes(pool: &PgPool) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT coalesce(sum(pg_total_relation_size(format('%I.%I', schemaname, tablename)::regclass)), 0)::bigint
           FROM pg_tables WHERE schemaname = current_schema()",
    )
    .fetch_one(pool)
    .await
}

/// Copies the database behind `source` into the empty schema behind `target`,
/// through files in `scratch` (deleted afterwards). Session, token, approval
/// and email rows are left out ([`snapshot::EXPORT_EXCLUDED`]).
pub async fn clone_into(
    source: &PgPool,
    target: &PgPool,
    scratch: &Path,
    max_bytes: i64,
) -> anyhow::Result<CloneStats> {
    let started = Instant::now();
    let bytes = source_bytes(source).await?;
    if bytes > max_bytes {
        return Err(TooLarge {
            bytes,
            limit: max_bytes,
        }
        .into());
    }
    if !pg::tables(&mut *target.acquire().await?).await?.is_empty() {
        bail!("the clone's schema isn't empty");
    }
    snapshot::create_private_dir(scratch)?;
    let result = async {
        let mut conn = source.acquire().await?;
        sqlx::query("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *conn)
            .await?;
        let exported = async {
            let core_migration: i32 =
                sqlx::query_scalar("SELECT coalesce(max(version), 0) FROM core_migrations")
                    .fetch_one(&mut *conn)
                    .await?;
            let exported = data::export(&mut conn, scratch, snapshot::EXPORT_EXCLUDED).await?;
            anyhow::Ok((core_migration, exported))
        }
        .await;
        let _ = sqlx::query("COMMIT").execute(&mut *conn).await;
        let (core_migration, exported) = exported?;
        let rows = exported.tables.values().map(|t| t.rows).sum();
        let tables = exported.tables.len();
        let manifest = snapshot::Manifest {
            format: snapshot::FORMAT.into(),
            id: "clone".into(),
            kind: "clone".into(),
            reason: None,
            created_at: Utc::now(),
            db_at: None,
            purges: Vec::new(),
            core_version: env!("CARGO_PKG_VERSION").into(),
            core_migration,
            postgres_major: 0,
            postgres_version: String::new(),
            install_id: None,
            site_title: String::new(),
            active_release: None,
            site: None,
            tables: exported.tables,
            // Sequence values don't matter to a migration, and the loader
            // sets them in `public`, which isn't the clone's schema.
            sequences: BTreeMap::new(),
            types: exported.types,
            type_hashes: exported.type_hashes,
            excluded_table_data: exported.excluded,
            files: BTreeMap::new(),
            blobs: BTreeMap::new(),
            blob_location: snapshot::BlobLocation::Inline,
            releases: BTreeMap::new(),
            warnings: Vec::new(),
        };
        data::load(target, scratch, &manifest)
            .await
            .context("loading the clone")?;
        anyhow::Ok(CloneStats {
            tables,
            rows,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }
    .await;
    let _ = std::fs::remove_dir_all(scratch);
    result
}

/// Brings the clone's core tables up to date, then applies `types` type by
/// type, timing each. Stops at the first type that fails (later ones depend
/// on the schema being consistent). Every error is reported through
/// [`safe_error`].
pub async fn apply(
    clone: &PgPool,
    types: &TypeRegistry,
    backfill: &BackfillOptions,
) -> anyhow::Result<Vec<TypeReport>> {
    db::migrate_core_to(clone, i32::MAX).await?;
    let plan = db::plan_types(clone, types).await?;
    let mut out = Vec::new();
    for change in &plan {
        let started = Instant::now();
        // The clone carries production's journal too: count only this run's.
        let since: chrono::DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(clone)
            .await?;
        let result = db::apply_plan_with(clone, std::slice::from_ref(change), None, backfill).await;
        let table = change.ty.table();
        let rows: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) FROM {}",
            pg::quote_ident(&table)
        )))
        .fetch_one(clone)
        .await
        .unwrap_or(0);
        let backfilled_rows: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum((progress->>'rows')::bigint), 0)::bigint FROM migration_runs
              WHERE type_id = $1 AND release_id IS NULL AND started_at >= $2",
        )
        .bind(&change.ty.id)
        .bind(since)
        .fetch_one(clone)
        .await
        .unwrap_or(0);
        let failed = result.as_ref().err().map(safe_error);
        out.push(TypeReport {
            type_id: change.ty.id.clone(),
            class: change.class.to_string(),
            from_version: change.from_version,
            to_version: change.ty.version,
            rows,
            backfilled_rows,
            duration_ms: started.elapsed().as_millis() as u64,
            error: failed.clone(),
        });
        if failed.is_some() {
            break;
        }
    }
    Ok(out)
}

/// An error's message without anything from the data: our own context lines
/// are kept, and a database error becomes its SQLSTATE and the name of the
/// constraint, table and column involved (Postgres messages and details can
/// quote values, e.g. `Key (slug)=(…) already exists`).
pub fn safe_error(e: &anyhow::Error) -> String {
    let mut parts = Vec::new();
    for cause in e.chain() {
        if let Some(sqlx::Error::Database(db)) = cause.downcast_ref::<sqlx::Error>() {
            let pg = db.try_downcast_ref::<sqlx::postgres::PgDatabaseError>();
            let code = db.code().map(|c| c.to_string()).unwrap_or_default();
            let mut s = format!("database error {code}");
            // P0001 is RAISE EXCEPTION: only our own migration SQL raises, and
            // its messages name columns, never values.
            if code == "P0001" {
                s.push_str(&format!(" ({})", db.message()));
            }
            if let Some(c) = db.constraint() {
                s.push_str(&format!(" on constraint {c}"));
            }
            if let Some(t) = pg.and_then(|p| p.table()) {
                s.push_str(&format!(" in table {t}"));
            }
            if let Some(c) = pg.and_then(|p| p.column()) {
                s.push_str(&format!(" column {c}"));
            }
            parts.push(s);
            // What follows in the chain is the same error's source.
            break;
        }
        if cause.downcast_ref::<sqlx::Error>().is_some() {
            parts.push("database error".into());
            break;
        }
        parts.push(cause.to_string());
    }
    parts.join(": ")
}
