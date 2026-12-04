//! The override-survival contract (E16a-10, C7, DoD 6.1): a change request
//! that regenerates a theme's sections must keep what the visual editor
//! saved working.
//!
//! The visual editor and the agent edit different things (ADR-005): the
//! editor writes declared data (templates' settings, tokens,
//! `overrides.json`), the agent writes template source. That only holds if a
//! regenerated section keeps its contract. For every theme in both `main`
//! and the change request, the `theme-contract` step checks:
//!
//! - every section and block `main` has still exists, unless no template
//!   uses it any more;
//! - each keeps its setting keys and their types, or declares the rename in
//!   front-matter (`[migrate] old = "new"`);
//! - each section keeps its allowed block types;
//! - a section or block that emitted `data-cms-id="{{ section.cms_id }}"`
//!   (`block.cms_id`) still does, so its overrides still find it;
//! - the theme still loads (templates' saved settings validate against the
//!   new schemas), and no override that matched an element on `main` is left
//!   orphaned.
//!
//! The builder reads and compiles the templates (as the release would) but
//! never renders them: nothing in the repo runs here.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

use cms_theme::section::{SectionSchema, split_front_matter};
use cms_theme::theme::Theme;
use regex::Regex;

use crate::checks::{Diagnostic, StepReport, StepStatus};

/// Runs the check for `worktree` against `main`'s checkout `base`.
pub fn step(worktree: &Path, base: &Path) -> StepReport {
    let started = Instant::now();
    let diagnostics = check(worktree, base);
    let errors = diagnostics.iter().filter(|d| d.level == "error").count();
    StepReport {
        name: "theme-contract".into(),
        module: None,
        status: if errors == 0 {
            StepStatus::Passed
        } else {
            StepStatus::Failed
        },
        duration_ms: started.elapsed().as_millis() as u64,
        summary: if errors == 0 {
            "Passed: visual settings and overrides still apply.".into()
        } else {
            format!("Failed: {errors} change(s) would break what the visual editor saved.")
        },
        diagnostics,
        log: String::new(),
    }
}

fn error(file: String, message: String) -> Diagnostic {
    Diagnostic {
        level: "error".into(),
        message,
        code: Some("theme_contract".into()),
        file: Some(file),
        ..Diagnostic::default()
    }
}

/// Every problem, for every theme both trees have.
pub fn check(worktree: &Path, base: &Path) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(base.join("themes")) else {
        return out;
    };
    let mut themes: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().join("theme.toml").is_file())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect();
    themes.sort();
    for id in themes {
        let old = base.join("themes").join(&id);
        let new = worktree.join("themes").join(&id);
        // A change request controls its tree: a symlink could make the
        // builder read (and report) files outside the repo. Refuse them
        // before reading anything.
        if let Some(link) = symlink_in(worktree, &new).or_else(|| symlink_in(base, &old)) {
            out.push(error(
                format!("themes/{id}"),
                format!("{link} is a symlink; themes hold plain files only."),
            ));
            continue;
        }
        if !new.join("theme.toml").is_file() {
            continue; // Removing a whole theme isn't an edit of one.
        }
        check_theme(&id, &old, &new, &mut out);
    }
    out
}

