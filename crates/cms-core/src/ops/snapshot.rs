//! Snapshots: one consistent copy of an install, the unit of backups, export
//! bundles and restores (`docs/ops/backups.md`).
//!
//! A snapshot directory holds:
//!
//! ```text
//! manifest.json   what this is, where it came from, row counts, every file's SHA-256
//! db/<table>.copy each table's rows (COPY text, UTC), all from one REPEATABLE READ
//!                 transaction; no SQL (see [`super::data`])
//! site.git/       a bare mirror of the site repo: every ref (branches, drafts/*, cr/*, tags)
//! uploads/…       originals/, sources/ and forms/ (inline snapshots only)
//! releases/<sha>/ the release artifacts in the rollback window, unsigned (inline only)
//! ```
//!
//! Uploads and release artifacts are *blobs*. An export bundle carries them
//! inline; nightly backups put them in a shared, content-addressed store
//! (`data/backups/store/`) so each night copies only what's new. Image
//! variants, the `.cwasm` cache, build caches and `data/secrets/` are never in
//! a snapshot: the first three are regenerated, and the keys are per host.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use git2::{Repository, RepositoryInitOptions, build::CheckoutBuilder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use super::data;
pub use super::data::TableData;
use super::pg;
use crate::config::Config;

pub const FORMAT: &str = "wordrust-snapshot/1";
pub const MANIFEST: &str = "manifest.json";
pub const SITE_GIT: &str = "site.git";

