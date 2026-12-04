//! Which paths in a change request's worktree may be read and written (E11-02).
//!
//! Edits are confined to the allow-listed areas of the site repo
//! (`docs/ai-agent.md` §5.2): `modules/**`, `themes/**`, `schemas/**`,
//! `site.toml` and `docs/**`. Within them, files that change what code is built
//! or which capabilities a module has are never editable through this API
//! (S3): Cargo manifests and lockfiles, `module.toml`, toolchain files and
//! anything under `.cargo/`. Those changes go through the plan and approval
//! (`deps.add`, capability diffs) instead.
//!
//! Paths are checked lexically first (relative, no `..`, no `.git`), then on
//! disk: no component of an existing path may be a symlink, so a committed
//! symlink can't redirect a write outside the worktree.

use std::path::{Component, Path, PathBuf};

/// Directories whose contents may be edited.
const EDITABLE_DIRS: &[&str] = &["modules", "themes", "schemas", "docs"];
/// Single files at the repo root that may be edited.
const EDITABLE_FILES: &[&str] = &["site.toml"];
/// File names that are never editable, wherever they are.
const PROTECTED_NAMES: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "module.toml",
    "rust-toolchain",
    "rust-toolchain.toml",
];
/// Path components that are never readable or writable.
const FORBIDDEN_COMPONENTS: &[&str] = &[".git", ".worktrees", "target"];
/// Path components that are never writable (readable for context).
const PROTECTED_COMPONENTS: &[&str] = &[".cargo"];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    #[error("“{0}” is empty or isn't valid UTF-8")]
    Invalid(String),
    #[error("“{0}” is absolute; use a path relative to the site repo")]
    Absolute(String),
    #[error("“{0}” leaves the site repo (“..” isn't allowed)")]
    Traversal(String),
    #[error("“{0}” is outside the editable areas (modules/, themes/, schemas/, docs/, site.toml)")]
    NotEditable(String),
    #[error("“{0}” can't be changed by a change request edit: {1}")]
    Protected(String, &'static str),
    #[error("“{0}” goes through a symlink, which isn't allowed")]
    Symlink(String),
    #[error("“{0}” is part of the repository's internals")]
    Internal(String),
}

/// Whether a path is being read or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// Checks `rel` lexically and returns it as a normalised relative path.
pub fn check_relative(rel: &str, access: Access) -> Result<PathBuf, PathError> {
    let trimmed = rel.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(PathError::Invalid(rel.to_string()));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() || trimmed.starts_with('\\') {
        return Err(PathError::Absolute(rel.to_string()));
    }
    let mut parts: Vec<&str> = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(s) => {
                let s = s
                    .to_str()
                    .ok_or_else(|| PathError::Invalid(rel.to_string()))?;
                // Plain printable ASCII only. Case-insensitive filesystems fold
                // Unicode (`ſ` is `s`) and HFS+ ignores some code points (a
                // zero-width joiner inside `.git`), so non-ASCII names could
                // reach a protected file the deny lists below don't match.
                if !s.bytes().all(|b| b.is_ascii_graphic() || b == b' ') {
                    return Err(PathError::Invalid(rel.to_string()));
                }
                parts.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir => return Err(PathError::Traversal(rel.to_string())),
            Component::RootDir | Component::Prefix(_) => {
                return Err(PathError::Absolute(rel.to_string()));
            }
        }
    }
    if parts.is_empty() {
        return Err(PathError::Invalid(rel.to_string()));
    }
    // Case-insensitive filesystems (macOS, Windows) treat `CARGO.TOML` as
    // `Cargo.toml` and `.GIT` as `.git`, so the deny lists compare folded case.
    let is_in = |list: &[&str], p: &str| list.iter().any(|x| x.eq_ignore_ascii_case(p));
    if parts.iter().any(|p| is_in(FORBIDDEN_COMPONENTS, p)) {
        return Err(PathError::Internal(rel.to_string()));
    }
    if access == Access::Write {
        let editable = if parts.len() == 1 {
            EDITABLE_FILES.contains(&parts[0])
        } else {
            EDITABLE_DIRS.contains(&parts[0])
        };
        if !editable {
            return Err(PathError::NotEditable(rel.to_string()));
        }
        if parts.iter().any(|p| is_in(PROTECTED_COMPONENTS, p)) {
            return Err(PathError::Protected(
                rel.to_string(),
                "cargo configuration changes how code is built",
            ));
        }
        let name = parts[parts.len() - 1].to_ascii_lowercase();
        if is_in(PROTECTED_NAMES, &name) {
            return Err(PathError::Protected(
                rel.to_string(),
                match name.as_str() {
                    "module.toml" => "capabilities and contracts change through the plan",
                    "cargo.toml" | "cargo.lock" => "dependencies change through deps.add",
                    _ => "the toolchain is fixed by the platform",
                },
            ));
        }
    }
    Ok(parts.iter().collect())
}

