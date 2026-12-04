//! The database part of a snapshot: **data only, no SQL** (E09c-01/02).
//!
//! Export writes each table's rows with `COPY <table> (<columns>) TO STDOUT`
//! (text format, UTC) into `db/<table>.copy`, inside the snapshot's
//! REPEATABLE READ transaction, and records the columns, row counts, sequence
//! values and the applied object-type schemas in the manifest.
//!
//! Restore never runs SQL from a snapshot. It builds the schema with **our**
//! code: core migrations up to the snapshot's version, and the object types'
//! tables from their schemas after the same validation a release's schema
//! files get ([`cms_schema::load::load_values`]). Then, in one transaction,
//! each file is streamed into `COPY public."<table>" ("<col>", …) FROM STDIN`
//! with table and column names checked against our catalog (an unknown table
//! or column refuses the whole restore), foreign keys are re-added (so every
//! row is checked), and sequences are set with integer values. Row data goes
//! over the COPY protocol, where it can't execute.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, bail};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Connection, PgConnection, PgPool};
use tokio::io::AsyncWriteExt;

use super::pg::{self, DERIVED, quote_ident};
use crate::db;
use crate::types::TypeRegistry;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableData {
    pub columns: Vec<String>,
    pub rows: i64,
}

pub fn table_file(table: &str) -> String {
    format!("db/{table}.copy")
}

/// A plain lowercase SQL identifier (what our migrations and schemas use).
pub fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b == b'_')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// If `column` of `table` is the old column of a renamed field (`aliases`
/// old → new on the table's type), adds it back with the new column's type,
/// the deprecation marker and the rename's sync trigger, and returns `true`.
async fn restore_renamed_column(
    conn: &mut PgConnection,
    registry: &TypeRegistry,
    table: &str,
    column: &str,
) -> anyhow::Result<bool> {
    let Some(ty) = registry.all().iter().find(|t| t.table() == table) else {
        return Ok(false);
    };
    for (old, new) in &ty.aliases {
        let Some(new_col) = cms_schema::model::column_name(ty, new) else {
            continue;
        };
        // The old column is named as the new one is, with the old field name.
        let old_col = new_col.replacen(new.as_str(), old, 1);
        if old_col != column || !is_ident(column) {
            continue;
        }
        let new_type: Option<String> = sqlx::query_scalar(
            "SELECT format_type(a.atttypid, a.atttypmod) FROM pg_attribute a
               JOIN pg_class c ON c.oid = a.attrelid
              WHERE c.relnamespace = current_schema()::regnamespace AND c.relname = $1
                AND a.attname = $2 AND NOT a.attisdropped",
        )
        .bind(table)
        .bind(&new_col)
        .fetch_optional(&mut *conn)
        .await?;
        let Some(new_type) = new_type else {
            return Ok(false);
        };
        let (t, o) = (quote_ident(table), quote_ident(column));
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE {t} ADD COLUMN {o} {new_type};
             COMMENT ON COLUMN {t}.{o} IS 'cms:deprecated alias-of={new_col} since=v{}';
             {}",
            ty.version,
            cms_schema::diff::rename_sync_trigger(table, column, &new_col)
        )))
        .execute(&mut *conn)
        .await
        .with_context(|| format!("recreating the renamed column {table}.{column}"))?;
        return Ok(true);
    }
    Ok(false)
}

pub struct Exported {
    pub tables: BTreeMap<String, TableData>,
    pub excluded: Vec<String>,
    pub sequences: BTreeMap<String, Option<i64>>,
    pub types: Vec<Value>,
    pub type_hashes: BTreeMap<String, String>,
}

