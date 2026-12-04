//! The site Git repository (`<data>/site`, PLAN §9): created by `cms init` from
//! the site template, plus a copy of the default theme, in one first commit.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature};

/// Who commits on behalf of `cms` itself (the agent and humans commit as themselves).
const COMMITTER: (&str, &str) = ("wordrust", "cms@wordrust.invalid");

/// Files from the template or theme that are never copied in.
const SKIP: &[&str] = &[".DS_Store", "target", "node_modules", ".git"];

#[derive(Debug)]
pub struct Initialised {
    pub path: PathBuf,
    pub commit: String,
}

/// Creates the site repo at `site` from `template`, copies `theme` into
/// `themes/<theme name>`, and makes the first commit. Refuses to touch a
/// directory that already has content.
pub fn init(site: &Path, template: &Path, theme: &Path) -> anyhow::Result<Initialised> {
    if !template.is_dir() {
        bail!("site template {} not found", template.display());
    }
    if !theme.is_dir() {
        bail!("theme {} not found", theme.display());
    }
    if !is_blank(site)? {
        bail!(
            "{} already has content; `cms init` never overwrites a site",
            site.display()
        );
    }
    std::fs::create_dir_all(site).with_context(|| format!("creating {}", site.display()))?;
    copy_tree(template, site)?;
    let theme_name = theme
        .file_name()
        .context("the theme path has no directory name")?;
    copy_tree(theme, &site.join("themes").join(theme_name))?;

    let mut opts = RepositoryInitOptions::new();
    opts.initial_head("main");
    let repo = Repository::init_opts(site, &opts).context("git init")?;
    let mut index = repo.index()?;
    index.add_all(["*"], IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree = repo.find_tree(index.write_tree()?)?;
    let sig = Signature::now(COMMITTER.0, COMMITTER.1)?;
    let message = format!(
        "Initialise site\n\nCreated by `cms init` from the site template.\n\n\
         Origin: init\nCms-Version: {}\n",
        env!("CARGO_PKG_VERSION")
    );
    let oid = repo.commit(Some("HEAD"), &sig, &sig, &message, &tree, &[])?;
    Ok(Initialised {
        path: site.to_path_buf(),
        commit: oid.to_string(),
    })
}

/// Whether `site` holds no site content yet: it's absent, empty, or holds only
/// what other services put there before `cms init` runs. That's the sandbox's
/// bind mount of `.worktrees` (Docker creates the empty directory on the host
/// at the first `up`) and builder bookkeeping under `.git/wordrust/` in a
/// `.git` that isn't a repository yet (no `HEAD`).
pub fn is_blank(site: &Path) -> std::io::Result<bool> {
    if !site.exists() {
        return Ok(true);
    }
    for entry in std::fs::read_dir(site)? {
        let entry = entry?;
        let path = entry.path();
        let ok = match entry.file_name().to_str() {
            Some(".worktrees") => {
                entry.file_type()?.is_dir() && std::fs::read_dir(&path)?.next().is_none()
            }
            Some(".git") => {
                entry.file_type()?.is_dir()
                    && !path.join("HEAD").exists()
                    && std::fs::read_dir(&path)?
                        .all(|e| e.is_ok_and(|e| e.file_name() == "wordrust"))
            }
            _ => false,
        };
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Copies a directory tree, refusing symlinks (a template must be plain files).
fn copy_tree(from: &Path, to: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        if SKIP.iter().any(|s| name == *s) {
            continue;
        }
        let ty = entry.file_type()?;
        let dest = to.join(&name);
        if ty.is_symlink() {
            bail!(
                "{} is a symlink; templates must be plain files",
                entry.path().display()
            );
        } else if ty.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), &dest)
                .with_context(|| format!("copying {}", entry.path().display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn creates_the_plan_layout_in_one_commit() {
        let dir = tempfile::tempdir().unwrap();
        let site = dir.path().join("site");
        let root = repo_root();
        let out = init(
            &site,
            &root.join("templates/site"),
            &root.join("themes/default"),
        )
        .unwrap();
        for p in [
            "site.toml",
            "Cargo.toml",
            "AGENTS.md",
            ".gitignore",
            "schemas",
            "modules",
            "docs/adr",
            "themes/default/theme.toml",
            "themes/default/tokens.json",
            "themes/default/templates",
            "themes/default/sections",
        ] {
            assert!(site.join(p).exists(), "{p} missing");
        }
        let ignore = std::fs::read_to_string(site.join(".gitignore")).unwrap();
        for rule in ["uploads/", ".env*", "*.sql", "target/"] {
            assert!(
                ignore
                    .lines()
                    .any(|l| l == rule || (rule == ".env*" && l == ".env.*")),
                "{rule} not ignored"
            );
        }
        let repo = Repository::open(&site).unwrap();
        let mut walk = repo.revwalk().unwrap();
        walk.push_head().unwrap();
        assert_eq!(walk.count(), 1, "exactly one commit");
        let head = repo.head().unwrap();
        assert_eq!(head.shorthand().unwrap(), "main");
        assert_eq!(head.target().unwrap().to_string(), out.commit);
        let commit = repo.find_commit(head.target().unwrap()).unwrap();
        assert!(commit.message().unwrap().contains("Origin: init"));
        // Everything is committed: a clean status.
        let statuses = repo.statuses(None).unwrap();
        assert_eq!(statuses.len(), 0);
    }

    #[test]
    fn refuses_a_directory_with_content() {
        let dir = tempfile::tempdir().unwrap();
        let site = dir.path().join("site");
        std::fs::create_dir_all(&site).unwrap();
        std::fs::write(site.join("keep.txt"), "mine").unwrap();
        let root = repo_root();
        let err = init(
            &site,
            &root.join("templates/site"),
            &root.join("themes/default"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("never overwrites"), "{err}");
        assert_eq!(
            std::fs::read_to_string(site.join("keep.txt")).unwrap(),
            "mine"
        );
    }

    /// On a fresh compose install the sandbox's `.worktrees` mount and the
    /// builder's `.git/wordrust/` key exist before `cms init` runs.
    #[test]
    fn initialises_next_to_sandbox_and_builder_bookkeeping() {
        let dir = tempfile::tempdir().unwrap();
        let site = dir.path().join("site");
        std::fs::create_dir_all(site.join(".worktrees")).unwrap();
        std::fs::create_dir_all(site.join(".git/wordrust")).unwrap();
        std::fs::write(site.join(".git/wordrust/handoff.key"), "k").unwrap();
        assert!(is_blank(&site).unwrap());

        let root = repo_root();
        let out = init(
            &site,
            &root.join("templates/site"),
            &root.join("themes/default"),
        )
        .unwrap();
        let repo = Repository::open(&out.path).unwrap();
        assert!(repo.head().unwrap().peel_to_commit().is_ok());
        assert_eq!(
            std::fs::read_to_string(site.join(".git/wordrust/handoff.key")).unwrap(),
            "k"
        );
        assert!(!is_blank(&site).unwrap(), "an initialised repo isn't blank");
    }

    #[test]
    fn anything_else_in_the_site_dir_is_content() {
        let cases: &[&[&str]] = &[
            &["site.toml"],
            &[".worktrees/cr_1/"],
            &[".git/HEAD", ".git/wordrust/"],
            &[".git/config"],
            &[".gitignore"],
        ];
        for paths in cases {
            let dir = tempfile::tempdir().unwrap();
            let site = dir.path().join("site");
            for p in *paths {
                let path = site.join(p);
                if p.ends_with('/') {
                    std::fs::create_dir_all(&path).unwrap();
                } else {
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(&path, "x").unwrap();
                }
            }
            assert!(!is_blank(&site).unwrap(), "{paths:?} counted as blank");
        }
        assert!(is_blank(&dir_absent()).unwrap());
    }

    fn dir_absent() -> PathBuf {
        tempfile::tempdir().unwrap().path().join("missing")
    }
}
