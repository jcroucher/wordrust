//! Connections to the preview database, where each change request gets its own
//! schema (preview data, migration dry-runs). Production data never lives there.

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use anyhow::Context;
use cms_core::types::TypeRegistry;
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

fn options(url: &str) -> anyhow::Result<PgConnectOptions> {
    let options = PgConnectOptions::from_str(url).context("parsing the preview database URL")?;
    // `postgres:///db?host=/tmp` names no user; use the OS user like psql does.
    let has_user = url
        .split_once("://")
        .is_some_and(|(_, rest)| rest.split(['/', '?']).next().unwrap_or("").contains('@'));
    Ok(if has_user {
        options
    } else {
        match std::env::var("PGUSER").or_else(|_| std::env::var("USER")) {
            Ok(user) => options.username(&user),
            Err(_) => options,
        }
    })
}

/// A small pool on the preview database's default schema, for creating and
/// dropping schemas.
pub async fn admin_pool(url: &str) -> anyhow::Result<PgPool> {
    PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(options(url)?)
        .await
        .context("connecting to the preview database")
}

/// A pool whose `search_path` is `schema`.
pub async fn schema_pool(url: &str, schema: &str) -> anyhow::Result<PgPool> {
    PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(options(url)?.options([("search_path", schema)]))
        .await
        .context("connecting to the preview database")
}

/// Schema names are generated from validated ids, but quote them anyway.
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub async fn recreate_schema(admin: &PgPool, schema: &str) -> anyhow::Result<()> {
    let q = quote_ident(schema);
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {q} CASCADE; CREATE SCHEMA {q};"
    )))
    .execute(admin)
    .await
    .with_context(|| format!("creating schema {schema}"))?;
    Ok(())
}

pub async fn drop_schema(admin: &PgPool, schema: &str) -> anyhow::Result<()> {
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {} CASCADE",
        quote_ident(schema)
    )))
    .execute(admin)
    .await
    .with_context(|| format!("dropping schema {schema}"))?;
    Ok(())
}

/// The schema directories of a site checkout: `schemas/` and every
/// `modules/<id>/schemas/`, after the core schemas.
pub fn schema_dirs(core: &Path, site: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![core.to_path_buf()];
    if site.join("schemas").is_dir() {
        dirs.push(site.join("schemas"));
    }
    if let Ok(entries) = std::fs::read_dir(site.join("modules")) {
        let mut module_dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("schemas"))
            .filter(|p| p.is_dir())
            .collect();
        module_dirs.sort();
        dirs.extend(module_dirs);
    }
    dirs
}

/// Loads the object types of a site checkout (core plus the site's own).
pub fn load_types(core: &Path, site: &Path) -> anyhow::Result<TypeRegistry> {
    let dirs = schema_dirs(core, site);
    let refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
    TypeRegistry::load_dirs(&refs)
}
