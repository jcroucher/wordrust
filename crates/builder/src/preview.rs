//! Previews of a change request (E11-05, E11-06).
//!
//! - [`provision`] creates the change request's schema in the preview database,
//!   applies the core tables and the change request's object types, and seeds
//!   synthetic rows generated from the schemas. Production rows are copied
//!   only when the masked subset is on, with every `pii` field replaced
//!   ([`crate::masked`], E11-10).
//! - [`write_bundle`] writes the candidate build (modules with their `.wasm`,
//!   schemas, theme) to `data/releases/previews/<cr>/`, which `cms` serves at
//!   `/preview/<cr>/` (see `cms_core::preview`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context;
use chrono::Utc;
use cms_core::types::TypeRegistry;
use cms_core::{AppState, Config};
use serde::Serialize;
use uuid::Uuid;

use crate::checks::ChecksReport;
use crate::db;

/// Synthetic rows seeded per object type.
pub const SEED_ROWS: usize = 20;

#[derive(Debug, Clone, Serialize)]
pub struct ProvisionReport {
    pub schema: String,
    /// Rows seeded per type.
    pub rows: BTreeMap<String, usize>,
    /// Types that couldn't be seeded, with the reason.
    pub skipped: BTreeMap<String, String>,
    /// The masked production subset, when it's on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub masked: Option<crate::masked::MaskedReport>,
}

/// (Re)creates the preview schema for `change_request` and seeds it, then
/// adds `masked` rows: production (with `main`'s types) and how many per type.
pub async fn provision(
    database_url: &str,
    change_request: &str,
    types: TypeRegistry,
    masked: Option<(&AppState, i64)>,
) -> anyhow::Result<ProvisionReport> {
    let schema = cms_core::preview::schema_name(change_request);
    let admin = db::admin_pool(database_url).await?;
    db::recreate_schema(&admin, &schema).await?;
    admin.close().await;
    let pool = db::schema_pool(database_url, &schema).await?;
    cms_core::db::migrate(&pool, &types)
        .await
        .context("applying the change request's schemas to the preview")?;
    let config = Config {
        base_url: "http://preview.invalid".into(),
        ..Config::default()
    };
    let state = AppState::new(config, pool.clone(), types);
    // Seeding never emails anyone (E09b-05).
    state.force_email_capture();
    let (mut report, author) = seed(&state, &schema).await?;
    if let Some((source, rows)) = masked {
        report.masked = Some(crate::masked::copy(source, &state, author, rows).await?);
    }
    pool.close().await;
    Ok(report)
}

/// Drops the preview schema of `change_request`.
pub async fn teardown(database_url: &str, change_request: &str) -> anyhow::Result<()> {
    let admin = db::admin_pool(database_url).await?;
    db::drop_schema(&admin, &cms_core::preview::schema_name(change_request)).await
}

async fn seed(state: &AppState, schema: &str) -> anyhow::Result<(ProvisionReport, Uuid)> {
    let seeded = cms_core::synthetic::seed(state, SEED_ROWS).await?;
    Ok((
        ProvisionReport {
            schema: schema.to_string(),
            rows: seeded.rows,
            skipped: seeded.skipped,
            masked: None,
        },
        seeded.author,
    ))
}

/// What `cms` needs to open a preview, written next to the bundle.
#[derive(Debug, Clone, Serialize)]
pub struct PreviewInfo {
    pub build_id: String,
    pub change_request: String,
    pub sha: String,
    pub schema: String,
    pub created_at: chrono::DateTime<Utc>,
}

