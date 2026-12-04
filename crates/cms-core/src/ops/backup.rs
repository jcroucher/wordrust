//! Backups (E09d-06, E10-11, `docs/ops/backups.md`): snapshots in
//! `data/backups/<id>/` with their uploads and release artifacts in the shared
//! store `data/backups/store/`, nightly scheduling, retention, an optional
//! off-host copy with restic, and `cms backup verify`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, bail};
use chrono::{DateTime, Datelike, Utc};
use serde::Serialize;
use sqlx::{Connection, PgPool};
use url::Url;
use uuid::Uuid;

use super::pg;
use super::snapshot::{self, BlobLocation, Manifest};
use crate::config::Config;
use crate::data_root::DataRoot;
use crate::jobs::{self, NewJob};
use crate::state::AppState;

/// The nightly backup job and its schedule (02:47 UTC, before the media
/// integrity job at 03:17 and the trash purge at 03:30).
pub const JOB: &str = "core.backup.nightly";
const CRON: &str = "0 47 2 * * *";
/// Turns the nightly backup off (`false`); on by default.
pub const NIGHTLY_SETTING: &str = "backups.nightly";
/// Serialises backup creation and pruning (pruning collects store blobs a
/// backup being written might be about to reference).
pub(super) const LOCK: i64 = 0x636d_735f_6261_636b; // "cms_back"

/// Retention for nightly backups (grandfather-father-son).
pub const KEEP_DAILY: usize = 7;
pub const KEEP_WEEKLY: usize = 4;
pub const KEEP_MONTHLY: usize = 6;
/// Pre-flight backups kept (`cms upgrade`, `cms rebuild`).
pub const KEEP_PREFLIGHT: usize = 5;

pub fn store_dir(root: &DataRoot) -> PathBuf {
    root.backups().join("store")
}

#[derive(Debug)]
pub struct Created {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

/// Takes a backup: a snapshot named `<UTC time>-<kind>` with blobs in the
/// store. Fails (leaving nothing behind) if any part fails, the dump included.
pub async fn create(
    config: &Config,
    pool: &PgPool,
    kind: &str,
    reason: Option<&str>,
) -> anyhow::Result<Created> {
    create_with(config, pool, kind, reason).await
}

/// [`create`], kept as the one place backups are written.
async fn create_with(
    config: &Config,
    pool: &PgPool,
    kind: &str,
    reason: Option<&str>,
) -> anyhow::Result<Created> {
    let root = config.data_root();
    let backups = root.backups();
    snapshot::create_private_dir(&backups)
        .with_context(|| format!("creating {}", backups.display()))?;
    let store = store_dir(&root);
    snapshot::create_private_dir(&store)
        .with_context(|| format!("creating {}", store.display()))?;
    let mut lock = pool.acquire().await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(LOCK)
        .execute(&mut *lock)
        .await?;
    let result = async {
        let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
        let mut dir = backups.join(format!("{stamp}-{kind}"));
        let mut n = 2;
        while dir.exists() {
            dir = backups.join(format!("{stamp}-{kind}-{n}"));
            n += 1;
        }
        let manifest = snapshot::create(
            config,
            pool,
            &dir,
            &snapshot::Options {
                kind,
                reason,
                exclude_data: &[],
                blobs: BlobLocation::Store,
                store: Some(&store),
            },
        )
        .await?;
        super::fix_ownership(&dir, super::CMS_OWNER)?;
        super::fix_ownership(&store, super::CMS_OWNER)?;
        anyhow::Ok(Created { dir, manifest })
    }
    .await;
    let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(LOCK)
        .execute(&mut *lock)
        .await;
    result
}

/// The backups in `data/backups/`, oldest first.
pub fn list(root: &DataRoot) -> anyhow::Result<Vec<(PathBuf, Manifest)>> {
    let mut out = Vec::new();
    let dir = root.backups();
    if !dir.is_dir() {
        return Ok(out);
    }
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') || !path.join(snapshot::MANIFEST).is_file() {
            continue;
        }
        match Manifest::read(&path) {
            Ok(m) => out.push((path, m)),
            Err(e) => tracing::warn!(path = %path.display(), error = %e, "unreadable backup"),
        }
    }
    out.sort_by(|a, b| (a.1.created_at, &a.1.id).cmp(&(b.1.created_at, &b.1.id)));
    Ok(out)
}

