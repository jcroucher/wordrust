//! The `scope` step (E16a-11): a change request asked from the visual
//! editor's "Ask AI about this" may change only the selected element's files
//! (`change_requests.scope.files`). Anything else fails the gate, naming the
//! files, until the user widens the scope (`DELETE
//! /change-requests/{id}/scope`) and the checks run again.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Context;
use git2::{Oid, Repository};
use serde_json::Value;

use crate::checks::{Diagnostic, StepReport, StepStatus};

/// The paths `sha` changes since it left `main` (against their merge base,
/// so later commits on `main` don't count).
pub fn changed_paths(site: &Path, sha: &str) -> anyhow::Result<BTreeSet<String>> {
    let repo = Repository::open(site)?;
    let head = Oid::from_str(sha)?;
    let main = repo
        .find_reference("refs/heads/main")
        .context("the site repo has no main")?
        .target()
        .context("main isn't a direct reference")?;
    let base = repo.merge_base(main, head)?;
    let from = repo.find_commit(base)?.tree()?;
    let to = repo.find_commit(head)?.tree()?;
    let diff = repo.diff_tree_to_tree(Some(&from), Some(&to), None)?;
    let mut out = BTreeSet::new();
    for d in diff.deltas() {
        for f in [d.old_file(), d.new_file()] {
            if let Some(p) = f.path() {
                out.insert(p.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    Ok(out)
}

/// Judges `changed` against `scope`.
pub fn step(scope: &Value, changed: &BTreeSet<String>) -> StepReport {
    let allowed: BTreeSet<&str> = scope["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let label = scope["label"].as_str().unwrap_or("the selection");
    let outside: Vec<&String> = changed
        .iter()
        .filter(|p| !allowed.contains(p.as_str()))
        .collect();
    let diagnostics = outside
        .iter()
        .map(|p| Diagnostic {
            level: "error".into(),
            message: format!(
                "{p} is outside this change's scope ({label}). Widen the scope to allow it."
            ),
            code: Some("out_of_scope".into()),
            file: Some((*p).clone()),
            ..Diagnostic::default()
        })
        .collect();
    StepReport {
        name: "scope".into(),
        module: None,
        status: if outside.is_empty() {
            StepStatus::Passed
        } else {
            StepStatus::Failed
        },
        duration_ms: 0,
        summary: if outside.is_empty() {
            format!("Passed: only {label}'s files changed.")
        } else {
            format!("Failed: {} file(s) outside {label}.", outside.len())
        },
        diagnostics,
        log: String::new(),
    }
}
