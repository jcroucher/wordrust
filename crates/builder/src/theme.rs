//! Committing a theme switch to the site repo (E06-10, `builder.theme.commit`).
//!
//! Switching the theme in Appearance deploys a release at once (`cms`
//! assembles it from the live release and the theme), but the site repo is
//! the source of truth for what later releases ship: `site.toml [theme]
//! active` names the theme, and `themes/<id>/` holds it. `cms` can't write the
//! repo, so it enqueues this job; the builder makes `main` agree with the
//! switch:
//!
//! - `site.toml`'s `[theme] active` becomes the theme id (other lines and
//!   comments are kept);
//! - a theme the repo doesn't have yet (one bundled with core) is vendored into
//!   `themes/<id>/` from the installed release, i.e. the exact bytes that went
//!   live;
//! - both go into one commit on `main` with the change request's trailers.
//!
//! Change requests opened before the switch then can't merge until they're
//! updated from `main` and checked again ([`crate::merge`] refuses a tree it
//! didn't check), so no later builder release reverts the switch.
//!
//! A visual-editor publish (E16a-09) is the same job with `files`: the theme
//! files the release changed (tokens, overrides, JSON templates), copied from
//! the release into `themes/<id>/` in the same single commit.

use std::path::Path;

use anyhow::{Context, bail, ensure};
use git2::{IndexAddOption, Repository, StatusOptions};

use crate::merge::Trailers;
use crate::preview::refuse_symlinks;
use crate::worktree::{Author, SiteRepo};

/// What the job did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Committed {
    /// `main` now names the theme: the new commit.
    Commit(String),
    /// `main` already named the theme and had its files.
    Unchanged,
}

fn is_theme_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// `site.toml` with `[theme] active = "<id>"`, keeping every other line. A
/// file without a `[theme]` table gets one at the end.
pub fn set_active(site_toml: &str, id: &str) -> anyhow::Result<String> {
    ensure!(is_theme_id(id), "“{id}” isn't a theme id");
    let line = format!("active = \"{id}\"");
    let mut out: Vec<String> = Vec::new();
    let mut in_theme = false;
    let mut done = false;
    for raw in site_toml.lines() {
        let t = raw.trim();
        if t.starts_with('[') {
            if in_theme && !done {
                // `[theme]` without an `active` key: add it before the next table.
                insert_before_blank_tail(&mut out, line.clone());
                done = true;
            }
            in_theme = t == "[theme]" || t.starts_with("[theme]");
        } else if in_theme
            && !done
            && t.split('=').next().map(str::trim) == Some("active")
            && t.contains('=')
        {
            out.push(line.clone());
            done = true;
            continue;
        }
        out.push(raw.to_string());
    }
    if in_theme && !done {
        insert_before_blank_tail(&mut out, line.clone());
        done = true;
    }
    if !done {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push("[theme]".into());
        out.push(line);
    }
    let text = format!("{}\n", out.join("\n"));
    // The result must still parse and say what we meant.
    let parsed: toml::Table = toml::from_str(&text).context("site.toml after the edit")?;
    ensure!(
        parsed
            .get("theme")
            .and_then(|t| t.get("active"))
            .and_then(|a| a.as_str())
            == Some(id),
        "site.toml doesn't name {id} after the edit"
    );
    Ok(text)
}

fn insert_before_blank_tail(out: &mut Vec<String>, line: String) {
    let mut at = out.len();
    while at > 0 && out[at - 1].trim().is_empty() {
        at -= 1;
    }
    out.insert(at, line);
}