/// Tables whose rows an export bundle leaves out (their definitions stay).
/// Credentials and anything that would act on its own on another host:
///
/// - `sessions`: signed-in sessions (hashes of cookie tokens).
/// - `account_tokens`: password-reset, verification and invitation links.
/// - `mcp_tokens`: personal access tokens (hashes). Re-issue them after a move.
/// - `oauth_codes`, `oauth_access_tokens`, `oauth_refresh_tokens`: OAuth grants
///   (hashes); clients sign in again. `oauth_barriers` only guard those.
///   Registered clients (`oauth_clients`) travel.
/// - `approvals`: single-use approval nonces; tokens are signed with a host key
///   that doesn't travel anyway.
/// - `emails`: the delivery log. Captured mail holds rendered bodies with live
///   links, and queued mail would be sent again from the new host.
///
/// Backups (same site, same host) keep everything.
pub const EXPORT_EXCLUDED: &[&str] = &[
    "sessions",
    "account_tokens",
    "mcp_tokens",
    "mcp_confirmations",
    "oauth_codes",
    "oauth_access_tokens",
    "oauth_refresh_tokens",
    "oauth_barriers",
    "approvals",
    "emails",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobLocation {
    /// Inside the snapshot (export bundles).
    Inline,
    /// In the backups' shared store, `data/backups/store/`.
    Store,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleasePointer {
    pub id: Uuid,
    pub commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SiteRefs {
    /// What `HEAD` points at, e.g. `refs/heads/main`.
    pub head: Option<String>,
    pub refs: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub id: String,
    /// `export`, `nightly`, `preflight`, `manual`, `reset`.
    pub kind: String,
    #[serde(default)]
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    /// When the database was read (its snapshot transaction began); older
    /// manifests don't say, and `created_at` stands in.
    #[serde(default)]
    pub db_at: Option<DateTime<Utc>>,
    /// Module purges ([`super::purges`]) applied to this snapshot's rows
    /// after it was taken.
    #[serde(default)]
    pub purges: Vec<Uuid>,
    pub core_version: String,
    /// The newest core migration applied in the dumped database.
    pub core_migration: i32,
    pub postgres_major: u32,
    /// `SHOW server_version` of the source (for the record).
    pub postgres_version: String,
    pub install_id: Option<Uuid>,
    pub site_title: String,
    pub active_release: Option<ReleasePointer>,
    pub site: Option<SiteRefs>,
    /// Every table's columns and row count at the snapshot (its rows are
    /// `db/<table>.copy`). Excluded tables aren't listed.
    pub tables: BTreeMap<String, TableData>,
    /// Sequence values (`None`: never used).
    pub sequences: BTreeMap<String, Option<i64>>,
    /// The applied object-type schemas (`object_types.schema`), validated
    /// like release schemas on restore.
    pub types: Vec<serde_json::Value>,
    /// `object_types.hash` per type at the source.
    #[serde(default)]
    pub type_hashes: BTreeMap<String, String>,
    /// Tables left out with their rows ([`EXPORT_EXCLUDED`] for exports);
    /// a restore creates them empty.
    pub excluded_table_data: Vec<String>,
    /// Files inside the snapshot directory (`db.dump`, `site.git/…`).
    pub files: BTreeMap<String, FileEntry>,
    /// Uploads and release files, by path relative to the blob root.
    pub blobs: BTreeMap<String, FileEntry>,
    pub blob_location: BlobLocation,
    /// Release artifacts included: commit → artifact hash.
    pub releases: BTreeMap<String, String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl Manifest {
    pub fn read(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join(MANIFEST);
        let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        let m: Manifest = serde_json::from_slice(&bytes)
            .with_context(|| format!("{} isn't a snapshot manifest", path.display()))?;
        if m.format != FORMAT {
            bail!(
                "{} has format {:?}; this cms reads {FORMAT}",
                path.display(),
                m.format
            );
        }
        m.validate()?;
        Ok(m)
    }

    /// Checks every path the manifest names before anything is read or
    /// written with it: relative, no `..`/`.`/empty segments, and under the
    /// directories a snapshot has. Release commits are 40 hex characters.
    /// A crafted bundle can't make a restore write outside the data root.
    pub fn validate(&self) -> anyhow::Result<()> {
        if !safe_rel(&self.id) || self.id.contains('/') {
            bail!("the manifest's id {:?} isn't a plain name", self.id);
        }
        for commit in self.releases.keys() {
            if !is_commit(commit) {
                bail!("the manifest names a release {commit:?} that isn't a 40-character commit");
            }
        }
        for rel in self.files.keys() {
            let table_file = rel
                .strip_prefix("db/")
                .and_then(|r| r.strip_suffix(".copy"))
                .is_some_and(|t| self.tables.contains_key(t));
            if !safe_rel(rel) || !(table_file || rel.starts_with("site.git/")) {
                bail!("the manifest lists an unexpected file {rel:?}");
            }
        }
        for (table, t) in &self.tables {
            if !data::is_ident(table) || t.columns.iter().any(|c| !data::is_ident(c)) || t.rows < 0
            {
                bail!("the manifest lists an unexpected table {table:?}");
            }
            if !self.files.contains_key(&data::table_file(table)) {
                bail!("the manifest lists table {table:?} without its data file");
            }
        }
        if let Some(s) = self.sequences.keys().find(|s| !data::is_ident(s)) {
            bail!("the manifest lists an unexpected sequence {s:?}");
        }
        if let Some(t) = self.excluded_table_data.iter().find(|t| !data::is_ident(t)) {
            bail!("the manifest lists an unexpected table {t:?}");
        }
        for rel in self.blobs.keys() {
            let ok = safe_rel(rel)
                && (rel.starts_with("uploads/originals/")
                    || rel.starts_with("uploads/sources/")
                    || rel.starts_with("uploads/forms/")
                    || rel
                        .strip_prefix("releases/")
                        .and_then(|r| r.split_once('/'))
                        .is_some_and(|(c, _)| self.releases.contains_key(c)));
            if !ok {
                bail!("the manifest lists an unexpected blob {rel:?}");
            }
        }
        Ok(())
    }

    /// Where the blobs of the snapshot at `dir` are.
    pub fn blob_root(&self, dir: &Path) -> PathBuf {
        match self.blob_location {
            BlobLocation::Inline => dir.to_path_buf(),
            BlobLocation::Store => store_for(dir),
        }
    }
}

/// The shared blob store of the backups directory a snapshot lives in.
pub fn store_for(snapshot_dir: &Path) -> PathBuf {
    snapshot_dir
        .parent()
        .unwrap_or(Path::new("."))
        .join("store")
}

pub struct Options<'a> {
    pub kind: &'a str,
    pub reason: Option<&'a str>,
    pub exclude_data: &'a [&'a str],
    pub blobs: BlobLocation,
    /// The store, for [`BlobLocation::Store`].
    pub store: Option<&'a Path>,
}

/// Takes a snapshot of the install into `dir` (which must not exist). The
/// directory appears complete or not at all.
pub async fn create(
    config: &Config,
    pool: &PgPool,
    dir: &Path,
    opts: &Options<'_>,
) -> anyhow::Result<Manifest> {
    if dir.exists() {
        bail!("{} already exists", dir.display());
    }
    let id = dir
        .file_name()
        .and_then(|n| n.to_str())
        .context("the snapshot directory has no name")?
        .to_string();
    let partial = dir.with_file_name(format!(".{id}.partial"));
    let _ = fs::remove_dir_all(&partial);
    create_private_dir(&partial)?;
    let result = write(config, pool, &partial, &id, opts).await;
    match result {
        Ok(manifest) => {
            fs::rename(&partial, dir).with_context(|| format!("moving into {}", dir.display()))?;
            Ok(manifest)
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&partial);
            Err(e)
        }
    }
}

async fn write(
    config: &Config,
    pool: &PgPool,
    dir: &Path,
    id: &str,
    opts: &Options<'_>,
) -> anyhow::Result<Manifest> {
    let root = config.data_root();
    let mut conn = pool.acquire().await?;
    let major = pg::server_major(&mut conn).await?;
    let postgres_version: String = sqlx::query_scalar("SHOW server_version")
        .fetch_one(&mut *conn)
        .await?;

    // 1. The database, and everything read from it, in one snapshot.
    sqlx::query("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *conn)
        .await?;
    let db_part = async {
        let db_at: DateTime<Utc> = sqlx::query_scalar("SELECT now()")
            .fetch_one(&mut *conn)
            .await?;
        let core_migration: i32 =
            sqlx::query_scalar("SELECT coalesce(max(version), 0) FROM core_migrations")
                .fetch_one(&mut *conn)
                .await?;
        let install: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT value FROM settings WHERE key = 'install'")
                .fetch_optional(&mut *conn)
                .await?;
        let install_id = install
            .as_ref()
            .and_then(|v| v.get("id"))
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse().ok());
        let site_title: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT value FROM settings WHERE key = 'site.title'")
                .fetch_optional(&mut *conn)
                .await?;
        let active: Option<(Uuid, String)> =
            sqlx::query_as("SELECT id, commit_sha FROM releases WHERE status = 'active'")
                .fetch_optional(&mut *conn)
                .await?;
        let window: Vec<(String, String)> = sqlx::query_as(
            "SELECT DISTINCT ON (commit_sha) commit_sha, artifact_hash FROM (
               SELECT commit_sha, artifact_hash, activated_at FROM releases
                WHERE activated_at IS NOT NULL
                ORDER BY activated_at DESC LIMIT $1) w
             ORDER BY commit_sha",
        )
        .bind(crate::releases::window_size())
        .fetch_all(&mut *conn)
        .await?;
        let exported = data::export(&mut conn, dir, opts.exclude_data).await?;
        anyhow::Ok((
            db_at,
            exported,
            core_migration,
            install_id,
            site_title
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            active,
            window,
        ))
    }
    .await;
    // Read-only: ending it either way changes nothing.
    let _ = sqlx::query("COMMIT").execute(&mut *conn).await;
    drop(conn);
    let (db_at, exported, core_migration, install_id, site_title, active, window) = db_part?;

    // 2. The site repo: every ref, after the database (the repo only grows, so
    //    the commits the database names are in it).
    let site = if root.site().join(".git").exists() {
        let mirror = dir.join(SITE_GIT);
        Some(
            mirror_repo(&root.site(), &mirror)
                .with_context(|| format!("mirroring {}", root.site().display()))?,
        )
    } else {
        None
    };

    // 3. Blobs: uploads (originals, kept sources and form submissions'
    // files), then release artifacts.
    let blob_root = match opts.blobs {
        BlobLocation::Inline => dir.to_path_buf(),
        BlobLocation::Store => opts
            .store
            .context("a store snapshot needs the store directory")?
            .to_path_buf(),
    };
    let reuse = opts.blobs == BlobLocation::Store;
    let mut blobs = BTreeMap::new();
    let mut warnings = Vec::new();
    for sub in ["originals", "sources", "forms"] {
        let src = root.uploads().join(sub);
        for rel in walk(&src)? {
            let key = format!("uploads/{sub}/{rel}");
            let entry = copy_blob(&src.join(&rel), &blob_root.join(&key), reuse)?;
            if let Some(stem) = content_name(&rel)
                && stem != entry.sha256
            {
                warnings.push(format!(
                    "{key} doesn't match its content-addressed name (corrupt on disk?)"
                ));
            }
            blobs.insert(key, entry);
        }
    }
    let mut releases = BTreeMap::new();
    for (commit, artifact) in window {
        let src = root.releases().join(&commit);
        if !src.join(cms_release::MANIFEST_FILE).is_file() {
            warnings.push(format!(
                "release artifact {commit} is missing; it isn't in this snapshot"
            ));
            continue;
        }
        for rel in walk(&src)? {
            if rel == cms_release::SIGNATURE_FILE {
                continue; // sealed with this host's key; re-sealed on restore
            }
            let key = format!("releases/{commit}/{rel}");
            let entry = copy_blob(&src.join(&rel), &blob_root.join(&key), reuse)?;
            blobs.insert(key, entry);
        }
        releases.insert(commit, artifact);
    }

    // 4. Checksums of the snapshot's own files, then the manifest.
    let mut files = BTreeMap::new();
    for rel in walk(dir)? {
        if opts.blobs == BlobLocation::Inline && blobs.contains_key(&rel) {
            continue;
        }
        files.insert(rel.clone(), hash_file(&dir.join(&rel))?);
    }
    let manifest = Manifest {
        format: FORMAT.into(),
        id: id.to_string(),
        kind: opts.kind.into(),
        reason: opts.reason.map(str::to_string),
        created_at: Utc::now(),
        db_at: Some(db_at),
        purges: Vec::new(),
        core_version: env!("CARGO_PKG_VERSION").into(),
        core_migration,
        postgres_major: major,
        postgres_version,
        install_id,
        site_title,
        active_release: active.map(|(id, commit)| ReleasePointer { id, commit }),
        site,
        tables: exported.tables,
        sequences: exported.sequences,
        types: exported.types,
        type_hashes: exported.type_hashes,
        excluded_table_data: exported.excluded,
        files,
        blobs,
        blob_location: opts.blobs,
        releases,
        warnings,
    };
    write_file(&dir.join(MANIFEST), &serde_json::to_vec_pretty(&manifest)?)?;
    Ok(manifest)
}

