//! Module purges reach the backups too (E08-06, `docs/ops/backups.md` §8).
//!
//! A purge ([`crate::extension::lifecycle::purge`]) erases a removed module's
//! data from the live database. Each one is also written to a ledger,
//! `data/backups/purges.jsonl`, next to the backups (so it survives a
//! `cms reset`, a restore and a container rebuild, and goes off-host with
//! them), and the scrub job ([`JOB`]) then rewrites every backup and export
//! bundle in `data/backups/` whose database was read before the purge: the
//! snapshot is loaded into a scratch database, the same purge runs there, and
//! its rows are exported again in place of the old ones, with the manifest's
//! checksums and row counts updated and the purge's id recorded in
//! [`Manifest::purges`]. Off-host restic copies of a scrubbed backup are
//! forgotten and the scrubbed one uploaded in their place, with its original
//! time; until that has succeeded the backup stays listed in
//! `data/backups/.purges-offsite`, and every later run retries it.
//!
//! A copy the scrub can't reach (an export bundle kept elsewhere, an
//! off-host copy made by other means) is caught on restore: [`replay`] runs
//! every purge in the ledger the snapshot predates and doesn't record.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use chrono::{DateTime, SubsecRound, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::snapshot::{self, BlobLocation, Manifest};
use super::{backup, bundle, data};
use crate::config::Config;
use crate::data_root::DataRoot;
use crate::extension::lifecycle;
use crate::jobs::{self, NewJob};
use crate::state::AppState;

/// The job that scrubs backups after a purge (also run by the nightly backup).
pub const JOB: &str = "core.backup.scrub";
pub const LEDGER: &str = "purges.jsonl";

/// One purge, as the ledger records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: Uuid,
    pub module: String,
    /// After the purge committed.
    pub at: DateTime<Utc>,
    /// Backups are rewritten from then on (`purge_grace_days` after `at`);
    /// until then the purge can be cancelled. Absent on older lines: `at`.
    #[serde(default)]
    pub scrub_after: Option<DateTime<Utc>>,
}

impl Entry {
    /// When backups may be rewritten.
    pub fn due(&self) -> DateTime<Utc> {
        self.scrub_after.unwrap_or(self.at)
    }
}

/// A cancellation, appended to the ledger: the purge is never applied to a
/// backup (or replayed on restore) again.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Cancel {
    cancel: Uuid,
    at: DateTime<Utc>,
}

/// Where a purge stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// In its grace period: backups still hold the data until `due`.
    Waiting,
    /// Backups are (being) rewritten.
    Due,
    Cancelled(DateTime<Utc>),
}

pub fn ledger(root: &DataRoot) -> PathBuf {
    root.backups().join(LEDGER)
}

fn append(root: &DataRoot, line: &impl Serialize) -> anyhow::Result<()> {
    let dir = root.backups();
    snapshot::create_private_dir(&dir)?;
    let path = ledger(root);
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut f = options
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    let mut bytes = serde_json::to_vec(line)?;
    bytes.push(b'\n');
    f.write_all(&bytes)?;
    f.sync_all()?;
    super::fix_ownership(&path, super::CMS_OWNER)?;
    Ok(())
}

/// Appends a purge of `module` to the ledger (call once it has committed).
/// Backups are rewritten `grace_days` later.
pub fn record(root: &DataRoot, module: &str, grace_days: u32) -> anyhow::Result<Entry> {
    // Microseconds, as Postgres keeps the scrub job's `run_at`: the ledger
    // and the queue then name the same instant (Linux clocks give nanoseconds).
    let at = Utc::now().trunc_subsecs(6);
    let entry = Entry {
        id: Uuid::now_v7(),
        module: module.to_string(),
        at,
        scrub_after: Some(at + chrono::Duration::days(i64::from(grace_days))),
    };
    append(root, &entry)?;
    Ok(entry)
}

