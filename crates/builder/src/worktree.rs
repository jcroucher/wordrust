//! The site repo and per-change-request worktrees (E11-01, E11-02).
//!
//! The site repo (`data/site`) has `main` checked out; only the builder writes
//! to it. Each change request gets a `cr/<id>` branch from `main` and a worktree
//! at `data/site/.worktrees/<id>`. Edits go through [`CrWorktree`], which applies
//! the path policy in [`crate::policy`]; nothing else writes into a worktree.

use std::path::{Path, PathBuf};

use git2::{
    BranchType, DiffFormat, DiffOptions, IndexAddOption, Oid, Repository, Signature, StatusOptions,
    WorktreeAddOptions, WorktreePruneOptions,
};
use serde::Serialize;

use crate::policy::{self, Access, PathError};

/// Largest file the edit API writes (sources and templates, not assets).
pub const MAX_WRITE_BYTES: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum WorktreeError {
    #[error(transparent)]
    Path(#[from] PathError),
    #[error("git: {0}")]
    Git(#[from] git2::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("“{0}” isn't a valid change request id")]
    BadId(String),
    #[error("change request {0} has no worktree")]
    Missing(String),
    #[error("{path}: {reason}")]
    Edit { path: String, reason: String },
    #[error("main moved while the builder was writing it (expected {expected}, found {found})")]
    MainMoved { expected: String, found: String },
}

pub type Result<T, E = WorktreeError> = std::result::Result<T, E>;

/// Who commits. The agent and humans commit as themselves; the builder's own
/// commits (merges) use [`Author::builder`].
#[derive(Debug, Clone)]
pub struct Author {
    pub name: String,
    pub email: String,
}

impl Author {
    pub fn builder() -> Self {
        Self {
            name: "wordrust builder".into(),
            email: "builder@wordrust.invalid".into(),
        }
    }

    fn signature(&self) -> Result<Signature<'static>> {
        Ok(Signature::now(&self.name, &self.email)?)
    }
}

/// One `old` → `new` replacement. `old` must occur exactly once in the file.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Edit {
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    /// `added`, `modified`, `deleted` or `renamed`.
    pub status: String,
}

/// The site repository, with `main` checked out.
pub struct SiteRepo {
    path: PathBuf,
    repo: Repository,
}

impl SiteRepo {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            path: path.to_path_buf(),
            repo: Repository::open(path)?,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn repo(&self) -> &Repository {
        &self.repo
    }

    /// The commit `main` points at.
    pub fn main_head(&self) -> Result<String> {
        let main = self.repo.find_branch("main", BranchType::Local)?;
        Ok(main.get().peel_to_commit()?.id().to_string())
    }

    pub fn worktrees_dir(&self) -> PathBuf {
        self.path.join(".worktrees")
    }

    /// Creates branch `cr/<id>` from `main` and its worktree. Idempotent: an
    /// existing worktree is returned as is.
    pub fn create_worktree(&self, change_request: &str) -> Result<CrWorktree> {
        check_id(change_request)?;
        let path = self.worktrees_dir().join(change_request);
        let branch_name = branch_name(change_request);
        if self.repo.find_worktree(change_request).is_ok() && path.is_dir() {
            return self.worktree(change_request);
        }
        std::fs::create_dir_all(self.worktrees_dir())?;
        let branch = match self.repo.find_branch(&branch_name, BranchType::Local) {
            Ok(b) => b,
            Err(_) => {
                let main = self
                    .repo
                    .find_branch("main", BranchType::Local)?
                    .get()
                    .peel_to_commit()?;
                self.repo.branch(&branch_name, &main, false)?
            }
        };
        let mut opts = WorktreeAddOptions::new();
        opts.reference(Some(branch.get()));
        self.repo.worktree(change_request, &path, Some(&opts))?;
        self.worktree(change_request)
    }

    /// The worktree of an open change request.
    pub fn worktree(&self, change_request: &str) -> Result<CrWorktree> {
        check_id(change_request)?;
        let path = self.worktrees_dir().join(change_request);
        if !path.is_dir() {
            return Err(WorktreeError::Missing(change_request.to_string()));
        }
        Ok(CrWorktree {
            change_request: change_request.to_string(),
            branch: branch_name(change_request),
            repo: Repository::open(&path)?,
            path,
        })
    }

