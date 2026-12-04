//! `cms import` (an export bundle) and `cms backup restore` (a backup
//! snapshot) into an **empty** data root and database (E09c-02, persistence
//! §7.3–7.4).
//!
//! Order: refuse unless every store is empty (the E09d-03 interlock), check
//! the snapshot against its manifest, build the schema with our own code and
//! load the snapshot's rows into it ([`super::data`]: no SQL from the snapshot
//! runs), place uploads,
//! recreate the site repo with every ref, re-seal the release artifacts with
//! this host's key (after checking each against the hash the restored
//! database recorded when it was approved), record the install ID in every
//! store, run this core's migrations, then re-apply any module purge made
//! after the snapshot was taken ([`super::purges::replay`]). Afterwards `cms serve` loads the
//! active release from the restored pointer.

use std::fs;
use std::path::Path;

use anyhow::{Context, bail};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::pg;
use super::snapshot::{self, Manifest};
use crate::config::Config;
use crate::data_root::DataRoot;
use crate::types::TypeRegistry;
use crate::{db, install, secrets};

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Keep the snapshot's install ID (a backup restore, or moving the same
    /// site to a new host). Otherwise the restored site gets a new ID.
    pub same_site: bool,
}

#[derive(Debug)]
pub struct Report {
    pub install_id: Uuid,
    pub manifest: Manifest,
    /// Release artifacts re-sealed with this host's key.
    pub releases: Vec<String>,
    pub rows: i64,
    pub uploads: usize,
    /// Modules whose purge (from `data/backups/purges.jsonl`) was re-applied
    /// because the snapshot predates it.
    pub purges_replayed: Vec<String>,
}

/// Restores `source`: an export bundle (`.zip`) or a snapshot directory.
pub async fn restore(
    config: &Config,
    types: &TypeRegistry,
    source: &Path,
    opts: &Options,
) -> anyhow::Result<Report> {
    let root = config.data_root();
    root.ensure_layout(config.require_mount)?;
    let pool = db::connect(&config.database_url).await?;
    refuse_unless_empty(&pool, &root).await?;

    // Unpack (bundles) or check in place (snapshot directories).
    let (dir, staging, manifest) = if source.is_file() {
        let staging = root
            .root()
            .join("imports")
            .join(format!("restore-{}", Uuid::now_v7().simple()));
        let dir = staging.join("snapshot");
        snapshot::create_private_dir(&staging)?;
        match super::bundle::extract(source, &dir) {
            Ok(m) => (dir, Some(staging), m),
            Err(e) => {
                let _ = fs::remove_dir_all(&staging);
                return Err(e);
            }
        }
    } else if source.join(snapshot::MANIFEST).is_file() {
        let manifest = Manifest::read(source)?;
        snapshot::verify_files(source, &manifest)
            .context("the snapshot doesn't match its manifest")?;
        (source.to_path_buf(), None, manifest)
    } else {
        bail!(
            "{} is neither an export bundle nor a backup snapshot",
            source.display()
        );
    };
    let result = restore_from(
        types,
        &pool,
        &root,
        &dir,
        &manifest,
        opts,
        staging.is_some(),
    )
    .await;
    if result.is_err() {
        // Everything was empty before: put it back that way, so a retry
        // isn't refused by a half-restored root.
        undo(&pool, &root).await;
    }
    if let Some(s) = staging {
        let _ = fs::remove_dir_all(s);
    }
    pool.close().await;
    result
}

