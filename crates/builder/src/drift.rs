//! The gate's `drift` step (E12-16): does each module's README, and its
//! code, still say what its `module.toml` does? The agent reads READMEs as
//! context, so a stale one misleads the next change. Warnings only: drift
//! never blocks a change.
//!
//! - every contract a module provides or subscribes to (commands, queries,
//!   events, jobs, interceptors, filters) and every object type it owns
//!   should be named in `modules/<dir>/README.md` (with or without `@N`);
//! - every command, query, event subscription, job, interceptor and filter
//!   in the manifest should have its `#[cms::…("name")]` handler in `src/`,
//!   and every handler should be declared.
//!
//! Files are read as text, never run.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::checks::Diagnostic;

/// `#[cms::command("events.rsvp@1", …)]` and its siblings.
static HANDLER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"#\[\s*cms::(command|query|on|job|filter|interceptor)\s*\(\s*"([^"]+)""#)
        .expect("regex")
});

fn warning(file: String, message: String) -> Diagnostic {
    Diagnostic {
        level: "warning".into(),
        message,
        code: Some("drift".into()),
        file: Some(file),
        ..Diagnostic::default()
    }
}

/// Reads a regular file of the checkout at `site`, at most 1 MiB; nothing on
/// the way to it may be a symlink (a committed one could point anywhere).
fn read(site: &Path, path: &Path) -> Option<String> {
    crate::preview::refuse_symlinks(site, path).ok()?;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

pub fn check(site: &Path) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(site.join("modules")) else {
        return out;
    };
    let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    dirs.sort();
    for dir in dirs {
        if std::fs::symlink_metadata(&dir).is_ok_and(|m| !m.is_dir()) {
            continue;
        }
        let Some(text) = read(site, &dir.join("module.toml")) else {
            continue;
        };
        let Ok(m) = cms_core::extension::Manifest::parse(&text) else {
            // The gate's `modules` step reports a broken manifest.
            continue;
        };
        let rel = format!(
            "modules/{}",
            dir.file_name().unwrap_or_default().to_string_lossy()
        );
        let mut contracts: Vec<(&str, String)> = Vec::new();
        contracts.extend(m.provides.commands.iter().map(|c| ("command", c.clone())));
        contracts.extend(m.provides.queries.iter().map(|c| ("query", c.clone())));
        contracts.extend(m.provides.events.iter().map(|c| ("event", c.clone())));
        contracts.extend(
            m.subscribes
                .events
                .iter()
                .map(|c| ("event subscription", c.clone())),
        );
        contracts.extend(
            m.subscribes
                .interceptors
                .iter()
                .map(|s| ("interceptor", s.name.clone())),
        );
        contracts.extend(
            m.subscribes
                .filters
                .iter()
                .map(|s| ("filter", s.name.clone())),
        );
        contracts.extend(m.jobs.keys().map(|j| ("job", j.clone())));
        let types: Vec<&String> = m.provides.object_types.iter().collect();

        // 1. The README names what the module does.
        match read(site, &dir.join("README.md")) {
            None => out.push(warning(
                format!("{rel}/README.md"),
                format!(
                    "{} has no README.md; document what it provides ({}) so the next change starts from the truth",
                    m.id,
                    contracts.iter().map(|(_, c)| c.as_str()).chain(types.iter().map(|t| t.as_str())).collect::<Vec<_>>().join(", ")
                ),
            )),
            Some(readme) => {
                for (kind, name) in &contracts {
                    let bare = name.split('@').next().unwrap_or(name);
                    if !readme.contains(bare) {
                        out.push(warning(
                            format!("{rel}/README.md"),
                            format!("the README doesn't mention the {kind} {name}"),
                        ));
                    }
                }
                for ty in &types {
                    if !readme.contains(ty.as_str()) {
                        out.push(warning(
                            format!("{rel}/README.md"),
                            format!("the README doesn't mention the object type {ty}"),
                        ));
                    }
                }
            }
        }

        // 2. Handlers in the code match the manifest.
        let mut handlers: BTreeSet<(String, String)> = BTreeSet::new();
        for entry in walkdir::WalkDir::new(dir.join("src"))
            .follow_links(false)
            .follow_root_links(false)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file() && e.path().extension().is_some_and(|x| x == "rs"))
        {
            if let Some(code) = read(site, entry.path()) {
                for c in HANDLER.captures_iter(&code) {
                    handlers.insert((c[1].to_string(), c[2].to_string()));
                }
            }
        }
        let attr = |kind: &str| match kind {
            "command" => "command",
            "query" => "query",
            "event subscription" => "on",
            "job" => "job",
            "interceptor" => "interceptor",
            "filter" => "filter",
            _ => "",
        };
        let declared: BTreeSet<(String, String)> = contracts
            .iter()
            .filter(|(kind, _)| *kind != "event")
            .map(|(kind, name)| (attr(kind).to_string(), name.clone()))
            .collect();
        for (a, name) in declared.difference(&handlers) {
            out.push(warning(
                format!("{rel}/module.toml"),
                format!(
                    "module.toml declares {name}, but src/ has no #[cms::{a}(\"{name}\")] handler"
                ),
            ));
        }
        for (a, name) in handlers.difference(&declared) {
            out.push(warning(
                format!("{rel}/src"),
                format!("src/ handles {name} (#[cms::{a}]), but module.toml doesn't declare it"),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    const MANIFEST: &str = r#"id = "events"
version = "0.1.0"
contract = "cms@1"
license = "MIT"
requires = { core = "^0.1" }
capabilities = ["objects:events.event:rw", "jobs"]
provides = { object_types = ["events.event"], commands = ["events.rsvp@1", "events.cancel@1"], queries = ["events.attendees@1"] }

[commands."events.rsvp@1"]
permission = "authenticated"
[commands."events.cancel@1"]
permission = "authenticated"
[queries."events.attendees@1"]
permission = "events.manage"
[jobs."events.send-confirmation"]
"#;

    #[test]
    fn a_readme_that_omits_a_command_drifts() {
        let site = tempfile::tempdir().unwrap();
        write(site.path(), "modules/events/module.toml", MANIFEST);
        write(
            site.path(),
            "modules/events/src/lib.rs",
            r#"#[cms::command("events.rsvp@1", permission = "authenticated")]
fn rsvp() {}
#[cms::command("events.cancel@1")]
fn cancel() {}
#[cms::query("events.attendees@1")]
fn attendees() {}
#[cms::job("events.send-confirmation")]
fn send() {}
#[cms::command("events.secret@1")]
fn secret() {}
"#,
        );
        write(
            site.path(),
            "modules/events/README.md",
            "# Events\n\nThe events.event type. `events.rsvp@1` takes a place; `events.attendees` lists them; events.send-confirmation emails.\n",
        );
        let found: Vec<String> = check(site.path()).into_iter().map(|d| d.message).collect();
        assert_eq!(
            found,
            [
                "the README doesn't mention the command events.cancel@1",
                "src/ handles events.secret@1 (#[cms::command]), but module.toml doesn't declare it",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_modules_and_files_are_not_read() {
        let site = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "module.toml", MANIFEST);
        write(
            outside.path(),
            "src/lib.rs",
            "#[cms::command(\"x.leak@1\")]\nfn x() {}\n",
        );
        std::fs::create_dir_all(site.path().join("modules")).unwrap();
        std::os::unix::fs::symlink(outside.path(), site.path().join("modules/linked")).unwrap();
        write(site.path(), "modules/real/module.toml", MANIFEST);
        std::os::unix::fs::symlink(
            outside.path().join("src"),
            site.path().join("modules/real/src"),
        )
        .unwrap();
        let found = check(site.path());
        assert!(
            found.iter().all(|d| !d.message.contains("x.leak")),
            "{found:?}"
        );
        assert!(
            found
                .iter()
                .all(|d| !d.file.as_deref().unwrap_or_default().contains("linked"))
        );
    }

    #[test]
    fn no_readme_is_one_warning_listing_what_to_document() {
        let site = tempfile::tempdir().unwrap();
        write(site.path(), "modules/events/module.toml", MANIFEST);
        let found = check(site.path());
        assert!(
            found[0].message.starts_with("events has no README.md"),
            "{found:?}"
        );
        assert!(found[0].message.contains("events.cancel@1"));
        assert!(found.iter().all(|d| d.level == "warning"));
        // No src/: every declared handler is missing.
        assert_eq!(found.len(), 5, "{found:?}");
    }
}