/// Checks every file and blob of the snapshot at `dir` against its manifest,
/// and that the directory holds nothing else.
pub fn verify_files(dir: &Path, manifest: &Manifest) -> anyhow::Result<()> {
    let blob_root = manifest.blob_root(dir);
    for (rel, want) in &manifest.files {
        check_entry(&dir.join(rel), rel, want)?;
    }
    for (rel, want) in &manifest.blobs {
        check_entry(&blob_root.join(rel), rel, want)?;
    }
    for rel in walk(dir)? {
        let listed = rel == MANIFEST
            || manifest.files.contains_key(&rel)
            || (manifest.blob_location == BlobLocation::Inline
                && manifest.blobs.contains_key(&rel));
        if !listed {
            bail!("{rel} isn't listed in the manifest");
        }
    }
    Ok(())
}

fn check_entry(path: &Path, rel: &str, want: &FileEntry) -> anyhow::Result<()> {
    let got = hash_file(path).with_context(|| format!("{rel} is missing or unreadable"))?;
    if &got != want {
        bail!("{rel} doesn't match its checksum (corrupted or changed)");
    }
    Ok(())
}

/// Checks the site mirror: its refs are the manifest's, and every commit they
/// reach (with its tree) can be read. Returns the number of commits.
pub fn verify_site(mirror: &Path, want: &SiteRefs) -> anyhow::Result<usize> {
    let repo = Repository::open_bare(mirror).context("opening the site mirror")?;
    let got = refs_of(&repo)?;
    if got != want.refs {
        bail!("the site mirror's refs differ from the manifest's");
    }
    let mut walk = repo.revwalk()?;
    for oid in want.refs.values() {
        let obj = repo.revparse_single(oid)?;
        if let Ok(commit) = obj.peel_to_commit() {
            walk.push(commit.id())?;
        }
    }
    let mut n = 0;
    for oid in walk {
        let commit = repo.find_commit(oid?)?;
        commit.tree()?;
        n += 1;
    }
    Ok(n)
}