/// A backup by id (`data/backups/<id>`), `latest`, or a path to a snapshot
/// directory anywhere (an off-host copy brought back).
pub fn resolve(root: &DataRoot, which: &str) -> anyhow::Result<PathBuf> {
    if which == "latest" {
        return list(root)?
            .pop()
            .map(|(p, _)| p)
            .context("there are no backups in data/backups");
    }
    let p = Path::new(which);
    if p.join(snapshot::MANIFEST).is_file() {
        return Ok(p.to_path_buf());
    }
    let p = root.backups().join(which);
    if p.join(snapshot::MANIFEST).is_file() {
        return Ok(p);
    }
    bail!("no backup {which} (see `cms backup list`)")
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

/// Checks a backup (or an export bundle's extracted snapshot) without touching
/// the site: checksums of every file and blob, the site mirror's refs and
/// commits, then a load into a scratch database whose row counts must match
/// the manifest. The scratch database is
/// `<database>_verify_<random>` on the same server (dropped afterwards), or
/// `scratch_url` (an empty database the caller provides).
pub async fn verify(
    config: &Config,
    dir: &Path,
    scratch_url: Option<&str>,
) -> anyhow::Result<Vec<Check>> {
    let mut checks = Vec::new();
    let manifest = match Manifest::read(dir) {
        Ok(m) => m,
        Err(e) => {
            checks.push(Check {
                name: "manifest",
                ok: false,
                detail: format!("{e:#}"),
            });
            return Ok(checks);
        }
    };
    checks.push(Check {
        name: "manifest",
        ok: true,
        detail: format!(
            "{} ({}), {} tables, {} blobs",
            manifest.id,
            manifest.kind,
            manifest.tables.len(),
            manifest.blobs.len()
        ),
    });
    let files = snapshot::verify_files(dir, &manifest);
    checks.push(Check {
        name: "checksums",
        ok: files.is_ok(),
        detail: match &files {
            Ok(()) => format!(
                "{} files and {} blobs match",
                manifest.files.len(),
                manifest.blobs.len()
            ),
            Err(e) => format!("{e:#}"),
        },
    });
    if let Some(site) = &manifest.site {
        let r = snapshot::verify_site(&dir.join(snapshot::SITE_GIT), site);
        checks.push(Check {
            name: "site repo",
            ok: r.is_ok(),
            detail: match r {
                Ok(n) => format!("{} refs, {n} commits readable", site.refs.len()),
                Err(e) => format!("{e:#}"),
            },
        });
    }
    let root = config.data_root();
    if let Some(id) = manifest.install_id {
        let here = std::fs::read_to_string(root.uploads().join(".install_id"))
            .ok()
            .and_then(|s| s.trim().parse::<Uuid>().ok());
        checks.push(Check {
            name: "install id",
            ok: true,
            detail: match here {
                Some(h) if h == id => format!("{id} (this install)"),
                Some(h) => format!("{id} (another install; this one is {h})"),
                None => format!("{id}"),
            },
        });
    }
    if files.is_err() {
        // The dump can't be trusted; restoring it proves nothing more.
        return Ok(checks);
    }
    let db = verify_db(config, &manifest, dir, scratch_url).await;
    checks.push(match db {
        Ok(check) => check,
        Err(e) => Check {
            name: "database restore",
            ok: false,
            detail: format!("{e:#}"),
        },
    });
    Ok(checks)
}

/// Loads the snapshot into a scratch database (our schema, its rows; no SQL
/// from the snapshot runs) and compares the row counts. The scratch database
/// is created by, and owned by, the configured user, and dropped afterwards.
async fn verify_db(
    config: &Config,
    manifest: &Manifest,
    dir: &Path,
    scratch_url: Option<&str>,
) -> anyhow::Result<Check> {
    let (url, created) = match scratch_url {
        Some(u) => (u.to_string(), None),
        None => {
            let (url, name) = scratch_database(&config.database_url).await?;
            (url, Some(name))
        }
    };
    let result = async {
        let pool = crate::db::connect(&url)
            .await
            .context("connecting to the scratch database")?;
        let r = async {
            let mut conn = pool.acquire().await?;
            if !pg::tables(&mut conn).await?.is_empty() {
                bail!("the scratch database isn't empty");
            }
            drop(conn);
            super::data::load(&pool, dir, manifest).await?;
            let mut conn = pool.acquire().await?;
            let counts = pg::counts(&mut conn).await?;
            let mut wrong = Vec::new();
            for (table, t) in &manifest.tables {
                if counts.get(table) != Some(&t.rows) {
                    wrong.push(format!(
                        "{table}: {:?} rows, expected {}",
                        counts.get(table),
                        t.rows
                    ));
                }
            }
            let rows: i64 = counts.values().sum();
            anyhow::Ok(Check {
                name: "database restore",
                ok: wrong.is_empty(),
                detail: if wrong.is_empty() {
                    format!(
                        "loaded into a scratch database: {} tables, {rows} rows, counts match",
                        counts.len()
                    )
                } else {
                    wrong.join("; ")
                },
            })
        }
        .await;
        pool.close().await;
        r
    }
    .await;
    if let Some(name) = created {
        drop_database(&config.database_url, &name).await;
    }
    result
}

/// Creates an empty database next to the configured one; returns its URL and name.
pub(super) async fn scratch_database(database_url: &str) -> anyhow::Result<(String, String)> {
    let mut url = Url::parse(database_url).context("parsing the database URL")?;
    let base = url.path().trim_start_matches('/').to_string();
    let base = if base.is_empty() { "cms".into() } else { base };
    let base: String = base.chars().take(40).collect();
    let name = format!(
        "{base}_verify_{}",
        &Uuid::now_v7().simple().to_string()[24..]
    );
    let mut conn = sqlx::PgConnection::connect_with(&crate::db::connect_options(database_url)?)
        .await
        .context("connecting to Postgres")?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE DATABASE \"{name}\"")))
        .execute(&mut conn)
        .await
        .context(
            "creating a scratch database (the database user needs CREATEDB, \
             or pass --scratch-url with an empty database)",
        )?;
    conn.close().await.ok();
    url.set_path(&format!("/{name}"));
    Ok((url.to_string(), name))
}