    /// Brings `cr/<id>` up to date with `main` by merging `main` into it, so a
    /// change request that was overtaken can be checked again and merged.
    /// Returns the branch's new head (unchanged when it already contains main).
    pub fn update_from_main(&self, change_request: &str) -> Result<String> {
        let wt = self.worktree(change_request)?;
        let repo = &wt.repo;
        let main = repo
            .find_branch("main", BranchType::Local)?
            .get()
            .peel_to_commit()?;
        let head = repo.head()?.peel_to_commit()?;
        if head.id() == main.id() || repo.graph_descendant_of(head.id(), main.id())? {
            return Ok(head.id().to_string());
        }
        let mut index = repo.merge_commits(&head, &main, None)?;
        if index.has_conflicts() {
            return Err(WorktreeError::Edit {
                path: wt.branch.clone(),
                reason: "main conflicts with this change request; it needs a manual fix".into(),
            });
        }
        let tree = repo.find_tree(index.write_tree_to(repo)?)?;
        let sig = Author::builder().signature()?;
        let oid = repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            "Update from main",
            &tree,
            &[&head, &main],
        )?;
        repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))?;
        Ok(oid.to_string())
    }

    /// Moves `main` from `expected` to `new` (compare-and-swap: fails with
    /// [`WorktreeError::MainMoved`] if `main` isn't at `expected` any more)
    /// and checks it out. Every builder write to `main` goes through here, so
    /// a commit landing in between is never overwritten or trusted.
    pub fn move_main(&self, new: &str, expected: &str, message: &str) -> Result<()> {
        let (new_oid, old_oid) = (Oid::from_str(new)?, Oid::from_str(expected)?);
        if let Err(e) =
            self.repo
                .reference_matching("refs/heads/main", new_oid, true, old_oid, message)
        {
            let now = self.main_head().unwrap_or_default();
            return Err(if now != expected {
                WorktreeError::MainMoved {
                    expected: expected.to_string(),
                    found: now,
                }
            } else {
                e.into()
            });
        }
        if self.repo.head()?.name().ok() == Some("refs/heads/main") {
            self.repo
                .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))?;
        }
        Ok(())
    }

    /// Whether `sha` names a commit in the repo.
    pub fn commit_exists(&self, sha: &str) -> bool {
        Oid::from_str(sha).is_ok_and(|oid| self.repo.find_commit(oid).is_ok())
    }

    /// Creates branch `cr/<id>` at `sha` (for external commits).
    pub fn create_branch_at(&self, change_request: &str, sha: &str) -> Result<()> {
        check_id(change_request)?;
        let commit = self.repo.find_commit(Oid::from_str(sha)?)?;
        self.repo
            .branch(&branch_name(change_request), &commit, false)?;
        Ok(())
    }

    /// Whether `ancestor` is `descendant` or one of its ancestors.
    pub fn contains(&self, descendant: &str, ancestor: &str) -> Result<bool> {
        let (d, a) = (Oid::from_str(descendant)?, Oid::from_str(ancestor)?);
        Ok(d == a || self.repo.graph_descendant_of(d, a)?)
    }

    /// A commit's summary line and author (`Name <email>`).
    pub fn commit_info(&self, sha: &str) -> Result<(String, String)> {
        let c = self.repo.find_commit(Oid::from_str(sha)?)?;
        let summary = c
            .summary()
            .ok()
            .flatten()
            .unwrap_or_default()
            .trim()
            .to_string();
        let a = c.author();
        let author = format!(
            "{} <{}>",
            a.name().unwrap_or("unknown"),
            a.email().unwrap_or("unknown")
        );
        Ok((summary, author))
    }

    /// Writes `main`'s files to `.worktrees/<name>` (replacing what's there)
    /// as a plain directory: no `.git`, no branch, no worktree entry, so the
    /// repo's refs never change. A scratch copy for sandbox jobs on `main`
    /// (the warm build and the perf baseline).
    pub fn export_main(&self, name: &str) -> Result<PathBuf> {
        check_id(name)?;
        let dir = self.worktrees_dir().join(name);
        self.remove_export(name)?;
        std::fs::create_dir_all(&dir)?;
        let tree = self
            .repo
            .find_branch("main", BranchType::Local)?
            .get()
            .peel_to_tree()?;
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout
            .target_dir(&dir)
            .force()
            .recreate_missing(true)
            .update_index(false);
        self.repo
            .checkout_tree(tree.as_object(), Some(&mut checkout))?;
        Ok(dir)
    }

    /// Removes an [`Self::export_main`] copy. Safe to call twice.
    pub fn remove_export(&self, name: &str) -> Result<()> {
        check_id(name)?;
        let dir = self.worktrees_dir().join(name);
        match std::fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(&dir)?,
            Ok(_) => std::fs::remove_file(&dir)?,
            Err(_) => {}
        }
        Ok(())
    }

    /// Removes the worktree and deletes its branch. Safe to call twice.
    pub fn discard(&self, change_request: &str) -> Result<()> {
        check_id(change_request)?;
        if let Ok(wt) = self.repo.find_worktree(change_request) {
            let mut opts = WorktreePruneOptions::new();
            opts.valid(true).locked(true).working_tree(true);
            wt.prune(Some(&mut opts))?;
        }
        let path = self.worktrees_dir().join(change_request);
        if path.exists() {
            std::fs::remove_dir_all(&path)?;
        }
        if let Ok(mut branch) = self
            .repo
            .find_branch(&branch_name(change_request), BranchType::Local)
        {
            branch.delete()?;
        }
        Ok(())
    }
}

