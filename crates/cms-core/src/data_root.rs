//! The data root: the one directory that holds all on-disk state (ADR-013,
//! `docs/ops/persistence.md` §3). Images and containers hold none, so a rebuild
//! can't lose anything that lives here.
//!
//! `cms` creates its part of the tree on start. `postgres/` belongs to the
//! Postgres container and is never touched from here.

use std::io;
use std::path::{Path, PathBuf};

/// Subdirectories `cms` owns, relative to the root, with their Unix modes.
const LAYOUT: &[(&str, u32)] = &[
    ("uploads", 0o755),
    ("uploads/originals", 0o755),
    ("uploads/variants", 0o755),
    // Unmodified uploads, kept only when `media.keep_unmodified` is on (E05-02).
    ("uploads/sources", 0o700),
    ("uploads/.incoming", 0o700),
    // Files sent with form submissions (personal data, E16c-06).
    ("uploads/forms", 0o700),
    ("releases", 0o755),
    ("cache", 0o755),
    ("cache/cwasm", 0o700),
    ("cache/crates", 0o755),
    ("cache/target", 0o755),
    ("secrets", 0o700),
    ("backups", 0o700),
    // Upload staging for WordPress imports (deleted after each run).
    ("imports", 0o700),
];

#[derive(Debug, Clone)]
pub struct DataRoot {
    root: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum DataRootError {
    #[error("creating {path}: {source}")]
    Create { path: PathBuf, source: io::Error },
    #[error(
        "{path} is not a mount point. All state must live on the bind-mounted data root, \
         or it is lost when the container is recreated (docs/ops/persistence.md). \
         Mount it, or unset CMS_REQUIRE_MOUNT outside containers."
    )]
    NotAMount { path: PathBuf },
}

impl DataRoot {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The site Git repository (`cms init`).
    pub fn site(&self) -> PathBuf {
        self.root.join("site")
    }

    pub fn uploads(&self) -> PathBuf {
        self.root.join("uploads")
    }

    /// Files sent with form submissions, one directory per submission.
    pub fn form_uploads(&self) -> PathBuf {
        self.root.join("uploads/forms")
    }

    pub fn originals(&self) -> PathBuf {
        self.root.join("uploads/originals")
    }

    pub fn releases(&self) -> PathBuf {
        self.root.join("releases")
    }

    pub fn cwasm_cache(&self) -> PathBuf {
        self.root.join("cache/cwasm")
    }

    pub fn secrets(&self) -> PathBuf {
        self.root.join("secrets")
    }

    pub fn backups(&self) -> PathBuf {
        self.root.join("backups")
    }

    /// Creates the tree `cms` owns. Existing directories keep their contents; their
    /// modes are tightened to the layout's (never loosened by hand-made changes going
    /// unnoticed: `secrets/` is always 0700).
    pub fn ensure_layout(&self, require_mount: bool) -> Result<(), DataRootError> {
        // The root itself may be a bind mount owned by someone else (compose
        // creates it as root): create it if missing, but leave its mode alone.
        std::fs::create_dir_all(&self.root).map_err(|source| DataRootError::Create {
            path: self.root.clone(),
            source,
        })?;
        if require_mount && !is_mount_point(&self.root) {
            return Err(DataRootError::NotAMount {
                path: self.root.clone(),
            });
        }
        for (rel, mode) in LAYOUT {
            create_dir(&self.root.join(rel), *mode)?;
        }
        Ok(())
    }
}

fn create_dir(path: &Path, mode: u32) -> Result<(), DataRootError> {
    let err = |source| DataRootError::Create {
        path: path.to_path_buf(),
        source,
    };
    std::fs::create_dir_all(path).map_err(err)?;
    set_mode(path, mode).map_err(err)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let current = std::fs::metadata(path)?.permissions().mode() & 0o777;
    if current != mode {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

/// Whether `path` is a mount point: listed in `/proc/self/mountinfo` on Linux,
/// otherwise on a different device from its parent.
pub fn is_mount_point(path: &Path) -> bool {
    let Ok(path) = path.canonicalize() else {
        return false;
    };
    if let Ok(info) = std::fs::read_to_string("/proc/self/mountinfo") {
        return mountinfo_has(&info, &path);
    }
    different_device_from_parent(&path)
}

/// Field 5 of each mountinfo line is the mount point, with spaces etc. octal-escaped.
fn mountinfo_has(info: &str, path: &Path) -> bool {
    let want = path.to_string_lossy();
    info.lines()
        .filter_map(|line| line.split(' ').nth(4))
        .any(|mount| unescape_mountinfo(mount) == want)
}

fn unescape_mountinfo(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let code: String = chars.by_ref().take(3).collect();
            match u8::from_str_radix(&code, 8) {
                Ok(b) => out.push(b as char),
                Err(_) => {
                    out.push('\\');
                    out.push_str(&code);
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(unix)]
fn different_device_from_parent(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(parent) = path.parent() else {
        return true; // the filesystem root is a mount
    };
    match (std::fs::metadata(path), std::fs::metadata(parent)) {
        (Ok(a), Ok(b)) => a.dev() != b.dev(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn different_device_from_parent(_path: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_the_layout_with_modes() {
        let dir = tempfile::tempdir().unwrap();
        let root = DataRoot::new(dir.path().join("data"));
        root.ensure_layout(false).unwrap();
        for (rel, _) in LAYOUT {
            assert!(root.root().join(rel).is_dir(), "{rel}");
        }
        assert!(
            !root.root().join("postgres").exists(),
            "postgres/ is not ours"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(root.secrets()), 0o700);
            assert_eq!(mode(root.originals()), 0o755);
        }
        // Idempotent, and it re-tightens a loosened secrets dir.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(root.secrets(), std::fs::Permissions::from_mode(0o777))
                .unwrap();
        }
        root.ensure_layout(false).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(root.secrets())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(m, 0o700);
        }
    }

    #[test]
    fn a_plain_directory_is_not_a_mount() {
        let dir = tempfile::tempdir().unwrap();
        let root = DataRoot::new(dir.path().join("data"));
        let err = root.ensure_layout(true).unwrap_err();
        assert!(matches!(err, DataRootError::NotAMount { .. }), "{err}");
    }

    #[test]
    fn the_filesystem_root_is_a_mount() {
        assert!(is_mount_point(Path::new("/")));
    }

    #[test]
    fn parses_mountinfo() {
        let info = "36 35 98:0 /mnt1 /data rw,noatime master:1 - ext3 /dev/root rw\n\
                    37 35 98:0 / /with\\040space rw - ext4 /dev/sda1 rw\n";
        assert!(mountinfo_has(info, Path::new("/data")));
        assert!(mountinfo_has(info, Path::new("/with space")));
        assert!(!mountinfo_has(info, Path::new("/other")));
    }
}