/// Writes the candidate build of `change_request` (at the commit `checks` ran
/// on) to `<releases>/previews/<cr>/`, replacing any earlier build.
pub fn write_bundle(
    releases: &Path,
    change_request: &str,
    worktree: &Path,
    checks: &ChecksReport,
) -> anyhow::Result<PathBuf> {
    if !checks.ok {
        anyhow::bail!(
            "the checks for {} aren't green; fix them before previewing",
            checks.sha
        );
    }
    let final_dir = cms_core::preview::bundle_dir(releases, change_request);
    let parent = final_dir
        .parent()
        .context("the preview directory has no parent")?
        .to_path_buf();
    std::fs::create_dir_all(&parent)?;
    let tmp = parent.join(format!(".{change_request}.{}", Uuid::now_v7().simple()));
    let result = (|| -> anyhow::Result<()> {
        std::fs::create_dir_all(tmp.join("modules"))?;
        for m in &checks.modules {
            let artifact = checks
                .artifacts
                .iter()
                .find(|a| a.module == m.id)
                .with_context(|| format!("module {} has no build", m.id))?;
            let src = worktree.join("modules").join(&m.dir);
            let dst = tmp.join("modules").join(&m.id);
            std::fs::create_dir_all(&dst)?;
            let manifest = src.join("module.toml");
            refuse_symlinks(worktree, &manifest)?;
            std::fs::copy(&manifest, dst.join("module.toml"))?;
            copy_dir(worktree, &src.join("schemas"), &dst.join("schemas"))?;
            let wasm = crate::checks::verified_bytes(artifact)?;
            std::fs::write(dst.join(format!("{}.wasm", m.id)), wasm)?;
        }
        copy_dir(worktree, &worktree.join("schemas"), &tmp.join("schemas"))?;
        let theme = active_theme(worktree);
        copy_dir(
            worktree,
            &worktree.join("themes").join(&theme),
            &tmp.join("theme"),
        )?;
        let info = PreviewInfo {
            build_id: Uuid::now_v7().to_string(),
            change_request: change_request.to_string(),
            sha: checks.sha.clone(),
            schema: cms_core::preview::schema_name(change_request),
            created_at: Utc::now(),
        };
        std::fs::write(tmp.join("preview.json"), serde_json::to_vec_pretty(&info)?)?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    if final_dir.exists() {
        std::fs::remove_dir_all(&final_dir)?;
    }
    std::fs::rename(&tmp, &final_dir)?;
    Ok(final_dir)
}

/// Removes the preview build of `change_request`.
pub fn remove_bundle(releases: &Path, change_request: &str) -> std::io::Result<()> {
    let dir = cms_core::preview::bundle_dir(releases, change_request);
    match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// `[theme] active` in `site.toml`, or `default`.
pub fn active_theme(site: &Path) -> String {
    std::fs::read_to_string(site.join("site.toml"))
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
        .and_then(|t| t.get("theme")?.get("active")?.as_str().map(str::to_string))
        .filter(|t| cms_core::preview::valid_change_request_id(t))
        .unwrap_or_else(|| "default".into())
}

/// Refuses `path` if it or any directory between `root` and it is a symlink, so
/// a committed link can't pull files from outside the worktree into a preview.
/// A missing component is fine (the caller handles a missing source).
pub(crate) fn refuse_symlinks(root: &Path, path: &Path) -> std::io::Result<()> {
    let rel = path.strip_prefix(root).map_err(std::io::Error::other)?;
    let mut at = root.to_path_buf();
    for part in rel.components() {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(std::io::Error::other(format!(
                    "{} is a symlink; previews only copy plain files",
                    at.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Copies plain files and directories under `from` (inside `root`); symlinks
/// inside are skipped and a symlinked `from` is refused. A missing source is
/// not an error.
fn copy_dir(root: &Path, from: &Path, to: &Path) -> std::io::Result<()> {
    refuse_symlinks(root, from)?;
    if !from.is_dir() {
        return Ok(());
    }
    for entry in walkdir::WalkDir::new(from)
        .follow_links(false)
        .follow_root_links(false)
    {
        let entry = entry.map_err(std::io::Error::other)?;
        let rel = entry
            .path()
            .strip_prefix(from)
            .map_err(std::io::Error::other)?;
        let dst = to.join(rel);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&dst)?;
        } else if entry.file_type().is_file() {
            std::fs::copy(entry.path(), &dst)?;
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod symlink_tests {
    use super::{copy_dir, refuse_symlinks};
    use std::os::unix::fs::symlink;

    #[test]
    fn symlinked_sources_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("wt");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(root.join("themes")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret"), "x").unwrap();
        // A symlinked theme directory, and a symlinked parent of a module.
        symlink(&outside, root.join("themes/default")).unwrap();
        symlink(&outside, root.join("modules")).unwrap();
        let out = tmp.path().join("out");
        assert!(copy_dir(&root, &root.join("themes/default"), &out).is_err());
        assert!(!out.exists());
        assert!(refuse_symlinks(&root, &root.join("modules/events/module.toml")).is_err());
        // Missing paths and plain files are fine.
        assert!(refuse_symlinks(&root, &root.join("schemas/x.toml")).is_ok());
        std::fs::write(root.join("site.toml"), "").unwrap();
        assert!(refuse_symlinks(&root, &root.join("site.toml")).is_ok());
    }
}
