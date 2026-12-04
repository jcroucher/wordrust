//! Merging an approved change request into `main` (E11-08).
//!
//! The merge is always a merge commit (never a fast-forward) whose message ends
//! with the trailers `Change-Request:`, `Agent:`, `Model:` and `Tests:`, so the
//! site's history shows who changed what, with which model, and how it was
//! tested. The commit merged must be exactly the approved commit, and it must
//! have a green checks report.

use std::collections::BTreeMap;

use git2::BranchType;

use crate::checks::ChecksReport;
use crate::worktree::{Author, SiteRepo, WorktreeError, branch_name};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trailers {
    pub change_request: String,
    /// The agent that made the change, e.g. `wordrust-agent/0.1`, or a human.
    pub agent: String,
    /// The model id, or `none` for human changes.
    pub model: String,
    /// What passed, e.g. `checks green (9 steps) at 1a2b3c4`.
    pub tests: String,
}

impl Trailers {
    pub fn format(&self) -> String {
        let one_line = |s: &str| s.replace(['\n', '\r'], " ");
        format!(
            "Change-Request: {}\nAgent: {}\nModel: {}\nTests: {}\n",
            one_line(&self.change_request),
            one_line(&self.agent),
            one_line(&self.model),
            one_line(&self.tests)
        )
    }
}

/// The trailers of a commit message: `Key: value` lines in its last paragraph.
pub fn parse_trailers(message: &str) -> BTreeMap<String, String> {
    let last = message.trim_end().rsplit("\n\n").next().unwrap_or_default();
    last.lines()
        .filter_map(|line| {
            let (k, v) = line.split_once(": ")?;
            let valid = !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            valid.then(|| (k.to_string(), v.trim().to_string()))
        })
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub enum MergeError {
    #[error(
        "the approved commit is {approved}, but cr/{change_request} is at {head}; approve the latest commit"
    )]
    ShaMismatch {
        change_request: String,
        approved: String,
        head: String,
    },
    #[error("the checks for {0} aren't green")]
    ChecksNotGreen(String),
    #[error("the checks report is for {report}, not the approved commit {approved}")]
    ChecksForOtherCommit { report: String, approved: String },
    #[error("merging conflicts with main in: {}", .0.join(", "))]
    Conflicts(Vec<String>),
    #[error("the site repo doesn't have main checked out")]
    NotOnMain,
    #[error(
        "main has moved since cr/{0} was checked, so the merge result wasn't tested; update the branch from main and run the checks again"
    )]
    Stale(String),
    #[error(
        "main moved to {found} while the merge was being written (expected {expected}); nothing was merged"
    )]
    MainMoved { expected: String, found: String },
    #[error("git: {0}")]
    Git(#[from] git2::Error),
}

/// Merges `cr/<change_request>` into `main` if it's at `approved_sha` and
/// `checks` is a green report for that commit. Returns the merge commit.
pub fn merge(
    site: &SiteRepo,
    change_request: &str,
    approved_sha: &str,
    checks: &ChecksReport,
    summary: &str,
    trailers: &Trailers,
) -> Result<String, MergeError> {
    let repo = site.repo();
    let branch = repo.find_branch(&branch_name(change_request), BranchType::Local)?;
    let head = branch.get().peel_to_commit()?;
    if head.id().to_string() != approved_sha {
        return Err(MergeError::ShaMismatch {
            change_request: change_request.to_string(),
            approved: approved_sha.to_string(),
            head: head.id().to_string(),
        });
    }
    if checks.sha != approved_sha {
        return Err(MergeError::ChecksForOtherCommit {
            report: checks.sha.clone(),
            approved: approved_sha.to_string(),
        });
    }
    if !checks.ok || checks.change_request != change_request {
        return Err(MergeError::ChecksNotGreen(approved_sha.to_string()));
    }
    if repo.head()?.name().ok() != Some("refs/heads/main") {
        return Err(MergeError::NotOnMain);
    }
    let main = repo.head()?.peel_to_commit()?;
    let mut index = repo.merge_commits(&main, &head, None)?;
    if index.has_conflicts() {
        let paths = index
            .conflicts()?
            .flatten()
            .filter_map(|c| c.our.or(c.their).or(c.ancestor))
            .map(|e| String::from_utf8_lossy(&e.path).into_owned())
            .collect();
        return Err(MergeError::Conflicts(paths));
    }
    let tree = repo.find_tree(index.write_tree_to(repo)?)?;
    // Only merge what was checked: the result must be exactly the change
    // request's tree (true when main hasn't moved, or moved only in ways that
    // don't change the merged files).
    if tree.id() != head.tree_id() {
        return Err(MergeError::Stale(change_request.to_string()));
    }
    let sig = git2::Signature::now(&Author::builder().name, &Author::builder().email)?;
    let summary = summary.lines().next().unwrap_or_default().trim();
    let message = format!(
        "Merge change request {change_request}: {summary}\n\n{}",
        trailers.format()
    );
    // Create the commit, then move main only if it's still where the merge
    // started from: a commit landing in between isn't overwritten.
    let oid = repo.commit(None, &sig, &sig, &message, &tree, &[&main, &head])?;
    let merged = oid.to_string();
    site.move_main(
        &merged,
        &main.id().to_string(),
        "builder: merge change request",
    )
    .map_err(|e| match e {
        WorktreeError::MainMoved { expected, found } => MergeError::MainMoved { expected, found },
        WorktreeError::Git(g) => MergeError::Git(g),
        other => MergeError::Git(git2::Error::from_str(&other.to_string())),
    })?;
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailers_round_trip() {
        let t = Trailers {
            change_request: "cr_1".into(),
            agent: "wordrust-agent/0.1".into(),
            model: "claude-opus-5-5".into(),
            tests: "checks green\n(9 steps)".into(),
        };
        let msg = format!("Merge change request cr_1: add events\n\n{}", t.format());
        let parsed = parse_trailers(&msg);
        assert_eq!(parsed["Change-Request"], "cr_1");
        assert_eq!(parsed["Agent"], "wordrust-agent/0.1");
        assert_eq!(parsed["Model"], "claude-opus-5-5");
        assert_eq!(
            parsed["Tests"], "checks green (9 steps)",
            "newlines can't forge trailers"
        );
    }
}