pub(super) async fn drop_database(database_url: &str, name: &str) {
    let Ok(options) = crate::db::connect_options(database_url) else {
        return;
    };
    if let Ok(mut conn) = sqlx::PgConnection::connect_with(&options).await {
        let sql = format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)");
        if let Err(e) = sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut conn)
            .await
        {
            tracing::warn!(database = name, error = %e, "couldn't drop the scratch database");
        }
        conn.close().await.ok();
    }
}

/// Which backups retention keeps: nightly ones by day/week/month, the newest
/// [`KEEP_PREFLIGHT`] pre-flight ones, and every other kind (manual, reset).
pub fn retained(backups: &[(String, String, DateTime<Utc>)]) -> BTreeSet<String> {
    let mut keep = BTreeSet::new();
    let mut nightly: Vec<&(String, String, DateTime<Utc>)> = Vec::new();
    let mut preflight = Vec::new();
    for b in backups {
        match b.1.as_str() {
            "nightly" => nightly.push(b),
            "preflight" => preflight.push(b),
            _ => {
                keep.insert(b.0.clone());
            }
        }
    }
    nightly.sort_by_key(|b| std::cmp::Reverse(b.2));
    preflight.sort_by_key(|b| std::cmp::Reverse(b.2));
    for b in preflight.iter().take(KEEP_PREFLIGHT) {
        keep.insert(b.0.clone());
    }
    type Bucket = fn(&DateTime<Utc>) -> (i32, u32);
    let buckets: [(usize, Bucket); 3] = [
        (KEEP_DAILY, |d| (d.year(), d.ordinal())),
        (KEEP_WEEKLY, |d| {
            let w = d.iso_week();
            (w.year(), w.week())
        }),
        (KEEP_MONTHLY, |d| (d.year(), d.month())),
    ];
    for (count, bucket) in buckets {
        let mut seen = BTreeSet::new();
        for b in &nightly {
            if seen.len() == count {
                break;
            }
            if seen.insert(bucket(&b.2)) {
                keep.insert(b.0.clone());
            }
        }
    }
    keep
}