/// Every purge in the ledger with where it stands, oldest first.
pub fn statuses(root: &DataRoot, now: DateTime<Utc>) -> anyhow::Result<Vec<(Entry, Status)>> {
    let path = ledger(root);
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut out: Vec<(Entry, Status)> = Vec::new();
    let mut cancels = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(c) = serde_json::from_str::<Cancel>(line) {
            cancels.push(c);
            continue;
        }
        match serde_json::from_str::<Entry>(line) {
            Ok(e) if is_module_id(&e.module) => {
                let status = if e.due() > now {
                    Status::Waiting
                } else {
                    Status::Due
                };
                out.push((e, status));
            }
            _ => {
                tracing::warn!(line = n + 1, path = %path.display(), "unreadable purge ledger line")
            }
        }
    }
    for c in cancels {
        if let Some((_, status)) = out.iter_mut().find(|(e, _)| e.id == c.cancel) {
            *status = Status::Cancelled(c.at);
        }
    }
    Ok(out)
}

/// The ledger's purges that stand (not cancelled), oldest first. An
/// unreadable line is skipped (and logged): one bad line mustn't stop the
/// others from being applied.
pub fn entries(root: &DataRoot) -> anyhow::Result<Vec<Entry>> {
    Ok(statuses(root, Utc::now())?
        .into_iter()
        .filter(|(_, s)| !matches!(s, Status::Cancelled(_)))
        .map(|(e, _)| e)
        .collect())
}

/// Cancels a purge: backups not yet rewritten keep the module's data, and a
/// restore no longer erases it. The live data is already gone; to get it
/// back, restore a backup taken before the purge. Returns the purge and the
/// backups already rewritten (those no longer hold the data).
pub fn cancel(root: &DataRoot, id: Uuid) -> anyhow::Result<(Entry, Vec<String>)> {
    let Some((entry, status)) = statuses(root, Utc::now())?
        .into_iter()
        .find(|(e, _)| e.id == id)
    else {
        bail!("there's no purge {id} (see `cms backup purges`)");
    };
    if let Status::Cancelled(at) = status {
        bail!("purge {id} was already cancelled at {at}");
    }
    append(
        root,
        &Cancel {
            cancel: id,
            at: Utc::now(),
        },
    )?;
    let rewritten = backup::list(root)?
        .into_iter()
        .filter(|(_, m)| m.purges.contains(&id))
        .map(|(_, m)| m.id)
        .collect();
    Ok((entry, rewritten))
}

/// What the registry accepts as a module id: a ledger line is applied to
/// table names, so nothing else is.
fn is_module_id(s: &str) -> bool {
    crate::extension::capability::is_ident(s) && !s.contains('-')
}

/// The purges `m` predates (its database was read before the purge
/// committed) and doesn't record. Conservative: a backup read while a purge
/// was committing counts as before it.
pub fn pending<'a>(entries: &'a [Entry], m: &Manifest) -> Vec<&'a Entry> {
    let read = m.db_at.unwrap_or(m.created_at);
    entries
        .iter()
        .filter(|e| e.at > read && !m.purges.contains(&e.id))
        .collect()
}

/// What a scrub changed.
#[derive(Debug, Clone, Serialize)]
pub struct Scrubbed {
    /// A backup id, or `exports/<file>` for a bundle.
    pub snapshot: String,
    pub modules: Vec<String>,
    pub items: u64,
    pub related: u64,
    /// Off-host restic copies replaced.
    pub offsite: bool,
}

/// Backups scrubbed locally whose off-host copies still hold the old rows,
/// one id per line (a dot file: not a backup).
pub const OFFSITE_PENDING: &str = ".purges-offsite";