/// A bare mirror of `site` at `dest`: every ref, and `HEAD`.
fn mirror_repo(site: &Path, dest: &Path) -> anyhow::Result<SiteRefs> {
    let src = Repository::open(site)?;
    let head = src
        .find_reference("HEAD")
        .ok()
        .and_then(|r| r.symbolic_target().ok().flatten().map(str::to_string));
    let bare = Repository::init_bare(dest)?;
    fetch_all(&bare, site)?;
    if let Some(h) = &head
        && bare.find_reference(h).is_ok()
    {
        bare.set_head(h)?;
    }
    Ok(SiteRefs {
        head,
        refs: refs_of(&bare)?,
    })
}

fn fetch_all(into: &Repository, from: &Path) -> anyhow::Result<()> {
    let url = from.to_str().context("a non-UTF-8 repository path")?;
    let mut remote = into.remote_anonymous(url)?;
    remote
        .fetch(&["+refs/*:refs/*"], None, None)
        .context("git fetch")?;
    Ok(())
}

fn refs_of(repo: &Repository) -> anyhow::Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for r in repo.references()? {
        let r = r?;
        if let (Ok(name), Some(oid)) = (r.name(), r.target()) {
            out.insert(name.to_string(), oid.to_string());
        }
    }
    Ok(out)
}