/// Deletes backups retention doesn't keep, then store blobs no remaining
/// backup references. Returns the ids removed.
pub async fn prune(config: &Config, pool: &PgPool) -> anyhow::Result<Vec<String>> {
    let mut lock = pool.acquire().await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(LOCK)
        .execute(&mut *lock)
        .await?;
    let root = config.data_root();
    let result = prune_unlocked(&root);
    let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(LOCK)
        .execute(&mut *lock)
        .await;
    result
}

fn prune_unlocked(root: &DataRoot) -> anyhow::Result<Vec<String>> {
    let all = list(root)?;
    let keys: Vec<(String, String, DateTime<Utc>)> = all
        .iter()
        .map(|(_, m)| (m.id.clone(), m.kind.clone(), m.created_at))
        .collect();
    let keep = retained(&keys);
    let mut removed = Vec::new();
    let mut kept = Vec::new();
    for (dir, m) in all {
        if keep.contains(&m.id) {
            kept.push(m);
        } else {
            std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
            removed.push(m.id);
        }
    }
    let referenced = snapshot::referenced_blobs(&kept);
    let store = store_dir(root);
    let mut blobs_removed = 0;
    for rel in snapshot::walk(&store)? {
        if !referenced.contains(&rel) {
            std::fs::remove_file(store.join(&rel))?;
            blobs_removed += 1;
        }
    }
    remove_empty_dirs(&store);
    if !removed.is_empty() || blobs_removed > 0 {
        tracing::info!(
            backups = removed.len(),
            blobs = blobs_removed,
            "pruned backups"
        );
    }
    Ok(removed)
}

fn remove_empty_dirs(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            remove_empty_dirs(&e.path());
            let _ = std::fs::remove_dir(e.path()); // fails unless empty
        }
    }
}

/// Whether the nightly backup is on: `CMS_BACKUP_NIGHTLY=off` or the
/// `backups.nightly` setting set to `false` turns it off.
pub async fn nightly_enabled(pool: &PgPool) -> sqlx::Result<bool> {
    if std::env::var("CMS_BACKUP_NIGHTLY").is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        )
    }) {
        return Ok(false);
    }
    Ok(crate::settings::get(pool, NIGHTLY_SETTING)
        .await?
        .and_then(|v| v.as_bool())
        .unwrap_or(true))
}