/// Writes every table (but the derived ones, and `exclude` without rows) into
/// `dir/db/`. Call inside the snapshot's transaction.
pub async fn export(
    conn: &mut PgConnection,
    dir: &Path,
    exclude: &[&str],
) -> anyhow::Result<Exported> {
    sqlx::raw_sql(pg::SESSION).execute(&mut *conn).await?;
    let db_dir = dir.join("db");
    tokio::fs::create_dir_all(&db_dir).await?;
    let mut tables = BTreeMap::new();
    let mut excluded = Vec::new();
    for table in pg::tables(&mut *conn).await? {
        if DERIVED.contains(&table.as_str()) {
            continue;
        }
        if exclude.contains(&table.as_str()) {
            excluded.push(table);
            continue;
        }
        let columns = pg::columns(&mut *conn, &table).await?;
        let path = dir.join(table_file(&table));
        let mut file = tokio::fs::File::create(&path)
            .await
            .with_context(|| format!("creating {}", path.display()))?;
        let rows = {
            let mut stream = conn
                .copy_out_raw(&format!(
                    "COPY {} ({}) TO STDOUT",
                    quote_ident(&table),
                    columns
                        .iter()
                        .map(|c| quote_ident(c))
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
                .await?;
            let mut rows = 0i64;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                rows += chunk.iter().filter(|&&b| b == b'\n').count() as i64;
                file.write_all(&chunk).await?;
            }
            rows
        };
        file.sync_all().await?;
        tables.insert(table, TableData { columns, rows });
    }
    let sequences = pg::sequences(&mut *conn).await?;
    let rows: Vec<(String, String, Value)> =
        sqlx::query_as("SELECT id, hash, schema FROM object_types ORDER BY id")
            .fetch_all(&mut *conn)
            .await?;
    let type_hashes = rows
        .iter()
        .map(|(id, h, _)| (id.clone(), h.clone()))
        .collect();
    let types = rows.into_iter().map(|(_, _, v)| v).collect();
    Ok(Exported {
        tables,
        excluded,
        sequences,
        types,
        type_hashes,
    })
}

/// Checks the object-type schemas a snapshot carries exactly as a release's
/// schema files are checked, and returns them as a registry.
pub fn snapshot_types(types: &[Value]) -> anyhow::Result<TypeRegistry> {
    let sources = types
        .iter()
        .enumerate()
        .map(|(i, v)| (format!("snapshot type #{i}"), v.clone()))
        .collect();
    let set = cms_schema::load::load_values(sources).map_err(|errors| {
        let lines: Vec<String> = errors.iter().map(ToString::to_string).collect();
        anyhow::anyhow!(
            "the snapshot's object types are invalid:\n{}",
            lines.join("\n")
        )
    })?;
    Ok(TypeRegistry::from_types(set.types))
}

/// Builds the schema with our own code and loads the snapshot's data into the
/// database behind `pool`, which must hold no tables. All-or-nothing for the
/// data; on error the caller empties the schema again.
pub async fn load(pool: &PgPool, dir: &Path, m: &super::snapshot::Manifest) -> anyhow::Result<()> {
    let (core_migration, types, tables, sequences) =
        (m.core_migration, &m.types, &m.tables, &m.sequences);
    if core_migration > db::latest_core_migration() {
        bail!("the snapshot needs core migration {core_migration}; upgrade this cms first");
    }
    let registry = snapshot_types(types)?;
    // The schema the data was written for: core migrations up to its
    // version, then its object types. Later migrations run afterwards
    // (`db::migrate`), as on any upgrade.
    db::migrate_core_to(pool, core_migration).await?;
    db::apply_types(pool, &registry).await?;
    // `object_types.schema` is jsonb, which doesn't keep field order, so the
    // hash our code computes from it can differ from the one the source
    // recorded for the same schema. Keep the source's (hex only), so the next
    // start sees the types as unchanged.
    for (id, hash) in &m.type_hashes {
        if registry.all().iter().any(|t| &t.id == id)
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            sqlx::query("UPDATE object_types SET hash = $2 WHERE id = $1")
                .bind(id)
                .bind(hash)
                .execute(pool)
                .await?;
        } else {
            bail!("the snapshot's type hash for {id:?} is invalid");
        }
    }

    let mut conn = pool.acquire().await?;
    let mut tx = conn.begin().await?;
    sqlx::raw_sql(pg::SESSION).execute(&mut *tx).await?;
    // Every table and column must be ours.
    let ours = pg::tables(&mut tx).await?;
    for (table, data) in tables {
        if DERIVED.contains(&table.as_str()) || !ours.contains(table) {
            bail!("the snapshot has data for a table this site doesn't have: {table:?}");
        }
        let mut cols = pg::columns(&mut tx, table).await?;
        for c in data
            .columns
            .iter()
            .filter(|c| !cols.contains(c))
            .cloned()
            .collect::<Vec<_>>()
        {
            // The old column of a renamed field (E10-08) isn't in any schema,
            // but it's there until physical cleanup: recreate it as the
            // rename migration made it, from our own catalog.
            if restore_renamed_column(&mut tx, &registry, table, &c).await? {
                cols.push(c);
            } else {
                bail!("the snapshot has data for a column {table}.{c} doesn't have");
            }
        }
    }
    let ours_seq = pg::sequences(&mut tx).await?;
    if let Some(s) = sequences.keys().find(|s| !ours_seq.contains_key(*s)) {
        bail!("the snapshot sets a sequence this site doesn't have: {s:?}");
    }

    // Foreign keys go while loading (rows arrive in any order) and come back
    // after, which checks every row. Their definitions are from our catalog.
    let fks: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT c.relname::text, k.conname::text, pg_get_constraintdef(k.oid)
           FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid
          WHERE k.contype = 'f' AND k.connamespace = current_schema()::regnamespace
          ORDER BY 1, 2",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (table, name, _) in &fks {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE {} DROP CONSTRAINT {}",
            quote_ident(table),
            quote_ident(name)
        )))
        .execute(&mut *tx)
        .await?;
    }
    if !tables.is_empty() {
        let list: Vec<String> = tables.keys().map(|t| quote_ident(t)).collect();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("TRUNCATE {}", list.join(", "))))
            .execute(&mut *tx)
            .await?;
    }
    for (table, data) in tables {
        let statement = format!(
            "COPY {} ({}) FROM STDIN",
            quote_ident(table),
            data.columns
                .iter()
                .map(|c| quote_ident(c))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let path = dir.join(table_file(table));
        let file = tokio::fs::File::open(&path)
            .await
            .with_context(|| format!("reading {}", path.display()))?;
        let mut copy = tx.copy_in_raw(&statement).await?;
        if let Err(e) = copy.read_from(file).await {
            let _ = copy.abort("read failed").await;
            return Err(e).with_context(|| format!("loading {table}"));
        }
        let rows = copy
            .finish()
            .await
            .with_context(|| format!("loading {table}"))?;
        if i64::try_from(rows).ok() != Some(data.rows) {
            bail!(
                "{table}: loaded {rows} rows, the manifest says {}",
                data.rows
            );
        }
    }
    for (table, name, def) in &fks {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE {} ADD CONSTRAINT {} {def}",
            quote_ident(table),
            quote_ident(name)
        )))
        .execute(&mut *tx)
        .await
        .with_context(|| format!("checking {table}'s references ({name})"))?;
    }
    // The schema the tables were built in (`public` in production).
    let schema: String = sqlx::query_scalar("SELECT current_schema()::text")
        .fetch_one(&mut *tx)
        .await?;
    for (seq, value) in sequences {
        let name = format!("{}.{}", quote_ident(&schema), quote_ident(seq));
        match value {
            Some(v) => {
                sqlx::query("SELECT setval($1::regclass, $2, true)")
                    .bind(&name)
                    .bind(*v)
                    .execute(&mut *tx)
                    .await?
            }
            None => {
                sqlx::query("SELECT setval($1::regclass, (SELECT seqstart FROM pg_sequence WHERE seqrelid = $1::regclass), false)")
                    .bind(&name)
                    .execute(&mut *tx)
                    .await?
            }
        };
    }
    tx.commit().await?;
    Ok(())
}
