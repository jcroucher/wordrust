//! Whole-install operations (`docs/ops/backups.md`, `docs/ops/persistence.md`):
//!
//! - [`snapshot`]: the consistent copy everything else is built on.
//! - [`backup`]: backups, retention, nightly job, off-host copy, verify (E09d-06, E10-11).
//! - [`bundle`]: `cms export` bundles (E09c-01).
//! - [`restore`]: `cms import` and `cms backup restore` into an empty data root (E09c-02).
//! - [`purges`]: module purges applied to backups and on restore (E08-06).
//! - [`reset`]: `cms reset` with its safeguards (E09d-08).
//! - [`pg_upgrade`]: `cms upgrade --postgres` (E09d-07).
//! - [`data`]: the database part of a snapshot: rows only, loaded into a
//!   schema our own code builds.
//! - [`pg`]: SQL helpers (tables, counts, checksums).
//!
//! All of them are operator commands (the CLI); the agent and MCP can reach
//! none of them.

pub mod backup;
pub mod bundle;
pub mod clone;
pub mod data;
pub mod pg;
pub mod pg_upgrade;
pub mod purges;
pub mod reset;
pub mod restore;
pub mod snapshot;

use std::path::Path;

/// The image's fixed IDs (`deploy/Dockerfile`): `cms` owns uploads, releases
/// and backups; the builder owns the site repo, sharing the `cms` group.
pub const CMS_OWNER: (u32, u32) = (10001, 10001);
pub const SITE_OWNER: (u32, u32) = (10002, 10001);

/// When running as root (the `ops` compose service), hands `path` (recursively)
/// to the services' fixed IDs, so the services can use what an import or a
/// backup wrote. A no-op for any other user. Symlinks are never followed: a
/// link is re-owned itself (`lchown`), and a linked directory isn't entered.
pub fn fix_ownership(path: &Path, owner: (u32, u32)) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions and can't fail.
        let euid = unsafe { libc::geteuid() };
        if euid != 0 || std::env::var("CMS_FIX_OWNERSHIP").is_ok_and(|v| v == "0") {
            return Ok(());
        }
        chown_tree(path, owner)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, owner);
        Ok(())
    }
}

/// `lchown` on `path` and, for a real directory (not a symlink to one), on
/// everything below it.
#[cfg(unix)]
pub fn chown_tree(path: &Path, owner: (u32, u32)) -> std::io::Result<()> {
    std::os::unix::fs::lchown(path, Some(owner.0), Some(owner.1))?;
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_dir() {
        for e in std::fs::read_dir(path)? {
            chown_tree(&e?.path(), owner)?;
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn chown_tree_does_not_follow_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("tree");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(tree.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(tree.join("sub/f"), b"x").unwrap();
        std::fs::write(outside.join("secret"), b"x").unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("link-dir")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret"), tree.join("link-file")).unwrap();

        // Unprivileged, we can only "chown" to our own ids; record every path
        // touched by checking ctime moves only inside the tree.
        let me = (
            std::fs::metadata(&tree).unwrap().uid(),
            std::fs::metadata(&tree).unwrap().gid(),
        );
        let before = std::fs::metadata(outside.join("secret"))
            .unwrap()
            .ctime_nsec()
            + std::fs::metadata(outside.join("secret")).unwrap().ctime() * 1_000_000_000;
        std::thread::sleep(std::time::Duration::from_millis(20));
        super::chown_tree(&tree, me).unwrap();
        let meta = std::fs::metadata(outside.join("secret")).unwrap();
        let after = meta.ctime_nsec() + meta.ctime() * 1_000_000_000;
        assert_eq!(before, after, "the symlink's target was changed");
        let link = std::fs::symlink_metadata(tree.join("link-dir")).unwrap();
        assert!(link.file_type().is_symlink());
        // Inside the tree, files were touched.
        let f = std::fs::metadata(tree.join("sub/f")).unwrap();
        assert!(f.ctime() * 1_000_000_000 + f.ctime_nsec() > before);
    }
}