/// Recreates the site repo at `site` (absent or empty) from a mirror: the same
/// refs, `HEAD`, and a checked-out working tree.
pub fn restore_site(mirror: &Path, site: &Path, want: &SiteRefs) -> anyhow::Result<()> {
    let head = want
        .head
        .clone()
        .unwrap_or_else(|| "refs/heads/main".into());
    let mut opts = RepositoryInitOptions::new();
    opts.initial_head(head.strip_prefix("refs/heads/").unwrap_or("main"));
    let repo = Repository::init_opts(site, &opts).context("git init")?;
    fetch_all(&repo, mirror)?;
    if refs_of(&repo)? != want.refs {
        bail!("the restored site repo's refs differ from the snapshot's");
    }
    if repo.find_reference(&head).is_ok() {
        repo.set_head(&head)?;
        repo.checkout_head(Some(CheckoutBuilder::new().force()))?;
    }
    Ok(())
}

/// Copies a blob, hashing what it writes (temp file, fsync, rename). With
/// `reuse`, an existing destination is kept: store paths are content-addressed
/// (uploads) or immutable (release artifacts).
fn copy_blob(src: &Path, dest: &Path, reuse: bool) -> anyhow::Result<FileEntry> {
    if reuse && dest.is_file() {
        let bytes = fs::metadata(dest)?.len();
        let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("");
        return match content_name(name) {
            // Verified when it was copied; `backup verify` re-hashes it.
            Some(sha) if bytes == fs::metadata(src)?.len() => Ok(FileEntry { sha256: sha, bytes }),
            _ => hash_file(dest),
        };
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dest.with_file_name(format!(".{}.tmp", Uuid::now_v7().simple()));
    let result = (|| {
        let mut input = File::open(src).with_context(|| format!("reading {}", src.display()))?;
        let mut out = private_file(&tmp)?;
        let entry = copy_hashing(&mut input, &mut out)?;
        out.sync_all()?;
        fs::rename(&tmp, dest)?;
        anyhow::Ok(entry)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Copies `input` to `out`, returning the SHA-256 and length of what passed.
pub fn copy_hashing(input: &mut impl Read, out: &mut impl Write) -> io::Result<FileEntry> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut bytes = 0u64;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        bytes += n as u64;
    }
    Ok(FileEntry {
        sha256: hex::encode(hasher.finalize()),
        bytes,
    })
}

pub fn hash_file(path: &Path) -> anyhow::Result<FileEntry> {
    let mut f = File::open(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(copy_hashing(&mut f, &mut io::sink())?)
}

/// A relative path of plain segments (no `..`, `.`, empty, absolute or
/// Windows-prefixed parts, no backslashes or NULs).
pub fn safe_rel(rel: &str) -> bool {
    use std::path::Component;
    !rel.is_empty()
        && !rel.contains(['\\', '\0'])
        && rel
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn is_commit(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The SHA-256 a content-addressed file name (`<sha256>.<ext>`) claims.
fn content_name(rel: &str) -> Option<String> {
    let name = rel.rsplit('/').next()?;
    let stem = name.split('.').next()?;
    (stem.len() == 64 && stem.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| stem.to_ascii_lowercase())
}

/// Regular files under `dir`, as sorted `/`-separated relative paths. Dot
/// files at the top level (markers, temp files) are skipped; symlinks refuse.
pub fn walk(dir: &Path) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::new();
    if dir.is_dir() {
        walk_into(dir, "", &mut out)?;
    }
    out.sort();
    Ok(out)
}

fn walk_into(dir: &Path, prefix: &str, out: &mut Vec<String>) -> anyhow::Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().context("a non-UTF-8 file name")?;
        if prefix.is_empty() && name.starts_with('.') && name != ".git" {
            continue;
        }
        let rel = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}/{name}")
        };
        let ty = entry.file_type()?;
        if ty.is_symlink() {
            bail!("{} is a symbolic link", entry.path().display());
        } else if ty.is_dir() {
            walk_into(&entry.path(), &rel, out)?;
        } else if ty.is_file() {
            out.push(rel);
        }
    }
    Ok(())
}