/// Resolves `rel` inside `root`, refusing symlinks on the way. The final
/// component may not exist yet (a new file); its existing parents are checked.
pub fn resolve(root: &Path, rel: &str, access: Access) -> Result<PathBuf, PathError> {
    let rel_path = check_relative(rel, access)?;
    let mut current = root.to_path_buf();
    for part in rel_path.components() {
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(PathError::Symlink(rel.to_string()));
            }
            Ok(_) => {}
            // Everything below a missing component is missing too.
            Err(_) => break,
        }
    }
    Ok(root.join(rel_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_the_editable_areas() {
        for ok in [
            "modules/events/src/lib.rs",
            "themes/default/sections/x.jinja",
            "schemas/core.thing.toml",
            "docs/adr/0001.md",
            "site.toml",
            "./modules/events/README.md",
        ] {
            assert!(check_relative(ok, Access::Write).is_ok(), "{ok}");
        }
    }

    #[test]
    fn refuses_everything_else() {
        let cases = [
            ("/etc/passwd", "absolute"),
            ("../outside", "traversal"),
            ("modules/../../x", "traversal"),
            ("Cargo.toml", "not editable"),
            ("AGENTS.md", "not editable"),
            (".gitignore", "not editable"),
            ("modules/events/Cargo.toml", "protected"),
            ("modules/events/module.toml", "protected"),
            ("modules/events/.cargo/config.toml", "protected"),
            ("modules/x/rust-toolchain.toml", "protected"),
            (".git/config", "internal"),
            ("modules/x/target/debug/x", "internal"),
            ("", "invalid"),
            ("modules/events/CARGO.TOML", "protected, case-folded"),
            ("modules/events/Module.toml", "protected, case-folded"),
            (
                "modules/events/.Cargo/config.toml",
                "protected, case-folded",
            ),
            ("modules/.GIT/config", "internal, case-folded"),
            ("modules/x/Target/x", "internal, case-folded"),
            (
                "modules/x/ru\u{17f}t-toolchain.toml",
                "protected, Unicode-folded",
            ),
            (
                "modules/.gi\u{200c}t/config",
                "internal, ignorable code point",
            ),
            ("modules/x/a\tb.rs", "control character"),
        ];
        for (path, why) in cases {
            assert!(
                check_relative(path, Access::Write).is_err(),
                "{path} ({why})"
            );
        }
    }

    #[test]
    fn reads_are_wider_than_writes() {
        assert!(check_relative("Cargo.toml", Access::Read).is_ok());
        assert!(check_relative("modules/events/module.toml", Access::Read).is_ok());
        assert!(check_relative(".git/config", Access::Read).is_err());
        assert!(check_relative("../x", Access::Read).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("modules")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("modules/evil")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", dir.path().join("site.toml")).unwrap();
        assert_eq!(
            resolve(dir.path(), "modules/evil/x.rs", Access::Write),
            Err(PathError::Symlink("modules/evil/x.rs".into()))
        );
        assert_eq!(
            resolve(dir.path(), "site.toml", Access::Read),
            Err(PathError::Symlink("site.toml".into()))
        );
        assert!(resolve(dir.path(), "modules/new/x.rs", Access::Write).is_ok());
    }
}
