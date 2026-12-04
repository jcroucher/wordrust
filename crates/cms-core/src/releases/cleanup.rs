//! Physical cleanup (E10-10, data-model §13.3, PLAN §6.3 and §10.7): the one
//! way a column is ever dropped. It isn't a migration and the agent can't
//! reach it: an admin with a fresh step-up runs it from the API, per column.
//!
//! A **candidate** is a column of an applied object type's table that the
//! applied schema no longer maps to any field and that our migrations marked
//! deprecated (`COMMENT … 'cms:deprecated …'`): today, the old column of a
//! renamed field. Dropping it is allowed only when no release in the rollback
//! window (nor the live schema) maps a field to it, since rolling back to such
//! a release would break. A backup is taken and verified first; then, in one
//! transaction with a short lock timeout, the rename's sync trigger and the
//! column are dropped and an audit row records the backup.

use std::collections::BTreeSet;

use axum::http::StatusCode;
use cms_schema::model::{ObjectType, column_name};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::audit;
use crate::error::{ApiError, ApiResult};
use crate::ops::{backup, pg::quote_ident};
use crate::state::AppState;
use crate::types::TypeRegistry;

/// A droppable (or blocked) column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Candidate {
    pub type_id: String,
    pub table: String,
    pub column: String,
    /// The deprecation marker, e.g. `cms:deprecated alias-of=feeling since=v3`.
    pub note: String,
    /// What still maps a field to it: `release <id>` or `the live schema`.
    /// Empty: it can be dropped.
    pub blocked_by: Vec<String>,
}

/// What a cleanup did.
#[derive(Debug, Clone, Serialize)]
pub struct Dropped {
    pub type_id: String,
    pub column: String,
    /// The backup taken (and verified) before the drop.
    pub backup: String,
}

/// The columns of `types`' tables that the mapping doesn't cover.
fn mapped_columns(ty: &ObjectType) -> BTreeSet<String> {
    ty.fields
        .keys()
        .filter_map(|f| column_name(ty, f))
        .collect()
}

/// True when `types` has `type_id` and maps a field to `column`.
fn maps(types: &TypeRegistry, type_id: &str, column: &str) -> bool {
    types
        .all()
        .iter()
        .find(|t| t.id == type_id)
        .is_some_and(|t| mapped_columns(t).contains(column))
}

/// Every candidate, with what blocks it.
pub async fn candidates(state: &AppState) -> anyhow::Result<Vec<Candidate>> {
    let applied: Vec<(String, Value)> =
        sqlx::query_as("SELECT id, schema FROM object_types ORDER BY id")
            .fetch_all(&state.pool)
            .await?;
    // The release types of the rollback window, loaded once each.
    let mut window = Vec::new();
    for id in super::window(&state.pool).await? {
        let Some(row) = super::get(&state.pool, id).await? else {
            continue;
        };
        let types = super::release_types(&state.config, &super::dir(state, &row.commit_sha));
        window.push((id, types));
    }
    let live = state.types();
    let mut out = Vec::new();
    for (type_id, schema) in applied {
        let Ok(ty) = serde_json::from_value::<ObjectType>(schema) else {
            continue;
        };
        if ty.is_taxonomy() {
            continue;
        }
        let table = ty.table();
        let marked: Vec<(String, String)> = sqlx::query_as(
            "SELECT a.attname::text, col_description(a.attrelid, a.attnum)
               FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid
              WHERE c.relnamespace = current_schema()::regnamespace AND c.relname = $1
                AND a.attnum > 0 AND NOT a.attisdropped
                AND col_description(a.attrelid, a.attnum) LIKE 'cms:deprecated%'
              ORDER BY a.attnum",
        )
        .bind(&table)
        .fetch_all(&state.pool)
        .await?;
        let mapped = mapped_columns(&ty);
        for (column, note) in marked {
            if mapped.contains(&column) {
                // Deprecated but still a field of the applied schema (§13.3
                // "drop = deprecate and hide"): code still reads it.
                continue;
            }
            let mut blocked_by = Vec::new();
            if maps(&live, &type_id, &column) {
                blocked_by.push("the live schema".to_string());
            }
            for (id, types) in &window {
                match types {
                    Ok(types) if !maps(types, &type_id, &column) => {}
                    // A release whose artifact can't be read can't be cleared.
                    _ => blocked_by.push(format!("release {id}")),
                }
            }
            out.push(Candidate {
                type_id: type_id.clone(),
                table: table.clone(),
                column,
                note,
                blocked_by,
            });
        }
    }
    Ok(out)
}