/// Makes `main` name `theme` (see the module docs). `release` is the deployed
/// release's commit id: a theme the repo lacks is copied from
/// `<releases>/<release>/theme/`.
pub fn commit(
    site: &SiteRepo,
    releases: &Path,
    change_request: &str,
    theme: &str,
    release: &str,
    files: &[String],
) -> anyhow::Result<Committed> {
    ensure!(is_theme_id(theme), "“{theme}” isn't a theme id");
    ensure!(
        !release.is_empty()
            && release.len() <= 64
            && release.chars().all(|c| c.is_ascii_hexdigit()),
        "“{release}” isn't a release commit"
    );
    let root = site.path();
    let repo = Repository::open(root)?;
    ensure!(
        repo.head()?.name().ok() == Some("refs/heads/main"),
        "the site repo doesn't have main checked out"
    );
    let mut opts = StatusOptions::new();
    opts.include_untracked(true).recurse_untracked_dirs(true);
    let dirty = repo.statuses(Some(&mut opts))?;
    if !dirty.is_empty() {
        let paths: Vec<String> = dirty
            .iter()
            .take(5)
            .filter_map(|s| s.path().ok().map(str::to_string))
            .collect();
        bail!(
            "main has uncommitted changes ({}); commit or remove them, then switch again",
            paths.join(", ")
        );
    }

    let theme_dir = root.join("themes").join(theme);
    refuse_symlinks(root, &theme_dir)?;
    let source = releases.join(release).join("theme");
    if !theme_dir.is_dir() {
        ensure!(
            source.join("theme.toml").is_file(),
            "release {release} has no theme to copy into themes/{theme}"
        );
        copy_plain(&source, &theme_dir)?;
    } else {
        for rel in files {
            ensure!(
                crate::drafts::is_draft_file(rel),
                "{rel}: a publish changes tokens.json, overrides.json and templates/*.json only"
            );
            let from = source.join(rel);
            let meta = std::fs::symlink_metadata(&from)
                .with_context(|| format!("release {release} has no theme/{rel}"))?;
            ensure!(
                meta.is_file(),
                "release {release}: theme/{rel} isn't a plain file"
            );
            let to = theme_dir.join(rel);
            // Never write through a link the repo holds.
            refuse_symlinks(root, &to)?;
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&from, &to)?;
        }
    }
    let path = root.join("site.toml");
    let before = std::fs::read_to_string(&path).unwrap_or_default();
    let after = set_active(&before, theme)?;
    if after != before {
        std::fs::write(&path, &after)?;
    }

    let mut index = repo.index()?;
    index.add_all(
        ["site.toml", &format!("themes/{theme}")],
        IndexAddOption::DEFAULT,
        None,
    )?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let parent = repo.head()?.peel_to_commit()?;
    if parent.tree_id() == tree_id {
        return Ok(Committed::Unchanged);
    }
    let tree = repo.find_tree(tree_id)?;
    let short = &release[..release.len().min(12)];
    let (subject, body, tests) = if files.is_empty() {
        (
            format!("Switch theme to {theme}"),
            "Set in Appearance; `cms` deployed it, the builder records it here.".to_string(),
            format!("theme switch, live as release {short}"),
        )
    } else {
        (
            format!("Publish design changes to {theme}"),
            format!(
                "Published from the visual editor; `cms` deployed it, the builder records it here.\n\n{}",
                files
                    .iter()
                    .map(|f| format!("themes/{theme}/{f}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            format!("visual-editor publish, live as release {short}"),
        )
    };
    let trailers = Trailers {
        change_request: change_request.to_string(),
        agent: "human".into(),
        model: "none".into(),
        tests,
    };
    let message = format!("{subject}\n\n{body}\n\n{}", trailers.format());
    let sig = git2::Signature::now(&Author::builder().name, &Author::builder().email)?;
    // Move main only if it's still at the parent (E09c-04).
    let oid = repo.commit(None, &sig, &sig, &message, &tree, &[&parent])?;
    site.move_main(
        &oid.to_string(),
        &parent.id().to_string(),
        "builder: record a theme switch",
    )?;
    Ok(Committed::Commit(oid.to_string()))
}

/// Copies the plain files under `from` to `to`; any symlink fails the copy.
fn copy_plain(from: &Path, to: &Path) -> anyhow::Result<()> {
    for entry in walkdir::WalkDir::new(from).follow_links(false) {
        let entry = entry?;
        let rel = entry.path().strip_prefix(from)?;
        let dst = to.join(rel);
        let ty = entry.file_type();
        if ty.is_symlink() {
            bail!("{} is a symlink", entry.path().display());
        } else if ty.is_dir() {
            std::fs::create_dir_all(&dst)?;
        } else {
            std::fs::copy(entry.path(), &dst)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_active_keeps_the_rest_of_the_file() {
        let src = "# Site\n[site]\nname = \"x\"\n\n[theme]\nactive = \"default\" # the theme\n\n[egress]\nallow = []\n";
        let out = set_active(src, "ledger").unwrap();
        assert_eq!(
            out,
            "# Site\n[site]\nname = \"x\"\n\n[theme]\nactive = \"ledger\"\n\n[egress]\nallow = []\n"
        );
        // Idempotent.
        assert_eq!(set_active(&out, "ledger").unwrap(), out);
    }

    #[test]
    fn set_active_adds_a_missing_key_or_table() {
        let out = set_active("[theme]\n\n[egress]\nallow = []\n", "ledger").unwrap();
        assert_eq!(
            out,
            "[theme]\nactive = \"ledger\"\n\n[egress]\nallow = []\n"
        );
        let out = set_active("[site]\nname = \"x\"\n", "ledger").unwrap();
        assert_eq!(
            out,
            "[site]\nname = \"x\"\n\n[theme]\nactive = \"ledger\"\n"
        );
        let out = set_active("", "ledger").unwrap();
        assert_eq!(out, "[theme]\nactive = \"ledger\"\n");
        // `actively` isn't `active`.
        let out = set_active("[theme]\nactively = 1\n", "ledger").unwrap();
        assert!(out.contains("actively = 1\nactive = \"ledger\""), "{out}");
    }

    #[test]
    fn set_active_refuses_odd_ids() {
        for bad in ["", "Ledger", "a\"b", "../x", "a\nb"] {
            assert!(set_active("", bad).is_err(), "{bad:?}");
        }
    }
}
