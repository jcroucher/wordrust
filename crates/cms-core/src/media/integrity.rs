//! The upload integrity job (E09d-05, `docs/ops/persistence.md` §4.4).
//!
//! Reconciles `media` rows against `uploads/originals` (and kept unmodified
//! uploads in `uploads/sources`):
//! - **missing**: a row whose file isn't on disk. This should never happen
//!   (files are written before rows); it means data loss, restore from backup.
//! - **orphans**: a file no row points at. Expected after a crash between the
//!   file write and the row insert, or while an upload is in flight.
//!
//! It reports and never deletes uploads. The only files it removes are temp
//! files in `uploads/.incoming` older than a day (left by a crash mid-write).
//! `cms` schedules it nightly through the job queue; admins can run it on
//! demand (`POST /api/v1/media/integrity`).

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::jobs::{self, NewJob};
use crate::state::AppState;

/// The core job name.
pub const JOB: &str = "core.media.integrity";
/// Nightly, at 03:17 UTC.
pub const CRON: &str = "17 3 * * *";
/// Temp files older than this are removed from `.incoming`.
pub const INCOMING_MAX_AGE: Duration = Duration::from_secs(24 * 3600);
/// Entries listed per category (the counts are exact).
const LIST_CAP: usize = 1000;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Report {
    pub id: Uuid,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub rows_checked: i64,
    pub files_checked: i64,
    pub missing_count: i64,
    pub orphan_count: i64,
    /// `[{id, sha256, path}]`.
    pub missing: Value,
    /// Paths relative to `uploads/`.
    pub orphans: Value,
    pub incoming_removed: i64,
}

impl Report {
    pub fn is_clean(&self) -> bool {
        self.missing_count == 0 && self.orphan_count == 0
    }
}

/// What is on disk: relative paths under `originals/` and `sources/`.
struct Disk {
    originals: HashSet<String>,
    sources: HashSet<String>,
    incoming_removed: i64,
}

fn scan(uploads: &Path) -> std::io::Result<Disk> {
    let shard_files = |dir: &Path| -> std::io::Result<HashSet<String>> {
        let mut out = HashSet::new();
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        };
        for shard in entries {
            let shard = shard?;
            if !shard.file_type()?.is_dir() {
                out.insert(shard.file_name().to_string_lossy().into_owned());
                continue;
            }
            let prefix = shard.file_name().to_string_lossy().into_owned();
            for f in std::fs::read_dir(shard.path())? {
                let f = f?;
                if f.file_type()?.is_file() {
                    out.insert(format!("{prefix}/{}", f.file_name().to_string_lossy()));
                }
            }
        }
        Ok(out)
    };
    let originals = shard_files(&uploads.join("originals"))?;
    let sources = shard_files(&uploads.join("sources"))?;
    let mut incoming_removed = 0;
    if let Ok(entries) = std::fs::read_dir(uploads.join(".incoming")) {
        let cutoff = SystemTime::now() - INCOMING_MAX_AGE;
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_file()
                && meta.modified().is_ok_and(|m| m < cutoff)
                && std::fs::remove_file(e.path()).is_ok()
            {
                incoming_removed += 1;
            }
        }
    }
    Ok(Disk {
        originals,
        sources,
        incoming_removed,
    })
}