#[allow(clippy::too_many_arguments)]
async fn restore_from(
    types: &TypeRegistry,
    pool: &PgPool,
    root: &DataRoot,
    dir: &Path,
    manifest: &Manifest,
    opts: &Options,
    may_move: bool,
) -> anyhow::Result<Report> {
    manifest.validate()?;
    if manifest.core_migration > db::latest_core_migration() {
        bail!(
            "the snapshot comes from a newer core ({}, migration {}); upgrade this cms first",
            manifest.core_version,
            manifest.core_migration
        );
    }

    // 1. The database: our schema, the snapshot's rows (no SQL from it runs).
    let mut conn = pool.acquire().await?;
    if !pg::tables(&mut conn).await?.is_empty() {
        pg::reset_public_schema(pool).await?;
    }
    drop(conn);
    super::data::load(pool, dir, manifest).await?;
    let mut conn = pool.acquire().await?;
    let counts = pg::counts(&mut conn).await?;
    drop(conn);
    // Jobs a stopped worker held are free again; mail whose delivery log
    // wasn't exported is dropped rather than sent from here.
    sqlx::query(
        "UPDATE jobs SET status = 'queued', locked_until = NULL, locked_by = NULL
          WHERE status = 'running'",
    )
    .execute(pool)
    .await?;
    if manifest.excluded_table_data.iter().any(|t| t == "emails") {
        sqlx::query("DELETE FROM jobs WHERE name = $1 AND status = 'queued'")
            .bind(crate::jobs::SEND_EMAIL)
            .execute(pool)
            .await?;
    }

    // 2. Uploads and release artifacts.
    let blob_root = manifest.blob_root(dir);
    let mut uploads = 0;
    for rel in manifest.blobs.keys() {
        // Manifest::validate already refused anything else; checked again
        // right where the path is joined onto the data root.
        if !snapshot::safe_rel(rel) {
            bail!("unexpected blob {rel}");
        }
        let dest = root.root().join(rel);
        place(&blob_root.join(rel), &dest, may_move)?;
        if rel.starts_with("uploads/") {
            uploads += 1;
        }
    }
    let key = secrets::release_key(root)?;
    let mut releases = Vec::new();
    for (commit, artifact) in &manifest.releases {
        let release_dir = root.releases().join(commit);
        let recorded: Vec<String> =
            sqlx::query_scalar("SELECT DISTINCT artifact_hash FROM releases WHERE commit_sha = $1")
                .bind(commit)
                .fetch_all(pool)
                .await?;
        let unsigned = cms_release::verify_unsigned(&release_dir)
            .with_context(|| format!("release artifact {commit}"))?;
        // Only an artifact the restored database approved gets this host's
        // signature: a file changed in the bundle can't become deployable.
        if unsigned.artifact_hash() != *artifact || !recorded.contains(artifact) {
            bail!("release artifact {commit} isn't the one its release approved");
        }
        cms_release::seal(&release_dir, &key)
            .with_context(|| format!("sealing release {commit}"))?;
        releases.push(commit.clone());
    }

    // 3. The site repo.
    if let Some(refs) = &manifest.site {
        snapshot::restore_site(&dir.join(snapshot::SITE_GIT), &root.site(), refs)?;
    }

    // 4. One install ID in every store, then this core's migrations.
    let install_id = match (opts.same_site, manifest.install_id) {
        (true, Some(id)) => id,
        _ => Uuid::now_v7(),
    };
    install::record_restored(pool, root, install_id, manifest.site.is_some()).await?;
    db::migrate(pool, types).await?;
    // Purges made after this snapshot was taken stay made.
    let purges_replayed = super::purges::replay(pool, root, manifest).await?;
    crate::audit::record(
        pool,
        None,
        "ops.restored",
        Some(&manifest.id),
        json!({
            "kind": manifest.kind,
            "from_install": manifest.install_id,
            "install": install_id,
            "core_version": manifest.core_version,
        }),
    )
    .await?;

    for (path, owner) in [
        (root.uploads(), super::CMS_OWNER),
        (root.releases(), super::CMS_OWNER),
        (root.site(), super::SITE_OWNER),
    ] {
        if path.exists() {
            super::fix_ownership(&path, owner)?;
        }
    }
    Ok(Report {
        install_id,
        manifest: manifest.clone(),
        releases,
        rows: counts.values().sum(),
        uploads,
        purges_replayed,
    })
}

/// Moves (staged bundle files) or copies (a backup, which must stay intact).
fn place(src: &Path, dest: &Path, may_move: bool) -> anyhow::Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    if dest.exists() {
        bail!("{} already exists", dest.display());
    }
    if may_move && fs::rename(src, dest).is_ok() {
        return Ok(());
    }
    fs::copy(src, dest)
        .with_context(|| format!("copying {} to {}", src.display(), dest.display()))?;
    Ok(())
}

/// Refuses unless the database, uploads, site repo and releases are all empty
/// (a fresh `cms` start may have migrated the database and marked uploads:
/// that still counts as empty).
pub async fn refuse_unless_empty(pool: &PgPool, root: &DataRoot) -> anyhow::Result<()> {
    let mut problems = Vec::new();
    let mut conn = pool.acquire().await?;
    let populated = pg::populated_tables(&mut conn).await?;
    if !populated.is_empty() {
        problems.push(format!(
            "the database holds data (tables {})",
            populated.join(", ")
        ));
    }
    for sub in ["originals", "sources", "forms"] {
        if !snapshot::walk(&root.uploads().join(sub))?.is_empty() {
            problems.push(format!("uploads/{sub} holds files"));
        }
    }
    let site = root.site();
    if !crate::site_repo::is_blank(&site)? {
        problems.push("the site directory isn't empty".into());
    }
    if let Ok(entries) = fs::read_dir(root.releases()) {
        for e in entries.flatten() {
            if e.path().join(cms_release::MANIFEST_FILE).is_file() {
                problems.push(format!(
                    "releases/{} exists",
                    e.file_name().to_string_lossy()
                ));
                break;
            }
        }
    }
    if problems.is_empty() {
        return Ok(());
    }
    bail!(
        "refusing to restore into a data root that isn't empty: {}. Restores and imports go \
         into a new, empty data root and database (docs/ops/persistence.md §7.3); nothing was changed.",
        problems.join("; ")
    )
}

async fn undo(pool: &PgPool, root: &DataRoot) {
    if let Err(e) = pg::reset_public_schema(pool).await {
        tracing::warn!(error = %e, "couldn't empty the database after a failed restore");
    }
    for dir in [
        root.uploads().join("originals"),
        root.uploads().join("sources"),
        root.uploads().join("forms"),
    ] {
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
    }
    let _ = fs::remove_file(root.uploads().join(".install_id"));
    if let Ok(entries) = fs::read_dir(root.site()) {
        for e in entries.flatten() {
            let p = e.path();
            let _ = if p.is_dir() {
                fs::remove_dir_all(&p)
            } else {
                fs::remove_file(&p)
            };
        }
    }
    if let Ok(entries) = fs::read_dir(root.releases()) {
        for e in entries.flatten() {
            if e.path().join(cms_release::MANIFEST_FILE).is_file() {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }
}
