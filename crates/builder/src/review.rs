//! What a reviewer sees before approving a change request: changed files, the
//! diff, the checks, the artifact, the preview and the **capability diff**
//! (E09c-04): capabilities a module gains or loses between the change
//! request's base and its head, so a new permission can't hide in a long diff.
//! The agent's `cr_submit` and external change requests both use [`build`].

use std::collections::{BTreeMap, BTreeSet};

use cms_core::extension::capability::Capability;
use serde_json::{Value, json};

use crate::checks::{ChecksReport, StepStatus};
use crate::worktree::CrWorktree;

/// Diffs bigger than this are cut in the review (the branch has all of it).
const MAX_PATCH: usize = 200_000;

/// One module's capability changes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CapabilityChange {
    /// The module's directory under `modules/`.
    pub dir: String,
    /// The manifest's `id` (the head's, or the base's for a removed module).
    pub module: String,
    /// `added`, `removed` or `changed`.
    pub status: &'static str,
    /// Capabilities it gains, explained.
    pub added: Vec<Value>,
    /// Capabilities it gives up.
    pub removed: Vec<String>,
    /// Set when the head's `module.toml` doesn't parse (the checks fail too).
    pub error: Option<String>,
}

fn parse(text: &str) -> Result<(Option<String>, BTreeSet<String>), String> {
    let v: toml::Value = toml::from_str(text).map_err(|e| e.message().to_string())?;
    let id = v.get("id").and_then(|i| i.as_str()).map(str::to_string);
    let caps = match v.get("capabilities") {
        None => BTreeSet::new(),
        Some(toml::Value::Array(a)) => a
            .iter()
            .map(|c| {
                c.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "capabilities must be strings".to_string())
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("capabilities must be a list".into()),
    };
    Ok((id, caps))
}

fn explain(raw: &str) -> Value {
    match Capability::describe(raw) {
        Ok(d) => json!({ "raw": raw, "label": d.label, "description": d.description }),
        Err(e) => {
            json!({ "raw": raw, "label": raw, "description": format!("Not a valid capability: {e}") })
        }
    }
}

/// Capability changes from `base` to `head` manifests (`dir → module.toml`
/// text), modules in directory order; unchanged modules are left out.
pub fn capability_diff(
    base: &BTreeMap<String, String>,
    head: &BTreeMap<String, String>,
) -> Vec<CapabilityChange> {
    let dirs: BTreeSet<&String> = base.keys().chain(head.keys()).collect();
    let mut out = Vec::new();
    for dir in dirs {
        let before = base.get(dir).map(|t| parse(t));
        let after = head.get(dir).map(|t| parse(t));
        let (old_id, old) = match &before {
            Some(Ok((id, caps))) => (id.clone(), caps.clone()),
            _ => (None, BTreeSet::new()),
        };
        let (status, new_id, new, error) = match &after {
            None => ("removed", None, BTreeSet::new(), None),
            Some(Err(e)) => ("changed", None, BTreeSet::new(), Some(e.clone())),
            Some(Ok((id, caps))) => (
                if before.is_none() { "added" } else { "changed" },
                id.clone(),
                caps.clone(),
                None,
            ),
        };
        let added: Vec<Value> = new.difference(&old).map(|c| explain(c)).collect();
        let removed: Vec<String> = if error.is_some() {
            Vec::new()
        } else {
            old.difference(&new).cloned().collect()
        };
        if added.is_empty() && removed.is_empty() && error.is_none() && status == "changed" {
            continue;
        }
        out.push(CapabilityChange {
            dir: dir.clone(),
            module: new_id.or(old_id).unwrap_or_else(|| dir.clone()),
            status,
            added,
            removed,
            error,
        });
    }
    out
}

/// A module's crate dependency the change request adds, removes or changes
/// (E12-14). A new crate needs the approval of the whole change.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DependencyChange {
    pub module: String,
    pub name: String,
    /// `added`, `removed` or `changed`.
    pub status: &'static str,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// `[dependencies]` of a module's Cargo.toml, as `name → requirement`
/// (path dependencies show as `path`).
fn dependencies(text: &str) -> BTreeMap<String, String> {
    let Ok(v) = toml::from_str::<toml::Table>(text) else {
        return BTreeMap::new();
    };
    v.get("dependencies")
        .and_then(|d| d.as_table())
        .map(|deps| {
            deps.iter()
                .map(|(name, spec)| {
                    let req = match spec {
                        toml::Value::String(s) => s.clone(),
                        toml::Value::Table(t) => t
                            .get("version")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                            .unwrap_or_else(|| "path".into()),
                        other => other.to_string(),
                    };
                    (name.clone(), req)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Dependency changes from `base` to `head` Cargo.toml files (by module dir).
pub fn dependency_diff(
    base: &BTreeMap<String, String>,
    head: &BTreeMap<String, String>,
) -> Vec<DependencyChange> {
    let mut out = Vec::new();
    let dirs: BTreeSet<&String> = base.keys().chain(head.keys()).collect();
    for dir in dirs {
        let before = base.get(dir).map(|t| dependencies(t)).unwrap_or_default();
        let after = head.get(dir).map(|t| dependencies(t)).unwrap_or_default();
        let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
        for name in names {
            let (b, a) = (before.get(name), after.get(name));
            let status = match (b, a) {
                (None, Some(_)) => "added",
                (Some(_), None) => "removed",
                (Some(x), Some(y)) if x != y => "changed",
                _ => continue,
            };
            out.push(DependencyChange {
                module: dir.clone(),
                name: name.clone(),
                status,
                before: b.cloned(),
                after: a.cloned(),
            });
        }
    }
    out
}

/// The review of `wt` at `sha` against `base`, for the change request card.
/// `notes` adds the agent's `per_file_notes` and `test_notes`.
pub fn build(
    wt: &CrWorktree,
    base: &str,
    sha: &str,
    report: &ChecksReport,
    artifact: &cms_release::Manifest,
    notes: Option<&Value>,
) -> anyhow::Result<Value> {
    let files = wt.changed_files(base)?;
    let mut patch = wt.patch(base)?;
    if patch.len() > MAX_PATCH {
        let cut = (0..=MAX_PATCH)
            .rev()
            .find(|&i| patch.is_char_boundary(i))
            .unwrap_or(0);
        patch.truncate(cut);
        patch.push_str("\n… [diff truncated]");
    }
    let capabilities = capability_diff(&wt.manifests_at(base)?, &wt.manifests_at(sha)?);
    let dependencies = dependency_diff(
        &wt.module_files_at(base, "Cargo.toml")?,
        &wt.module_files_at(sha, "Cargo.toml")?,
    );
    let needs_approval: Vec<String> = dependencies
        .iter()
        .filter(|d| d.status == "added" && d.after.as_deref() != Some("path"))
        .map(|d| {
            format!(
                "new crate: {} {}",
                d.name,
                d.after.as_deref().unwrap_or_default()
            )
        })
        .collect();
    let passed = report
        .steps
        .iter()
        .filter(|s| s.status == StepStatus::Passed)
        .count();
    Ok(json!({
        "files": files,
        "patch": patch,
        "capabilities": capabilities,
        "dependencies": dependencies,
        "needs_approval": needs_approval,
        "per_file_notes": notes.and_then(|n| n.get("per_file_notes")),
        "test_notes": notes.and_then(|n| n.get("test_notes")),
        "checks": { "sha": sha, "passed": passed, "steps": report.steps.len(), "sandbox": report.sandbox },
        "artifact": { "hash": artifact.artifact_hash(), "modules": artifact.modules },
        "preview_url": format!("/preview/{}/", wt.change_request),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(id: &str, caps: &[&str]) -> String {
        format!(
            "id = \"{id}\"\nversion = \"1.0.0\"\ncapabilities = [{}]\n",
            caps.iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    #[test]
    fn added_removed_and_new_modules_are_reported_and_unchanged_ones_left_out() {
        let base = BTreeMap::from([
            (
                "events".to_string(),
                manifest("events", &["objects:events.*:rw", "jobs"]),
            ),
            ("quiet".to_string(), manifest("quiet", &["jobs"])),
            ("old".to_string(), manifest("old", &["email:send"])),
        ]);
        let head = BTreeMap::from([
            (
                "events".to_string(),
                manifest("events", &["objects:events.*:rw", "http:api.example.com"]),
            ),
            ("quiet".to_string(), manifest("quiet", &["jobs"])),
            (
                "fresh".to_string(),
                manifest("fresh", &["objects:core.user:r"]),
            ),
        ]);
        let diff = capability_diff(&base, &head);
        let dirs: Vec<&str> = diff.iter().map(|c| c.dir.as_str()).collect();
        assert_eq!(dirs, ["events", "fresh", "old"], "quiet is unchanged");
        let events = &diff[0];
        assert_eq!(events.status, "changed");
        assert_eq!(events.added.len(), 1);
        assert_eq!(events.added[0]["raw"], "http:api.example.com");
        assert!(
            events.added[0]["description"]
                .as_str()
                .unwrap()
                .contains("web requests"),
            "{:?}",
            events.added
        );
        assert_eq!(events.removed, ["jobs"]);
        assert_eq!(diff[1].status, "added");
        assert_eq!(diff[1].added[0]["raw"], "objects:core.user:r");
        assert_eq!(diff[2].status, "removed");
        assert_eq!(diff[2].removed, ["email:send"]);
    }

    #[test]
    fn dependency_changes_are_listed() {
        let base = BTreeMap::from([(
            "events".to_string(),
            "[dependencies]\nserde = \"1\"\ncms-sdk = { path = \"../sdk\" }\n".to_string(),
        )]);
        let head = BTreeMap::from([(
            "events".to_string(),
            "[dependencies]\nserde = { version = \"1.0.200\" }\ncms-sdk = { path = \"../sdk\" }\nitoa = \"1\"\n".to_string(),
        )]);
        let d = dependency_diff(&base, &head);
        let got: Vec<(&str, &str)> = d.iter().map(|c| (c.name.as_str(), c.status)).collect();
        assert_eq!(got, [("itoa", "added"), ("serde", "changed")]);
    }

    #[test]
    fn a_broken_manifest_is_flagged_not_hidden() {
        let base = BTreeMap::from([("m".to_string(), manifest("m", &["jobs"]))]);
        let head = BTreeMap::from([("m".to_string(), "id = [".to_string())]);
        let diff = capability_diff(&base, &head);
        assert_eq!(diff.len(), 1);
        assert!(diff[0].error.is_some());
        let bad = BTreeMap::from([("m".to_string(), manifest("m", &["jobs", "root:everything"]))]);
        let diff = capability_diff(&base, &bad);
        assert_eq!(diff[0].added[0]["raw"], "root:everything");
        assert!(
            diff[0].added[0]["description"]
                .as_str()
                .unwrap()
                .starts_with("Not a valid capability")
        );
    }
}
