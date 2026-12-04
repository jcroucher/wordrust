//! Warm target directories (E11-04).
//!
//! Every change request builds in its own target directory. A new one would
//! start cold (S3: 26 s check, 43 s build), so its first job starts from a copy
//! of the **base**: the target directory of `main`'s last warm build
//! ([`BASE`], built by the builder's warm job after each merge). `main` is
//! code a human approved; a change request only ever gets a copy, so nothing
//! it builds reaches the base or another change request.
//!
//! In the `sandbox` container every job can write the whole target root, so
//! the agent also keeps a [`Seal`] of each directory after its jobs and checks
//! it before the next one: a directory changed in between (a build script of
//! another change request planting outputs, say) is wiped and starts cold,
//! and is never copied as a base. The seal covers each entry's ctime, which
//! an unprivileged process can't set back.
//!
//! sccache isn't used: one compile cache shared by every change request is
//! the cross-change-request channel these copies avoid [I].

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use sha2::{Digest, Sha256};

/// The change-request id of the base target directory: `main`'s warm build.
/// Change requests that `cms` creates are `cr_…`, so it can't collide.
pub const BASE: &str = "_main";

/// A digest of a directory tree's entries: path, type, size, permissions,
/// inode, mtime and ctime. Cheap (a stat per entry, no reads) and enough to
/// tell that anything was written, renamed, linked or removed since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seal(String);

impl Seal {
    /// `None` when `dir` doesn't exist.
    pub fn of(dir: &Path) -> std::io::Result<Option<Self>> {
        if std::fs::symlink_metadata(dir).is_err() {
            return Ok(None);
        }
        let mut hash = Sha256::new();
        for entry in walkdir::WalkDir::new(dir)
            .follow_links(false)
            .sort_by_file_name()
        {
            let entry = entry.map_err(std::io::Error::other)?;
            let m = entry.metadata().map_err(std::io::Error::other)?;
            let rel = entry.path().strip_prefix(dir).unwrap_or(entry.path());
            hash.update(rel.as_os_str().as_encoded_bytes());
            hash.update([0]);
            for n in [
                m.mode() as i64,
                m.size() as i64,
                m.ino() as i64,
                m.nlink() as i64,
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
            ] {
                hash.update(n.to_le_bytes());
            }
        }
        Ok(Some(Self(hex::encode(hash.finalize()))))
    }
}

/// The seals of the target directories the agent's own jobs left behind.
/// Kept in memory only: jobs can write anything on disk the agent can, so a
/// restarted agent trusts no directory and each starts cold once.
#[derive(Debug, Default)]
pub struct Seals(BTreeMap<String, Seal>);

impl Seals {
    /// Whether `dir` is exactly as the last job of `id` left it.
    pub fn intact(&self, id: &str, dir: &Path) -> bool {
        match (self.0.get(id), Seal::of(dir)) {
            (Some(want), Ok(Some(got))) => *want == got,
            _ => false,
        }
    }

    pub fn record(&mut self, id: &str, dir: &Path) {
        self.set(id, Seal::of(dir).ok().flatten());
    }

    pub fn get(&self, id: &str) -> Option<Seal> {
        self.0.get(id).cloned()
    }

    /// Records a seal taken elsewhere (`None` forgets `id`).
    pub fn set(&mut self, id: &str, seal: Option<Seal>) {
        match seal {
            Some(seal) => {
                self.0.insert(id.to_string(), seal);
            }
            None => {
                self.0.remove(id);
            }
        }
    }
}

