//! `cms reset` (E09d-08): start the site over, with two safeguards. The
//! operator must type the site's name, and a final backup is taken first; if
//! it fails, nothing is touched. The backups directory (with that backup) and
//! the host keys in `data/secrets/` are kept, so the reset can be undone with
//! `cms backup restore`. Only deleting `./data/` destroys data for good.
//!
//! What is reset: the database (every table, dropped), uploads (originals,
//! kept sources, variants), the site repo (with its worktrees), release
//! artifacts and the `.cwasm` cache. The next `cms` start is a fresh install
//! with a new install ID.

use std::fs;
use std::path::PathBuf;

use anyhow::bail;
use sqlx::PgPool;

use super::{backup, pg};
use crate::config::Config;

#[derive(Debug)]
pub struct Report {
    /// The final backup, to restore from.
    pub backup: PathBuf,
}

/// The name `cms reset` asks for: the site title.
pub async fn site_name(pool: &PgPool) -> sqlx::Result<String> {
    crate::settings::get_str(pool, "site.title", "").await
}

pub async fn reset(config: &Config, pool: &PgPool, typed_name: &str) -> anyhow::Result<Report> {
    let name = site_name(pool).await?;
    if typed_name.trim() != name.trim() || name.trim().is_empty() {
        bail!("the name you typed isn't the site's name ({name:?}); nothing was changed");
    }
    let created = backup::create(config, pool, "reset", Some("before cms reset"))
        .await
        .map_err(|e| e.context("the final backup failed, so nothing was reset"))?;
    pg::reset_public_schema(pool).await?;
    let root = config.data_root();
    for dir in [
        root.uploads().join("originals"),
        root.uploads().join("sources"),
        root.uploads().join("variants"),
        root.uploads().join("forms"),
        root.releases(),
        root.cwasm_cache(),
    ] {
        empty_dir(&dir)?;
    }
    let _ = fs::remove_file(root.uploads().join(".install_id"));
    // The site directory itself may be a mount point: empty it, keep it.
    empty_dir(&root.site())?;
    tracing::warn!(backup = %created.dir.display(), "site reset");
    Ok(Report {
        backup: created.dir,
    })
}

fn empty_dir(dir: &std::path::Path) -> std::io::Result<()> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(());
    };
    for e in entries {
        let p = e?.path();
        if fs::symlink_metadata(&p)?.is_dir() {
            fs::remove_dir_all(&p)?;
        } else {
            fs::remove_file(&p)?;
        }
    }
    Ok(())
}