pub fn create_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn private_file(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

pub fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = private_file(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// Paths of every blob the manifests in `snapshots` reference.
pub fn referenced_blobs<'a>(snapshots: impl IntoIterator<Item = &'a Manifest>) -> BTreeSet<String> {
    snapshots
        .into_iter()
        .filter(|m| m.blob_location == BlobLocation::Store)
        .flat_map(|m| m.blobs.keys().cloned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Manifest {
        serde_json::from_value(serde_json::json!({
            "format": FORMAT, "id": "x", "kind": "export", "created_at": "2026-10-16T00:00:00Z",
            "core_version": "0", "core_migration": 1, "postgres_major": 17, "postgres_version": "",
            "sequences": {}, "types": [],
            "install_id": null, "site_title": "", "active_release": null, "site": null,
            "tables": {}, "excluded_table_data": [], "files": {}, "blobs": {},
            "blob_location": "inline", "releases": {}
        }))
        .unwrap()
    }

    #[test]
    fn hostile_manifests_are_refused() {
        let entry = FileEntry {
            sha256: "0".repeat(64),
            bytes: 0,
        };
        let commit = "a".repeat(40);
        let mut ok = manifest();
        ok.files.insert("db/users.copy".into(), entry.clone());
        ok.tables.insert(
            "users".into(),
            TableData {
                columns: vec!["id".into()],
                rows: 1,
            },
        );
        ok.files.insert("site.git/HEAD".into(), entry.clone());
        ok.releases.insert(commit.clone(), "h".into());
        ok.blobs
            .insert(format!("releases/{commit}/manifest.json"), entry.clone());
        ok.blobs
            .insert("uploads/originals/ab/x.png".into(), entry.clone());
        // A form submission's file (E16c-06).
        ok.blobs.insert(
            "uploads/forms/01a17858-0167-766f-8285-e855641b6776/proof".into(),
            entry.clone(),
        );
        ok.validate().unwrap();

        for blob in [
            "uploads/originals/../../x",
            "uploads/originals/./x",
            "uploads/originals//x",
            "/etc/passwd",
            "uploads/other/x",
            "releases/../../x/y",
            "releases/bbbb/x",
            "uploads/originals/a\\..\\..\\x",
            "uploads/forms/../../x",
        ] {
            let mut m = ok.clone();
            m.blobs.insert(blob.into(), entry.clone());
            assert!(m.validate().is_err(), "{blob}");
        }
        for file in [
            "../db.dump",
            "db/other.copy",
            "secrets/release.key",
            "site.git/../../x",
        ] {
            let mut m = ok.clone();
            m.files.insert(file.into(), entry.clone());
            assert!(m.validate().is_err(), "{file}");
        }
        for commit in ["abc", "../../etc", &"A".repeat(40), &"a".repeat(64)] {
            let mut m = ok.clone();
            m.releases.insert(commit.to_string(), "h".into());
            assert!(m.validate().is_err(), "{commit}");
        }
        let mut m = ok.clone();
        m.id = "../x".into();
        assert!(m.validate().is_err());
        for (table, col) in [
            ("users; drop", "id"),
            ("users", "id\"); drop"),
            ("Users", "id"),
        ] {
            let mut m = ok.clone();
            m.tables.clear();
            m.files.remove("db/users.copy");
            m.files.insert(format!("db/{table}.copy"), entry.clone());
            m.tables.insert(
                table.into(),
                TableData {
                    columns: vec![col.into()],
                    rows: 0,
                },
            );
            assert!(m.validate().is_err(), "{table} {col}");
        }
        let mut m = ok.clone();
        m.files.remove("db/users.copy");
        assert!(m.validate().is_err(), "a table without its file");
    }

    #[test]
    fn content_names() {
        let sha = "a".repeat(64);
        assert_eq!(content_name(&format!("ab/{sha}.png")), Some(sha.clone()));
        assert_eq!(content_name("ab/notahash.png"), None);
        assert_eq!(content_name("modules/x/x.wasm"), None);
    }

    #[test]
    fn walks_files_and_skips_top_level_dot_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a/b")).unwrap();
        fs::write(dir.path().join("a/b/c.txt"), "x").unwrap();
        fs::write(dir.path().join(".install_id"), "x").unwrap();
        fs::write(dir.path().join("z"), "x").unwrap();
        assert_eq!(walk(dir.path()).unwrap(), vec!["a/b/c.txt", "z"]);
        assert!(walk(&dir.path().join("missing")).unwrap().is_empty());
    }

    #[test]
    fn copies_blobs_with_their_hash_and_reuses_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.bin");
        fs::write(&src, b"hello").unwrap();
        let dest = dir.path().join("store/x/blob");
        let a = copy_blob(&src, &dest, true).unwrap();
        assert_eq!(a, hash_file(&dest).unwrap());
        assert_eq!(a.bytes, 5);
        // Reused, not rewritten.
        let b = copy_blob(&src, &dest, true).unwrap();
        assert_eq!(a, b);
    }
}