/// Copies the tree at `from` to `to` (which must not exist), keeping
/// modification times so cargo's fingerprints stay fresh, and permissions.
/// Symlinks are skipped, never followed. Hard links become separate files, so
/// writing the copy never touches the original. Writes into a sibling
/// directory first and renames it into place: a half-finished copy is never
/// used.
pub fn copy_tree(from: &Path, to: &Path) -> std::io::Result<u64> {
    let parent = to
        .parent()
        .ok_or_else(|| std::io::Error::other("no parent"))?;
    let name = to
        .file_name()
        .ok_or_else(|| std::io::Error::other("no file name"))?;
    let tmp = parent.join(format!(
        ".{}.{}",
        name.to_string_lossy(),
        uuid::Uuid::now_v7().simple()
    ));
    let copied = (|| {
        let mut bytes = 0;
        for entry in walkdir::WalkDir::new(from).follow_links(false) {
            let entry = entry.map_err(std::io::Error::other)?;
            let rel = entry
                .path()
                .strip_prefix(from)
                .map_err(std::io::Error::other)?;
            let dst = tmp.join(rel);
            let ft = entry.file_type();
            if ft.is_dir() {
                std::fs::create_dir_all(&dst)?;
            } else if ft.is_file() {
                let meta = entry.metadata().map_err(std::io::Error::other)?;
                // `fs::copy` clones on APFS and uses copy_file_range on Linux.
                bytes += std::fs::copy(entry.path(), &dst)?;
                std::fs::File::options()
                    .write(true)
                    .open(&dst)?
                    .set_modified(meta.modified()?)?;
            }
        }
        // Directory mtimes last: writing files into them changed them.
        for entry in walkdir::WalkDir::new(from)
            .follow_links(false)
            .contents_first(true)
        {
            let entry = entry.map_err(std::io::Error::other)?;
            if entry.file_type().is_dir() {
                let rel = entry
                    .path()
                    .strip_prefix(from)
                    .map_err(std::io::Error::other)?;
                let modified = entry
                    .metadata()
                    .map_err(std::io::Error::other)?
                    .modified()?;
                std::fs::File::open(tmp.join(rel))?.set_modified(modified)?;
            }
        }
        std::io::Result::Ok(bytes)
    })();
    match copied.and_then(|bytes| std::fs::rename(&tmp, to).map(|()| bytes)) {
        Ok(bytes) => Ok(bytes),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            Err(e)
        }
    }
}

/// Before a job of `id`: when its target directory `dir` doesn't exist yet,
/// starts it as a copy of the base `base`. Returns whether it did.
pub fn seed(id: &str, dir: &Path, base: &Path) -> std::io::Result<bool> {
    if id == BASE || std::fs::symlink_metadata(dir).is_ok() || !base.is_dir() {
        return Ok(false);
    }
    let started = std::time::Instant::now();
    let bytes = copy_tree(base, dir)?;
    tracing::info!(
        change_request = id,
        mib = bytes >> 20,
        ms = started.elapsed().as_millis() as u64,
        "started the target directory from main's warm build"
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_keeps_mtimes_and_is_independent_of_the_original() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("base");
        std::fs::create_dir_all(base.join("debug/deps")).unwrap();
        std::fs::write(base.join("debug/deps/libx.rlib"), "x").unwrap();
        std::fs::hard_link(
            base.join("debug/deps/libx.rlib"),
            base.join("debug/libx.rlib"),
        )
        .unwrap();
        std::os::unix::fs::symlink("/etc", base.join("debug/link")).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(base.join("debug/deps/libx.rlib"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let cr = tmp.path().join("cr_1");
        assert!(seed("cr_1", &cr, &base).unwrap());
        let copied = std::fs::metadata(cr.join("debug/deps/libx.rlib")).unwrap();
        assert_eq!(copied.modified().unwrap(), old);
        assert!(std::fs::symlink_metadata(cr.join("debug/link")).is_err());
        // Writing the copy (through what was a hard link) leaves the base alone.
        std::fs::write(cr.join("debug/libx.rlib"), "poison").unwrap();
        assert_eq!(
            std::fs::read_to_string(base.join("debug/deps/libx.rlib")).unwrap(),
            "x"
        );
        // An existing directory is never replaced, and the base isn't seeded.
        assert!(!seed("cr_1", &cr, &base).unwrap());
        assert!(!seed(BASE, &tmp.path().join("other"), &base).unwrap());
        assert!(!seed("cr_2", &tmp.path().join("cr_2"), &tmp.path().join("none")).unwrap());
    }

    #[test]
    fn a_seal_breaks_on_any_write_even_with_the_old_mtime_restored() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("t");
        std::fs::create_dir_all(dir.join("deps")).unwrap();
        std::fs::write(dir.join("deps/a.rlib"), "aaaa").unwrap();
        let mut seals = Seals::default();
        seals.record("cr_1", &dir);
        assert!(seals.intact("cr_1", &dir));
        assert!(!seals.intact("cr_2", &dir), "unknown ids are never intact");

        // Same size, same mtime: only the ctime gives it away.
        let mtime = std::fs::metadata(dir.join("deps/a.rlib"))
            .unwrap()
            .modified()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("deps/a.rlib"), "bbbb").unwrap();
        std::fs::File::options()
            .write(true)
            .open(dir.join("deps/a.rlib"))
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        assert!(!seals.intact("cr_1", &dir));

        seals.record("cr_1", &dir);
        assert!(seals.intact("cr_1", &dir));
        std::fs::write(dir.join("deps/planted.rlib"), "x").unwrap();
        assert!(!seals.intact("cr_1", &dir));
    }
}