/// Drops `type_id`'s column `column` after a verified backup. The caller has
/// checked that `actor` is an admin with a fresh step-up.
pub async fn drop_column(
    state: &AppState,
    type_id: &str,
    column: &str,
    actor: Uuid,
) -> ApiResult<Dropped> {
    drop_column_with(state, type_id, column, actor, None).await
}

/// [`drop_column`], verifying the backup into `verify_url` (an empty
/// database) instead of a scratch database made next to the site's.
pub async fn drop_column_with(
    state: &AppState,
    type_id: &str,
    column: &str,
    actor: Uuid,
    verify_url: Option<&str>,
) -> ApiResult<Dropped> {
    // No deploy or rollback may change the window meanwhile.
    let _local = state.deploy_lock.lock().await;
    let all = candidates(state).await.map_err(ApiError::internal)?;
    let Some(c) = all
        .into_iter()
        .find(|c| c.type_id == type_id && c.column == column)
    else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_a_candidate",
            format!("{type_id}.{column} isn't a deprecated column that cleanup can drop."),
        ));
    };
    if !c.blocked_by.is_empty() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "still_referenced",
            format!(
                "{type_id}.{column} is still used by {}. It can be dropped once no release in the rollback window uses it.",
                c.blocked_by.join(", ")
            ),
        ));
    }

    // 1. A backup that verifies, before anything changes.
    let reason = format!("physical cleanup of {type_id}.{column}");
    let created = backup::create(&state.config, &state.pool, "preflight", Some(&reason))
        .await
        .map_err(|e| backup_failed(format!("the backup before the cleanup failed: {e:#}")))?;
    let checks = backup::verify(&state.config, &created.dir, verify_url)
        .await
        .map_err(|e| backup_failed(format!("verifying the backup failed: {e:#}")))?;
    if let Some(bad) = checks.iter().find(|c| !c.ok) {
        return Err(backup_failed(format!(
            "the backup before the cleanup didn't verify ({}: {}); nothing was dropped",
            bad.name, bad.detail
        )));
    }
    let backup = created
        .dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    // 2. The drop: the rename's sync trigger (it names the column), then the
    //    column, in one transaction.
    let mut tx = state.pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout = '2s'")
        .execute(&mut *tx)
        .await?;
    if let Some(new_col) = c
        .note
        .split_whitespace()
        .find_map(|w| w.strip_prefix("alias-of="))
    {
        let trigger = cms_schema::diff::rename_trigger_name(&c.table, new_col);
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP TRIGGER IF EXISTS {t} ON {table}; DROP FUNCTION IF EXISTS {t}();",
            t = quote_ident(&trigger),
            table = quote_ident(&c.table)
        )))
        .execute(&mut *tx)
        .await?;
    }
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "ALTER TABLE {} DROP COLUMN {}",
        quote_ident(&c.table),
        quote_ident(&c.column)
    )))
    .execute(&mut *tx)
    .await?;
    audit::record(
        &mut *tx,
        Some(actor),
        "schema.cleanup",
        Some(&format!("{type_id}.{column}")),
        json!({ "table": c.table, "column": c.column, "backup": backup, "note": c.note }),
    )
    .await?;
    tx.commit().await?;
    tracing::warn!(type_id, column, %backup, "dropped a deprecated column (physical cleanup)");
    Ok(Dropped {
        type_id: type_id.to_string(),
        column: column.to_string(),
        backup,
    })
}

/// The backup before a cleanup failed, so nothing was dropped. The action is
/// admin-only, so the reason is shown.
fn backup_failed(message: String) -> ApiError {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "backup_failed", message)
}