fn offsite_pending(root: &DataRoot) -> anyhow::Result<BTreeSet<String>> {
    match fs::read_to_string(root.backups().join(OFFSITE_PENDING)) {
        Ok(t) => Ok(t
            .lines()
            .map(str::trim)
            .filter(|l| snapshot::safe_rel(l) && !l.contains('/') && !l.starts_with('.'))
            .map(str::to_string)
            .collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(e) => Err(e.into()),
    }
}

fn write_offsite_pending(root: &DataRoot, ids: &BTreeSet<String>) -> anyhow::Result<()> {
    let path = root.backups().join(OFFSITE_PENDING);
    if ids.is_empty() {
        let _ = fs::remove_file(&path);
        return Ok(());
    }
    let tmp = root.backups().join(format!("{OFFSITE_PENDING}.tmp"));
    let _ = fs::remove_file(&tmp); // left by a crash
    let text: String = ids.iter().map(|id| format!("{id}\n")).collect();
    snapshot::write_file(&tmp, text.as_bytes())?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

/// Scrubs every backup and export bundle in `data/backups/` with pending
/// purges. Holds the backup lock, so no backup is written or pruned
/// meanwhile. The scratch database is created next to the configured one
/// for each snapshot, or is `scratch_url` (a database given over to this:
/// its public schema is emptied before each use).
pub async fn scrub(
    config: &Config,
    pool: &PgPool,
    scratch_url: Option<&str>,
) -> anyhow::Result<Vec<Scrubbed>> {
    let restic = backup::Restic::from_env(&config.data_root());
    scrub_with(config, pool, scratch_url, restic.as_ref(), Utc::now()).await
}

/// [`scrub`] with the off-host copy given (`None`: no off-host copy), as of
/// `now` (purges whose grace period ends later are left alone).
pub async fn scrub_with(
    config: &Config,
    pool: &PgPool,
    scratch_url: Option<&str>,
    restic: Option<&backup::Restic>,
    now: DateTime<Utc>,
) -> anyhow::Result<Vec<Scrubbed>> {
    let root = config.data_root();
    // Purges still in their grace period leave the backups alone.
    let all: Vec<Entry> = entries(&root)?
        .into_iter()
        .filter(|e| e.due() <= now)
        .collect();
    if all.is_empty() && offsite_pending(&root)?.is_empty() {
        return Ok(Vec::new());
    }
    let mut lock = pool.acquire().await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(backup::LOCK)
        .execute(&mut *lock)
        .await?;
    let result = scrub_locked(config, &root, &all, scratch_url, restic).await;
    let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(backup::LOCK)
        .execute(&mut *lock)
        .await;
    result
}

async fn scrub_locked(
    config: &Config,
    root: &DataRoot,
    all: &[Entry],
    scratch_url: Option<&str>,
    restic: Option<&backup::Restic>,
) -> anyhow::Result<Vec<Scrubbed>> {
    let mut done = Vec::new();
    let mut failures = Vec::new();
    let mut offsite = offsite_pending(root)?;
    for (dir, manifest) in backup::list(root)? {
        let todo = pending(all, &manifest);
        if todo.is_empty() {
            continue;
        }
        match scrub_dir(config, &dir, &manifest, &todo, scratch_url).await {
            Ok((m, purged)) => {
                if restic.is_some() {
                    // Recorded before the upload is tried, so a failure or a
                    // crash leaves it to the next run.
                    offsite.insert(m.id.clone());
                    write_offsite_pending(root, &offsite)?;
                }
                done.push(Scrubbed {
                    snapshot: m.id.clone(),
                    modules: todo.iter().map(|e| e.module.clone()).collect(),
                    items: purged.items,
                    related: purged.related,
                    offsite: false,
                });
            }
            Err(e) => failures.push(format!("{}: {e:#}", manifest.id)),
        }
    }
    // Off-host copies of scrubbed backups, this run's and any an earlier run
    // couldn't replace.
    if let Some(r) = restic {
        for id in offsite.clone() {
            let dir = root.backups().join(&id);
            let replaced = match Manifest::read(&dir) {
                // Pruned since: restic's own retention forgets its copies.
                Err(_) if !dir.exists() => Ok(()),
                Err(e) => Err(e),
                Ok(m) => backup::offsite_replace(r, root, &dir, &m).await,
            };
            match replaced {
                Ok(()) => {
                    offsite.remove(&id);
                    write_offsite_pending(root, &offsite)?;
                    if let Some(s) = done.iter_mut().find(|s| s.snapshot == id) {
                        s.offsite = true;
                    }
                }
                Err(e) => failures.push(format!(
                    "{id}: replacing the off-host copy failed (retried next run): {e:#}"
                )),
            }
        }
    }
    let exports = root.backups().join("exports");
    if let Ok(read) = fs::read_dir(&exports) {
        let mut zips: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension().is_some_and(|x| x == "zip")
                    && !p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with('.'))
            })
            .collect();
        zips.sort();
        for zip in zips {
            match scrub_bundle(config, root, &zip, all, scratch_url).await {
                Ok(Some(s)) => done.push(s),
                Ok(None) => {}
                Err(e) => failures.push(format!("{}: {e:#}", zip.display())),
            }
        }
    }
    if !failures.is_empty() {
        bail!(
            "scrubbing failed for {} snapshot(s) (they still hold purged data; \
             a restore re-applies the purges): {}",
            failures.len(),
            failures.join("; ")
        );
    }
    Ok(done)
}

