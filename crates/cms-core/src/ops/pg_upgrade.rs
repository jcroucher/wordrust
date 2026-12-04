//! `cms upgrade --postgres` (E09d-07): move the database to a new Postgres
//! major by dump → restore → verify, never by pointing a new image at the old
//! data directory (which Postgres refuses anyway).
//!
//! The new major runs as a separate server with its own, empty data directory
//! (`persistence.md` §7.6). This command:
//!
//! 1. takes a pre-flight backup (the data-only snapshot format: rows as COPY
//!    text in UTC, which every major reads);
//! 2. builds the schema in the target database on the new server with our own
//!    migrations and loads those rows ([`super::data::load`]);
//! 3. verifies: every table's row count and checksum (md5 of its sorted rows)
//!    must match the source, which also proves the install ID moved intact.
//!
//! Stop `cms` and the builder first: a write during the upgrade shows up as a
//! mismatch and the command fails. It never touches the source. Switching
//! compose to the new server is the operator's last step.

use std::path::PathBuf;

use anyhow::{Context, bail};
use sqlx::{Connection, PgPool};

use super::{backup, pg};
use crate::config::Config;

#[derive(Debug)]
pub struct Report {
    pub source_major: u32,
    pub target_major: u32,
    pub tables: usize,
    pub rows: i64,
    pub backup: PathBuf,
}

pub async fn upgrade(config: &Config, pool: &PgPool, target_url: &str) -> anyhow::Result<Report> {
    let mut source = pool.acquire().await?;
    let source_major = pg::server_major(&mut source).await?;
    let target_pool = crate::db::connect(target_url)
        .await
        .context("connecting to the target database")?;
    let mut target = target_pool.acquire().await?;
    let target_major = pg::server_major(&mut target).await?;
    if target_major < source_major {
        bail!("the target runs PostgreSQL {target_major}, older than the source's {source_major}");
    }
    let same_db: bool = {
        let a: (String, String) =
            sqlx::query_as("SELECT current_database(), pg_postmaster_start_time()::text")
                .fetch_one(&mut *source)
                .await
                .unwrap_or_default();
        let b: (String, String) =
            sqlx::query_as("SELECT current_database(), pg_postmaster_start_time()::text")
                .fetch_one(&mut *target)
                .await
                .unwrap_or_default();
        a == b
    };
    if same_db {
        bail!("the target is the source database");
    }
    let populated = pg::populated_tables(&mut target).await?;
    if !populated.is_empty() {
        bail!(
            "the target database isn't empty (tables {}); it must be a new database",
            populated.join(", ")
        );
    }
    let has_tables = !pg::tables(&mut target).await?.is_empty();
    drop(target);
    drop(source);
    if has_tables {
        pg::reset_public_schema(&target_pool).await?;
    }

    let reason = format!("postgres upgrade {source_major} -> {target_major}");
    let created = backup::create(config, pool, "preflight", Some(&reason))
        .await
        .context("the pre-flight backup failed, so nothing was upgraded")?;
    let m = &created.manifest;
    super::data::load(&target_pool, &created.dir, m).await?;

    let mut source = pool.acquire().await?;
    let mut target = target_pool.acquire().await?;
    let want = pg::checksums(&mut source).await?;
    let got = pg::checksums(&mut target).await?;
    let mut wrong = Vec::new();
    for (table, (n, md5)) in &want {
        match got.get(table) {
            Some((m, sum)) if m == n && sum == md5 => {}
            Some((m, _)) => wrong.push(format!("{table} ({m} rows vs {n}, or different contents)")),
            None => wrong.push(format!("{table} (missing)")),
        }
    }
    for table in got.keys().filter(|t| !want.contains_key(*t)) {
        wrong.push(format!("{table} (only in the target)"));
    }
    drop(target);
    target_pool.close().await;
    if !wrong.is_empty() {
        bail!(
            "verification failed: {}. If anything was writing to the source, stop cms and the \
             builder and run the upgrade again into a fresh database.",
            wrong.join("; ")
        );
    }
    let rows = want.values().map(|(n, _)| n).sum();
    let _ = source.ping().await;
    Ok(Report {
        source_major,
        target_major,
        tables: want.len(),
        rows,
        backup: created.dir,
    })
}