/// Runs a check now and stores its report.
pub async fn run(state: &AppState) -> anyhow::Result<Report> {
    let started_at = Utc::now();
    let uploads = state.config.uploads_dir();
    let mut disk = tokio::task::spawn_blocking(move || scan(&uploads)).await??;
    let files_checked = (disk.originals.len() + disk.sources.len()) as i64;

    let mut rows_checked = 0i64;
    let mut missing = Vec::new();
    let mut missing_count = 0i64;
    let mut known_sources = HashSet::new();
    let mut after = Uuid::nil();
    loop {
        let batch: Vec<(Uuid, String, String, Option<String>)> = sqlx::query_as(
            "SELECT id, sha256, mime, source_sha256 FROM media WHERE id > $1 ORDER BY id LIMIT 5000",
        )
        .bind(after)
        .fetch_all(&state.pool)
        .await?;
        let Some(last) = batch.last() else { break };
        after = last.0;
        for (id, sha, mime, source) in batch {
            rows_checked += 1;
            let rel = format!(
                "{}/{sha}.{}",
                &sha[..2.min(sha.len())],
                super::extension(&mime)
            );
            if !disk.originals.remove(&rel) {
                missing_count += 1;
                if missing.len() < LIST_CAP {
                    missing.push(
                        json!({ "id": id, "sha256": sha, "path": format!("originals/{rel}") }),
                    );
                }
            }
            if let Some(src) = source {
                known_sources.insert(src);
            }
        }
    }
    // A kept source `ab/<source_sha>.<ext>` belongs to the row with that source_sha256.
    let source_orphans = disk.sources.iter().filter(|f| {
        let stem = f.rsplit('/').next().unwrap_or(f);
        let sha = stem.split('.').next().unwrap_or(stem);
        !known_sources.contains(sha)
    });
    let mut orphans: Vec<String> = disk
        .originals
        .iter()
        .map(|f| format!("originals/{f}"))
        .chain(source_orphans.map(|f| format!("sources/{f}")))
        .collect();
    orphans.sort();
    let orphan_count = orphans.len() as i64;
    orphans.truncate(LIST_CAP);

    let report = Report {
        id: Uuid::now_v7(),
        started_at,
        finished_at: Utc::now(),
        rows_checked,
        files_checked,
        missing_count,
        orphan_count,
        missing: Value::Array(missing),
        orphans: json!(orphans),
        incoming_removed: disk.incoming_removed,
    };
    sqlx::query(
        "INSERT INTO media_integrity_reports
           (id, started_at, finished_at, rows_checked, files_checked, missing_count, orphan_count,
            missing, orphans, incoming_removed)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(report.id)
    .bind(report.started_at)
    .bind(report.finished_at)
    .bind(report.rows_checked)
    .bind(report.files_checked)
    .bind(report.missing_count)
    .bind(report.orphan_count)
    .bind(&report.missing)
    .bind(&report.orphans)
    .bind(report.incoming_removed)
    .execute(&state.pool)
    .await?;
    if report.missing_count > 0 {
        tracing::error!(
            missing = report.missing_count,
            orphans = report.orphan_count,
            "media integrity: rows point at missing files; restore them from backup"
        );
    } else if report.orphan_count > 0 {
        tracing::warn!(
            orphans = report.orphan_count,
            "media integrity: files with no media row"
        );
    } else {
        tracing::info!(rows = report.rows_checked, "media integrity: clean");
    }
    Ok(report)
}

/// The newest report, if any.
pub async fn latest(pool: &PgPool) -> sqlx::Result<Option<Report>> {
    sqlx::query_as(
        "SELECT id, started_at, finished_at, rows_checked, files_checked, missing_count,
                orphan_count, missing, orphans, incoming_removed
           FROM media_integrity_reports ORDER BY started_at DESC, id DESC LIMIT 1",
    )
    .fetch_optional(pool)
    .await
}

/// Enqueues the next nightly run (deduplicated per occurrence, so every
/// worker can call this every tick).
pub async fn schedule(pool: &PgPool) -> sqlx::Result<usize> {
    let Ok(schedule) = jobs::parse_cron(CRON) else {
        return Ok(0);
    };
    let Some(next) = schedule.after(&Utc::now()).next() else {
        return Ok(0);
    };
    let mut job = NewJob::new(JOB, Vec::new());
    job.run_at = Some(next);
    job.max_attempts = 3;
    job.dedupe_key = Some(format!("cron:{JOB}:{}", next.timestamp()));
    Ok(usize::from(jobs::enqueue(pool, job).await?.is_some()))
}