fn check_theme(id: &str, old: &Path, new: &Path, out: &mut Vec<Diagnostic>) {
    let rel = |kind: &str, name: &str| format!("themes/{id}/{kind}/{name}.jinja");
    let old_theme = Theme::load(old).ok();
    // Types the templates use on main: a section nobody uses may go.
    let used: BTreeSet<String> = old_theme
        .as_ref()
        .map(|t| {
            t.template_sources()
                .values()
                .flat_map(|tpl| tpl["sections"].as_array().cloned().unwrap_or_default())
                .flat_map(|s| {
                    let mut kinds = vec![s["type"].as_str().unwrap_or_default().to_string()];
                    for b in s["blocks"].as_array().into_iter().flatten() {
                        kinds.push(format!("block:{}", b["type"].as_str().unwrap_or_default()));
                    }
                    kinds
                })
                .collect()
        })
        .unwrap_or_default();

    for (kind, var) in [("sections", "section"), ("blocks", "block")] {
        for (name, old_src) in jinja_files(&old.join(kind)) {
            let file = rel(kind, &name);
            let key = if kind == "blocks" {
                format!("block:{name}")
            } else {
                name.clone()
            };
            let Ok((old_schema, old_body)) = split_front_matter(&old_src) else {
                continue; // It didn't load on main either.
            };
            let Ok(new_src) = std::fs::read_to_string(new.join(kind).join(format!("{name}.jinja")))
            else {
                if used.contains(&key) {
                    out.push(error(
                        file,
                        format!(
                            "“{}” was removed, but templates on main use it.",
                            old_schema.name
                        ),
                    ));
                }
                continue;
            };
            let (new_schema, new_body) = match split_front_matter(&new_src) {
                Ok(v) => v,
                Err(e) => {
                    out.push(error(file, format!("The front-matter doesn't parse: {e}")));
                    continue;
                }
            };
            compare(&file, &old_schema, &new_schema, out);
            if emits_id(old_body, var) && !emits_id(new_body, var) {
                out.push(error(
                    file,
                    format!(
                        "It no longer renders data-cms-id=\"{{{{ {var}.cms_id }}}}\", so visual overrides can't find it. Keep the attribute on the same element."
                    ),
                ));
            }
        }
    }

    match Theme::load(new) {
        Err(e) => out.push(error(
            format!("themes/{id}"),
            format!("The theme no longer loads: {e:#}"),
        )),
        Ok(theme) => {
            let before: BTreeSet<String> = old_theme
                .as_ref()
                .map(|t| t.orphaned_overrides().into_iter().collect())
                .unwrap_or_default();
            for orphan in theme.orphaned_overrides() {
                if !before.contains(&orphan) {
                    out.push(error(
                        format!("themes/{id}/overrides.json"),
                        format!(
                            "Styles saved for {orphan} no longer match any element: keep that section's id, or remove its overrides in the same change."
                        ),
                    ));
                }
            }
        }
    }
}

/// Settings kept (or migrated), with the same types; blocks kept.
fn compare(file: &str, old: &SectionSchema, new: &SectionSchema, out: &mut Vec<Diagnostic>) {
    for (key, def) in &old.settings {
        match new.settings.get(key) {
            Some(d) if d.kind != def.kind => out.push(error(
                file.to_string(),
                format!(
                    "Setting “{key}” changed from {} to {}: values saved in the visual editor wouldn't fit. Add a new setting and migrate to it instead.",
                    def.kind, d.kind
                ),
            )),
            Some(_) => {}
            None => match new.migrate.get(key) {
                Some(to) if new.settings.get(to).is_some_and(|d| d.kind == def.kind) => {}
                Some(to) => out.push(error(
                    file.to_string(),
                    format!("Setting “{key}” migrates to “{to}”, which isn't a {} setting.", def.kind),
                )),
                None => out.push(error(
                    file.to_string(),
                    format!(
                        "Setting “{key}” was removed: the visual editor's saved values would be lost. Keep it, or declare [migrate] {key} = \"<new key>\"."
                    ),
                )),
            },
        }
    }
    for block in &old.blocks.allowed {
        if !new.blocks.allowed.contains(block) {
            out.push(error(
                file.to_string(),
                format!("Block type “{block}” is no longer allowed, so saved blocks of it would be dropped."),
            ));
        }
    }
}

/// Whether a template body puts `data-cms-id="{{ <var>.cms_id }}"` on an element.
fn emits_id(body: &str, var: &str) -> bool {
    Regex::new(&format!(
        r#"data-cms-id="\{{\{{-?\s*{var}\.cms_id\s*-?\}}\}}""#
    ))
    .is_ok_and(|re| re.is_match(body))
}

/// The first symlink at or under `dir` (or on the way to it from `root`),
/// relative to `root`.
fn symlink_in(root: &Path, dir: &Path) -> Option<String> {
    let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).display().to_string();
    if crate::preview::refuse_symlinks(root, dir).is_err() {
        return Some(rel(dir));
    }
    walkdir::WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .flatten()
        .find(|e| e.path_is_symlink())
        .map(|e| rel(e.path()))
}

fn jinja_files(dir: &Path) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jinja"))
        .filter_map(|p| {
            let name = p.file_stem()?.to_str()?.to_string();
            Some((name, std::fs::read_to_string(&p).ok()?))
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_id_attribute() {
        assert!(emits_id(
            r#"<section class="x" data-cms-id="{{ section.cms_id }}">"#,
            "section"
        ));
        assert!(emits_id(r#"<li data-cms-id="{{block.cms_id}}">"#, "block"));
        assert!(!emits_id(
            r#"<section data-cms-id="{{ section.id }}">"#,
            "section"
        ));
        assert!(!emits_id(r#"<section>"#, "section"));
    }
}