/// Rewrites the rows of the snapshot at `dir` without the `todo` modules'
/// data. The new rows are written beside it first; the old `db/` is swapped
/// out only once they and the new manifest are complete.
async fn scrub_dir(
    config: &Config,
    dir: &Path,
    manifest: &Manifest,
    todo: &[&Entry],
    scratch_url: Option<&str>,
) -> anyhow::Result<(Manifest, lifecycle::Purged)> {
    snapshot::verify_files(dir, manifest)
        .context("the snapshot doesn't match its manifest, so it wasn't rewritten")?;
    let parent = dir.parent().context("a snapshot directory has a parent")?;
    let work = parent.join(format!(".scrub-{}", Uuid::now_v7().simple()));
    snapshot::create_private_dir(&work)?;
    let result = async {
        let (exported, purged) =
            purge_into(config, dir, manifest, todo, &work, scratch_url).await?;
        if exported.tables.keys().ne(manifest.tables.keys()) {
            bail!("the scratch database's tables don't match the snapshot's");
        }
        let mut next = manifest.clone();
        next.tables = exported.tables;
        next.sequences = exported.sequences;
        next.files.retain(|rel, _| !rel.starts_with("db/"));
        for rel in snapshot::walk(&work.join("db"))? {
            let key = format!("db/{rel}");
            next.files
                .insert(key, snapshot::hash_file(&work.join("db").join(&rel))?);
        }
        next.purges.extend(todo.iter().map(|e| e.id));
        snapshot::write_file(
            &work.join(snapshot::MANIFEST),
            &serde_json::to_vec_pretty(&next)?,
        )?;
        // The swap: old rows out, new rows and manifest in.
        fs::rename(dir.join("db"), work.join("db.old"))?;
        fs::rename(work.join("db"), dir.join("db"))?;
        fs::rename(work.join(snapshot::MANIFEST), dir.join(snapshot::MANIFEST))?;
        super::fix_ownership(dir, super::CMS_OWNER)?;
        anyhow::Ok((next, purged))
    }
    .await;
    let _ = fs::remove_dir_all(&work);
    result
}