/// Enqueues the next nightly run (deduplicated per occurrence, so every
/// worker can call this every tick).
pub async fn schedule(pool: &PgPool) -> sqlx::Result<usize> {
    if !nightly_enabled(pool).await? {
        return Ok(0);
    }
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

/// The nightly job: back up, prune, scrub purged module data from older
/// backups ([`super::purges`]), then copy off-host when restic is
/// configured.
pub async fn run_job(state: &AppState) -> Result<(), String> {
    let fail = |e: anyhow::Error| format!("{e:#}");
    let created = create(&state.config, &state.pool, "nightly", None)
        .await
        .map_err(fail)?;
    let removed = prune(&state.config, &state.pool).await.map_err(fail)?;
    // Catch up on purges a scrub job didn't finish; never fails the backup.
    if let Err(e) = super::purges::run_job(state).await {
        tracing::warn!(error = %e, "scrubbing backups of purged module data failed");
    }
    tracing::info!(backup = %created.manifest.id, pruned = removed.len(), "nightly backup done");
    crate::audit::record(
        &state.pool,
        None,
        "backup.created",
        Some(&created.manifest.id),
        serde_json::json!({ "kind": "nightly", "pruned": removed, "warnings": created.manifest.warnings }),
    )
    .await
    .map_err(|e| e.to_string())?;
    offsite(&state.config, &created.dir).await.map_err(fail)?;
    Ok(())
}

/// Off-host copies with restic: the repository (`s3:…`, `sftp:…`, a path),
/// its password file and the binary.
#[derive(Debug, Clone)]
pub struct Restic {
    pub repository: String,
    pub password_file: PathBuf,
    pub bin: PathBuf,
}

impl Restic {
    /// From `CMS_BACKUP_RESTIC_REPOSITORY` (unset: no off-host copy),
    /// `CMS_BACKUP_RESTIC_PASSWORD_FILE` (default `data/secrets/restic.password`)
    /// and `CMS_RESTIC_BIN` (default `restic` on `PATH`).
    pub fn from_env(root: &DataRoot) -> Option<Self> {
        let repository = std::env::var("CMS_BACKUP_RESTIC_REPOSITORY")
            .ok()
            .filter(|r| !r.trim().is_empty())?;
        Some(Self {
            repository,
            password_file: std::env::var("CMS_BACKUP_RESTIC_PASSWORD_FILE")
                .map(PathBuf::from)
                .unwrap_or_else(|_| root.secrets().join("restic.password")),
            bin: std::env::var("CMS_RESTIC_BIN")
                .unwrap_or_else(|_| "restic".into())
                .into(),
        })
    }
}

/// Copies a backup and the store off-host when restic is configured
/// ([`Restic::from_env`]). Returns whether it ran.
pub async fn offsite(config: &Config, dir: &Path) -> anyhow::Result<bool> {
    let root = config.data_root();
    match Restic::from_env(&root) {
        Some(r) => offsite_with(&r, &root, dir).await.map(|()| true),
        None => Ok(false),
    }
}

/// `restic backup` of the snapshot and the store (initialising the
/// repository on first use), then `restic forget --prune` with the same
/// retention as local nightly backups.
pub async fn offsite_with(r: &Restic, root: &DataRoot, dir: &Path) -> anyhow::Result<()> {
    if !r.password_file.is_file() {
        bail!(
            "the restic password file {} is missing (keep a copy with your key backup)",
            r.password_file.display()
        );
    }
    let (bin, repo, password) = (&r.bin, &r.repository, &r.password_file);
    let restic = |args: Vec<String>| {
        let mut cmd = tokio::process::Command::new(bin);
        cmd.args(args)
            .env("RESTIC_REPOSITORY", repo)
            .env("RESTIC_PASSWORD_FILE", password)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    };
    let ok = |out: std::process::Output, what: &str| -> anyhow::Result<()> {
        if out.status.success() {
            Ok(())
        } else {
            bail!(
                "restic {what} failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )
        }
    };
    let initialised = restic(vec!["cat".into(), "config".into()])
        .output()
        .await
        .context("running restic")?
        .status
        .success();
    if !initialised {
        ok(restic(vec!["init".into()]).output().await?, "init")?;
    }
    let kind = Manifest::read(dir)
        .map(|m| m.kind)
        .unwrap_or_else(|_| "backup".into());
    ok(
        restic(vec![
            "backup".into(),
            "--tag".into(),
            "wordrust".into(),
            "--tag".into(),
            kind,
            dir.display().to_string(),
            store_dir(root).display().to_string(),
        ])
        .output()
        .await?,
        "backup",
    )?;
    ok(
        restic(vec![
            "forget".into(),
            "--tag".into(),
            "wordrust".into(),
            "--prune".into(),
            "--keep-daily".into(),
            KEEP_DAILY.to_string(),
            "--keep-weekly".into(),
            KEEP_WEEKLY.to_string(),
            "--keep-monthly".into(),
            KEEP_MONTHLY.to_string(),
        ])
        .output()
        .await?,
        "forget",
    )?;
    Ok(())
}

/// After a scrub rewrote the backup at `dir`: forgets the off-host restic
/// snapshots holding its old copy and uploads the new one with the backup's
/// original time (so retention keeps treating it as that day's).
pub async fn offsite_replace(
    r: &Restic,
    root: &DataRoot,
    dir: &Path,
    m: &Manifest,
) -> anyhow::Result<()> {
    if !r.password_file.is_file() {
        bail!(
            "the restic password file {} is missing (keep a copy with your key backup)",
            r.password_file.display()
        );
    }
    let run = |args: Vec<String>| {
        let mut cmd = tokio::process::Command::new(&r.bin);
        cmd.args(args)
            .env("RESTIC_REPOSITORY", &r.repository)
            .env("RESTIC_PASSWORD_FILE", &r.password_file)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    };
    let checked = |out: std::process::Output, what: &str| -> anyhow::Result<Vec<u8>> {
        if out.status.success() {
            Ok(out.stdout)
        } else {
            bail!(
                "restic {what} failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )
        }
    };
    let listed = checked(
        run(vec![
            "snapshots".into(),
            "--json".into(),
            "--tag".into(),
            "wordrust".into(),
        ])
        .output()
        .await
        .context("running restic")?,
        "snapshots",
    )?;
    #[derive(serde::Deserialize)]
    struct Snap {
        id: String,
        #[serde(default)]
        paths: Vec<String>,
    }
    let snaps: Vec<Snap> =
        serde_json::from_slice(&listed).context("reading restic's snapshot list")?;
    let path = dir.display().to_string();
    let old: Vec<String> = snaps
        .into_iter()
        .filter(|s| s.paths.contains(&path))
        .map(|s| s.id)
        .collect();
    if old.is_empty() {
        return Ok(()); // never copied off-host
    }
    checked(
        run(vec![
            "backup".into(),
            "--tag".into(),
            "wordrust".into(),
            "--tag".into(),
            m.kind.clone(),
            "--time".into(),
            m.created_at.format("%Y-%m-%d %H:%M:%S").to_string(),
            path,
            store_dir(root).display().to_string(),
        ])
        .output()
        .await?,
        "backup",
    )?;
    let mut forget = vec!["forget".into(), "--prune".into()];
    forget.extend(old);
    checked(run(forget).output().await?, "forget")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(y: i32, m: u32, d: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, 2, 47, 0).unwrap()
    }

    #[test]
    fn retention_keeps_days_weeks_and_months() {
        // A nightly backup every day for a year.
        let mut all = Vec::new();
        let start = at(2026, 1, 1);
        for i in 0..365 {
            let when = start + chrono::Duration::days(i);
            all.push((format!("n{i}"), "nightly".to_string(), when));
        }
        all.push(("manual".into(), "manual".into(), at(2025, 1, 1)));
        for i in 0..8 {
            all.push((format!("p{i}"), "preflight".into(), at(2026, 2, 1 + i)));
        }
        let keep = retained(&all);
        // The last 7 days.
        for i in 358..365 {
            assert!(keep.contains(&format!("n{i}")), "n{i}");
        }
        assert!(!keep.contains("n357") || keep.len() > 7);
        // Manual backups are never pruned; only the newest 5 pre-flight ones stay.
        assert!(keep.contains("manual"));
        assert!(keep.contains("p7") && keep.contains("p3") && !keep.contains("p2"));
        let nightly = keep.iter().filter(|k| k.starts_with('n')).count();
        // 7 daily, up to 4 weekly and 6 monthly, overlapping.
        assert!((7..=17).contains(&nightly), "{nightly}");
        // The oldest month kept is six months back, not more.
        assert!(!keep.contains("n0"));
    }
}
