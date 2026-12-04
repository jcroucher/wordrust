//! `cms export` bundles (E09c-01): one zip holding an inline snapshot
//! ([`super::snapshot`]): the database dump, a mirror of the site repo, upload
//! originals (and kept sources), the release artifacts in the rollback window,
//! and the manifest with every file's SHA-256.
//!
//! Entries are stored, not compressed: the dump is already compressed, and so
//! are git packs and most media. What's left out, and why, is in
//! `docs/ops/backups.md` §6: credentials ([`super::snapshot::EXPORT_EXCLUDED`])
//! and everything in `data/secrets/`.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use sqlx::PgPool;
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::snapshot::{self, BlobLocation, Manifest};
use crate::config::Config;

/// Writes an export bundle to `out` (default: `data/backups/exports/<id>.zip`).
/// The file appears complete or not at all.
pub async fn export(
    config: &Config,
    pool: &PgPool,
    out: Option<&Path>,
) -> anyhow::Result<(PathBuf, Manifest)> {
    let root = config.data_root();
    let id = format!("{}-export", chrono::Utc::now().format("%Y%m%dT%H%M%SZ"));
    let out = match out {
        Some(p) => p.to_path_buf(),
        None => {
            let dir = root.backups().join("exports");
            snapshot::create_private_dir(&dir)?;
            dir.join(format!("{id}.zip"))
        }
    };
    if out.exists() {
        bail!("{} already exists", out.display());
    }
    // Staged inside the data root (the only writable place in a container).
    let staging_parent = root
        .backups()
        .join(format!(".export-{}", Uuid::now_v7().simple()));
    snapshot::create_private_dir(&staging_parent)?;
    let staging = staging_parent.join(&id);
    let result = async {
        let manifest = snapshot::create(
            config,
            pool,
            &staging,
            &snapshot::Options {
                kind: "export",
                reason: None,
                exclude_data: snapshot::EXPORT_EXCLUDED,
                blobs: BlobLocation::Inline,
                store: None,
            },
        )
        .await?;
        let partial = out.with_file_name(format!(
            ".{}.partial",
            out.file_name().and_then(|n| n.to_str()).unwrap_or("export")
        ));
        let zipped = zip_dir(&staging, &partial);
        if let Err(e) = zipped {
            let _ = fs::remove_file(&partial);
            return Err(e);
        }
        fs::rename(&partial, &out).with_context(|| format!("writing {}", out.display()))?;
        super::fix_ownership(&out, super::CMS_OWNER)?;
        anyhow::Ok(manifest)
    }
    .await;
    let _ = fs::remove_dir_all(&staging_parent);
    Ok((out, result?))
}

pub(super) fn zip_dir(dir: &Path, out: &Path) -> anyhow::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options
        .open(out)
        .with_context(|| format!("creating {}", out.display()))?;
    let mut zip = ZipWriter::new(BufWriter::new(file));
    // The manifest first, so a reader can check entries as they stream past.
    let mut names = vec![snapshot::MANIFEST.to_string()];
    names.extend(
        snapshot::walk(dir)?
            .into_iter()
            .filter(|n| n != snapshot::MANIFEST),
    );
    for name in names {
        let path = dir.join(&name);
        let len = fs::metadata(&path)?.len();
        let opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .unix_permissions(0o600)
            .large_file(len >= u64::from(u32::MAX));
        zip.start_file(name.as_str(), opts)?;
        io::copy(&mut File::open(&path)?, &mut zip)?;
    }
    let mut inner = zip.finish()?;
    inner.flush()?;
    inner.get_ref().sync_all()?;
    Ok(())
}

/// Unpacks a bundle into `dest` (created, must not exist), checking every
/// entry against the manifest as it's written: a path that escapes `dest`, a
/// symlink, an unlisted file, a wrong checksum or a missing file all fail.
pub fn extract(bundle: &Path, dest: &Path) -> anyhow::Result<Manifest> {
    let file = File::open(bundle).with_context(|| format!("opening {}", bundle.display()))?;
    let mut zip = ZipArchive::new(file).context("the bundle isn't a valid zip")?;
    let manifest: Manifest = {
        let entry = zip
            .by_name(snapshot::MANIFEST)
            .context("the bundle has no manifest.json")?;
        let m: Manifest =
            serde_json::from_reader(entry).context("the bundle's manifest.json is invalid")?;
        if m.format != snapshot::FORMAT {
            bail!(
                "the bundle has format {:?}; this cms reads {}",
                m.format,
                snapshot::FORMAT
            );
        }
        m.validate()?;
        if m.blob_location != BlobLocation::Inline {
            bail!("the bundle doesn't carry its uploads");
        }
        m
    };
    if dest.exists() {
        bail!("{} already exists", dest.display());
    }
    snapshot::create_private_dir(dest)?;
    let mut seen = std::collections::BTreeSet::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        if entry.is_symlink() {
            bail!("the bundle holds a symbolic link ({:?})", entry.name());
        }
        let Some(rel) = entry.enclosed_name() else {
            bail!("the bundle holds an unsafe path ({:?})", entry.name());
        };
        let rel = rel
            .to_str()
            .context("a non-UTF-8 path in the bundle")?
            .replace('\\', "/");
        if !seen.insert(rel.clone()) {
            bail!("the bundle lists {rel} twice");
        }
        let path = dest.join(&rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options.open(&path)?
        };
        let got = snapshot::copy_hashing(&mut entry, &mut out)?;
        if rel == snapshot::MANIFEST {
            continue;
        }
        let want = manifest
            .files
            .get(&rel)
            .or_else(|| manifest.blobs.get(&rel))
            .with_context(|| format!("{rel} isn't listed in the manifest"))?;
        if &got != want {
            bail!("{rel} doesn't match its checksum (the bundle is corrupt)");
        }
    }
    for rel in manifest.files.keys().chain(manifest.blobs.keys()) {
        if !seen.contains(rel) {
            bail!("{rel} is listed in the manifest but missing from the bundle");
        }
    }
    Ok(manifest)
}