/// Loads the snapshot into a scratch database, purges `todo` there and
/// exports the rows into `out/db/`.
async fn purge_into(
    config: &Config,
    dir: &Path,
    manifest: &Manifest,
    todo: &[&Entry],
    out: &Path,
    scratch_url: Option<&str>,
) -> anyhow::Result<(data::Exported, lifecycle::Purged)> {
    let (url, created) = match scratch_url {
        Some(u) => (u.to_string(), None),
        None => {
            let (url, name) = backup::scratch_database(&config.database_url).await?;
            (url, Some(name))
        }
    };
    let result = async {
        let pool = crate::db::connect(&url)
            .await
            .context("connecting to the scratch database")?;
        let r = async {
            if scratch_url.is_some() {
                // The caller's database, reused for each snapshot.
                super::pg::reset_public_schema(&pool).await?;
            }
            let mut conn = pool.acquire().await?;
            if !super::pg::tables(&mut conn).await?.is_empty() {
                bail!("the scratch database isn't empty");
            }
            drop(conn);
            data::load(&pool, dir, manifest).await?;
            let purged = apply(&pool, manifest, todo).await?;
            let mut conn = pool.acquire().await?;
            sqlx::query("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
                .execute(&mut *conn)
                .await?;
            let excluded: Vec<&str> = manifest
                .excluded_table_data
                .iter()
                .map(String::as_str)
                .collect();
            let exported = data::export(&mut conn, out, &excluded).await;
            let _ = sqlx::query("COMMIT").execute(&mut *conn).await;
            drop(conn);
            anyhow::Ok((exported?, purged))
        }
        .await;
        pool.close().await;
        r
    }
    .await;
    if let Some(name) = created {
        backup::drop_database(&config.database_url, &name).await;
    }
    result
}

/// Runs the `todo` purges against the database behind `pool`, which holds
/// the snapshot `m`'s rows (its object types name the tables).
async fn apply(pool: &PgPool, m: &Manifest, todo: &[&Entry]) -> anyhow::Result<lifecycle::Purged> {
    let types = data::snapshot_types(&m.types)?;
    let mut total = lifecycle::Purged::default();
    for e in todo {
        let p = lifecycle::purge(pool, &types, &e.module).await?;
        total.items += p.items;
        total.related += p.related;
    }
    Ok(total)
}

/// An export bundle: unpacked, scrubbed like a backup, zipped again and put
/// in place of the old file (complete or not at all).
async fn scrub_bundle(
    config: &Config,
    root: &DataRoot,
    zip: &Path,
    all: &[Entry],
    scratch_url: Option<&str>,
) -> anyhow::Result<Option<Scrubbed>> {
    let staging = root
        .backups()
        .join(format!(".scrub-{}", Uuid::now_v7().simple()));
    snapshot::create_private_dir(&staging)?;
    let result = async {
        let dir = staging.join("snapshot");
        let manifest = bundle::extract(zip, &dir)?;
        let todo = pending(all, &manifest);
        if todo.is_empty() {
            return Ok(None);
        }
        if manifest.blob_location != BlobLocation::Inline {
            bail!("an export bundle carries its files inline");
        }
        let (_, purged) = scrub_dir(config, &dir, &manifest, &todo, scratch_url).await?;
        let partial = staging.join("bundle.zip");
        bundle::zip_dir(&dir, &partial)?;
        fs::rename(&partial, zip).with_context(|| format!("replacing {}", zip.display()))?;
        super::fix_ownership(zip, super::CMS_OWNER)?;
        anyhow::Ok(Some(Scrubbed {
            snapshot: format!(
                "exports/{}",
                zip.file_name().and_then(|n| n.to_str()).unwrap_or_default()
            ),
            modules: todo.iter().map(|e| e.module.clone()).collect(),
            items: purged.items,
            related: purged.related,
            offsite: false,
        }))
    }
    .await;
    let _ = fs::remove_dir_all(&staging);
    result
}

/// On restore, with the snapshot's rows loaded: runs the ledger's purges the
/// snapshot predates and doesn't record. Returns the modules purged.
pub async fn replay(pool: &PgPool, root: &DataRoot, m: &Manifest) -> anyhow::Result<Vec<String>> {
    let all = entries(root)?;
    let todo = pending(&all, m);
    if todo.is_empty() {
        return Ok(Vec::new());
    }
    let purged = apply(pool, m, &todo).await?;
    let modules: Vec<String> = todo.iter().map(|e| e.module.clone()).collect();
    crate::audit::record(
        pool,
        None,
        "ops.purges_replayed",
        Some(&m.id),
        json!({
            "modules": modules,
            "purges": todo.iter().map(|e| e.id).collect::<Vec<_>>(),
            "purged_items": purged.items,
            "purged_related": purged.related,
        }),
    )
    .await?;
    Ok(modules)
}

/// Queues the scrub for when the purge's grace period ends. Deduplicated
/// per purge.
pub async fn enqueue(pool: &PgPool, entry: &Entry) -> sqlx::Result<()> {
    let mut job = NewJob::new(JOB, Vec::new());
    job.run_at = Some(entry.due());
    job.max_attempts = 5;
    job.dedupe_key = Some(format!("{JOB}:{}", entry.id));
    jobs::enqueue(pool, job).await.map(|_| ())
}

/// The scrub job.
pub async fn run_job(state: &AppState) -> Result<(), String> {
    let done = scrub(&state.config, &state.pool, None)
        .await
        .map_err(|e| format!("{e:#}"))?;
    if !done.is_empty() {
        tracing::info!(
            snapshots = done.len(),
            "backups scrubbed of purged module data"
        );
        crate::audit::record(
            &state.pool,
            None,
            "backup.scrubbed",
            None,
            json!({ "snapshots": done }),
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(read: &str, purges: Vec<Uuid>) -> Manifest {
        let mut m: Manifest = serde_json::from_value(json!({
            "format": snapshot::FORMAT, "id": "x", "kind": "nightly",
            "created_at": "2026-10-18T03:00:00Z", "db_at": read,
            "core_version": "0", "core_migration": 1, "postgres_major": 17,
            "postgres_version": "", "sequences": {}, "types": [], "install_id": null,
            "site_title": "", "active_release": null, "site": null, "tables": {},
            "excluded_table_data": [], "files": {}, "blobs": {},
            "blob_location": "store", "releases": {}
        }))
        .unwrap();
        m.purges = purges;
        m
    }

    fn entry(module: &str, at: &str) -> Entry {
        Entry {
            id: Uuid::now_v7(),
            module: module.into(),
            at: at.parse().unwrap(),
            scrub_after: None,
        }
    }

    #[test]
    fn only_purges_after_the_database_was_read_and_not_yet_applied_are_pending() {
        let before = entry("old", "2026-10-18T01:00:00Z");
        let after = entry("notes", "2026-10-18T02:50:00Z");
        let applied = entry("shop", "2026-10-18T02:55:00Z");
        let all = vec![before.clone(), after.clone(), applied.clone()];
        // Read at 02:47, the manifest written at 03:00: a purge at 02:50 may
        // not be in the rows, so it's pending.
        let m = manifest("2026-10-18T02:47:00Z", vec![applied.id]);
        let due: Vec<&str> = pending(&all, &m)
            .iter()
            .map(|e| e.module.as_str())
            .collect();
        assert_eq!(due, ["notes"]);

        // An older manifest without db_at falls back to created_at (03:00).
        let mut m = manifest("2026-10-18T02:47:00Z", vec![]);
        m.db_at = None;
        assert!(pending(&all, &m).is_empty());
    }

    #[test]
    fn the_ledger_skips_lines_it_cannot_trust() {
        let tmp = tempfile::tempdir().unwrap();
        let root = DataRoot::new(tmp.path());
        let e = record(&root, "notes", 7).unwrap();
        let mut text = fs::read_to_string(ledger(&root)).unwrap();
        text.push_str("not json\n");
        text.push_str(
            &serde_json::to_string(&json!({
                "id": Uuid::now_v7(), "module": "x; DROP TABLE users", "at": Utc::now()
            }))
            .unwrap(),
        );
        text.push('\n');
        fs::write(ledger(&root), text).unwrap();
        assert_eq!(entries(&root).unwrap(), [e]);
    }

    #[test]
    fn a_purge_waits_out_its_grace_period_and_can_be_cancelled() {
        let tmp = tempfile::tempdir().unwrap();
        let root = DataRoot::new(tmp.path());
        let waiting = record(&root, "notes", 7).unwrap();
        let now_due = record(&root, "shop", 0).unwrap();
        assert_eq!(
            (waiting.due() - waiting.at).num_days(),
            7,
            "backups are rewritten a week later"
        );
        let st = statuses(&root, Utc::now()).unwrap();
        assert_eq!(st[0].1, Status::Waiting);
        assert_eq!(st[1].1, Status::Due);
        let later = statuses(&root, Utc::now() + chrono::Duration::days(8)).unwrap();
        assert_eq!(later[0].1, Status::Due);

        let (cancelled, rewritten) = cancel(&root, waiting.id).unwrap();
        assert_eq!(cancelled.module, "notes");
        assert!(rewritten.is_empty());
        assert!(matches!(
            statuses(&root, Utc::now()).unwrap()[0].1,
            Status::Cancelled(_)
        ));
        // A cancelled purge isn't applied to backups or replayed on restore.
        assert_eq!(entries(&root).unwrap(), [now_due]);
        assert!(cancel(&root, waiting.id).is_err(), "only once");
        assert!(cancel(&root, Uuid::now_v7()).is_err(), "an unknown id");
    }
}