/// A change request's worktree on branch `cr/<id>`.
pub struct CrWorktree {
    pub change_request: String,
    pub branch: String,
    pub path: PathBuf,
    repo: Repository,
}

impl CrWorktree {
    /// The commit the branch points at.
    pub fn head(&self) -> Result<String> {
        Ok(self.repo.head()?.peel_to_commit()?.id().to_string())
    }

    pub fn read(&self, rel: &str) -> Result<String> {
        let path = policy::resolve(&self.path, rel, Access::Read)?;
        std::fs::read_to_string(&path).map_err(|e| WorktreeError::Edit {
            path: rel.to_string(),
            reason: e.to_string(),
        })
    }

    /// Writes a whole file (creating parent directories).
    pub fn write(&self, rel: &str, content: &str) -> Result<()> {
        if content.len() > MAX_WRITE_BYTES {
            return Err(WorktreeError::Edit {
                path: rel.to_string(),
                reason: format!("larger than {} KiB", MAX_WRITE_BYTES / 1024),
            });
        }
        let path = policy::resolve(&self.path, rel, Access::Write)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Re-check after creating directories: nothing on the way may be a symlink.
        policy::resolve(&self.path, rel, Access::Write)?;
        std::fs::write(&path, content)?;
        Ok(())
    }

    /// Writes a file the builder itself generates (`Cargo.toml` and
    /// `module.toml` of an approved new module, `site-types/`). Bypasses the
    /// agent's allow-list, so only trusted builder code calls this, with paths
    /// it chose; traversal, `.git`, `target` and symlinks are still refused.
    pub fn write_generated(&self, rel: &str, content: &str) -> Result<()> {
        let path = policy::resolve(&self.path, rel, Access::Read)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        policy::resolve(&self.path, rel, Access::Read)?;
        // Never write through a symlink planted at the last component.
        if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
            return Err(WorktreeError::Edit {
                path: rel.to_string(),
                reason: "isn't a regular file".into(),
            });
        }
        std::fs::write(&path, content)?;
        Ok(())
    }

    /// Removes a file the builder generated (a stale `site-types` module).
    pub fn remove_generated(&self, rel: &str) -> Result<()> {
        let path = policy::resolve(&self.path, rel, Access::Read)?;
        std::fs::remove_file(&path)?;
        Ok(())
    }

    /// Applies `old` → `new` replacements; each `old` must match exactly once.
    pub fn edit(&self, rel: &str, edits: &[Edit]) -> Result<()> {
        let mut text = self.read(rel)?;
        policy::check_relative(rel, Access::Write)?;
        for (i, e) in edits.iter().enumerate() {
            let n = text.matches(&e.old).count();
            if n != 1 || e.old.is_empty() {
                return Err(WorktreeError::Edit {
                    path: rel.to_string(),
                    reason: format!(
                        "edit {} matches {n} times; `old` must match exactly once",
                        i + 1
                    ),
                });
            }
            text = text.replacen(&e.old, &e.new, 1);
        }
        self.write(rel, &text)
    }

    pub fn delete(&self, rel: &str) -> Result<()> {
        let path = policy::resolve(&self.path, rel, Access::Write)?;
        std::fs::remove_file(&path).map_err(|e| WorktreeError::Edit {
            path: rel.to_string(),
            reason: e.to_string(),
        })
    }

    /// Whether the worktree has uncommitted changes.
    pub fn is_dirty(&self) -> Result<bool> {
        let mut opts = StatusOptions::new();
        opts.include_untracked(true).recurse_untracked_dirs(true);
        Ok(!self.repo.statuses(Some(&mut opts))?.is_empty())
    }

    /// Commits all changes on the branch. Returns the new head, or the current
    /// head when there was nothing to commit.
    pub fn commit(&self, message: &str, author: &Author) -> Result<String> {
        let mut index = self.repo.index()?;
        index.add_all(["*"], IndexAddOption::DEFAULT, None)?;
        index.update_all(["*"], None)?;
        index.write()?;
        let tree_id = index.write_tree()?;
        let parent = self.repo.head()?.peel_to_commit()?;
        if parent.tree_id() == tree_id {
            return Ok(parent.id().to_string());
        }
        let tree = self.repo.find_tree(tree_id)?;
        let sig = author.signature()?;
        let committer = Author::builder().signature()?;
        let oid = self
            .repo
            .commit(Some("HEAD"), &sig, &committer, message, &tree, &[&parent])?;
        Ok(oid.to_string())
    }

    /// Every `modules/<dir>/module.toml` at commit `rev`, by module directory.
    pub fn manifests_at(&self, rev: &str) -> Result<std::collections::BTreeMap<String, String>> {
        self.module_files_at(rev, "module.toml")
    }

    /// Each module's `name` file (`module.toml`, `Cargo.toml`) at `rev`, by
    /// module directory.
    pub fn module_files_at(
        &self,
        rev: &str,
        name: &str,
    ) -> Result<std::collections::BTreeMap<String, String>> {
        let tree = self.repo.find_commit(Oid::from_str(rev)?)?.tree()?;
        let mut out = std::collections::BTreeMap::new();
        let Ok(modules) = tree.get_path(Path::new("modules")) else {
            return Ok(out);
        };
        let Some(modules) = modules.to_object(&self.repo)?.into_tree().ok() else {
            return Ok(out);
        };
        for entry in modules.iter() {
            let Ok(dir) = entry.name() else { continue };
            let Some(sub) = entry.to_object(&self.repo)?.into_tree().ok() else {
                continue;
            };
            if let Some(file) = sub.get_name(name)
                && let Ok(blob) = file.to_object(&self.repo)?.into_blob()
            {
                out.insert(
                    dir.to_string(),
                    String::from_utf8_lossy(blob.content()).into_owned(),
                );
            }
        }
        Ok(out)
    }

    /// Files changed between `base` and the branch head.
    pub fn changed_files(&self, base: &str) -> Result<Vec<ChangedFile>> {
        let diff = self.diff(base)?;
        let mut files = Vec::new();
        for d in diff.deltas() {
            let path = d
                .new_file()
                .path()
                .or_else(|| d.old_file().path())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let status = match d.status() {
                git2::Delta::Added => "added",
                git2::Delta::Deleted => "deleted",
                git2::Delta::Renamed => "renamed",
                _ => "modified",
            };
            files.push(ChangedFile {
                path,
                status: status.into(),
            });
        }
        Ok(files)
    }

    /// The unified diff between `base` and the branch head.
    pub fn patch(&self, base: &str) -> Result<String> {
        let diff = self.diff(base)?;
        let mut out = String::new();
        diff.print(DiffFormat::Patch, |_, _, line| {
            if matches!(line.origin(), '+' | '-' | ' ') {
                out.push(line.origin());
            }
            out.push_str(&String::from_utf8_lossy(line.content()));
            true
        })?;
        Ok(out)
    }

    fn diff(&self, base: &str) -> Result<git2::Diff<'_>> {
        let base = self.repo.find_commit(Oid::from_str(base)?)?.tree()?;
        let head = self.repo.head()?.peel_to_commit()?.tree()?;
        let mut opts = DiffOptions::new();
        Ok(self
            .repo
            .diff_tree_to_tree(Some(&base), Some(&head), Some(&mut opts))?)
    }
}

pub fn branch_name(change_request: &str) -> String {
    format!("cr/{change_request}")
}

fn check_id(change_request: &str) -> Result<()> {
    if cms_core::preview::valid_change_request_id(change_request) {
        Ok(())
    } else {
        Err(WorktreeError::BadId(change_request.to_string()))
    }
}
