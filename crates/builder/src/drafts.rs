//! Visual-editor drafts on `drafts/<user>` branches (E16a-08).
//!
//! `cms` stores each admin's draft in `theme_drafts` and can't write the
//! repo, so after every save, discard and publish it enqueues
//! `builder.draft.commit`. The builder makes `refs/heads/drafts/<user id>` a
//! single commit on top of `main` whose tree is `main`'s with the draft's
//! files at `themes/<theme>/…`, or deletes the branch when the user has no
//! draft. Drafts are then in the site repo, its snapshots and its backups,
//! never only in the browser (PLAN §14), and survive a rebuild with
//! everything else under `data/`.
//!
//! Only declared-data files can be written (`tokens.json`, `overrides.json`,
//! `templates/*.json`): the same rule `cms` applies when it saves a draft.

use std::collections::BTreeMap;

use anyhow::{Context, ensure};
use git2::{FileMode, Repository};
use uuid::Uuid;

use crate::worktree::{Author, SiteRepo};

/// What the job did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The branch now points at this commit.
    Committed(String),
    /// The branch already held this draft on the current `main`.
    Unchanged,
    /// The user has no draft any more; the branch was deleted.
    Deleted,
    /// No draft and no branch.
    Nothing,
}

/// The draft branch of `user`.
pub fn branch(user: Uuid) -> String {
    format!("refs/heads/drafts/{user}")
}

fn is_theme_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A path a draft may hold (relative to the theme).
pub fn is_draft_file(rel: &str) -> bool {
    rel == "tokens.json"
        || rel == "overrides.json"
        || rel
            .strip_prefix("templates/")
            .and_then(|n| n.strip_suffix(".json"))
            .is_some_and(|n| {
                !n.is_empty()
                    && n.len() <= 64
                    && !n.starts_with('.')
                    && n.chars().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.')
                    })
            })
}

/// Makes `drafts/<user>` hold `drafts` (theme id → files) on top of `main`.
pub fn commit(
    site: &SiteRepo,
    user: Uuid,
    drafts: &[(String, BTreeMap<String, String>)],
) -> anyhow::Result<Outcome> {
    let repo = Repository::open(site.path())?;
    let name = branch(user);
    let existing = repo.find_reference(&name).ok();
    if drafts.iter().all(|(_, files)| files.is_empty()) {
        return Ok(match existing {
            Some(mut r) => {
                r.delete().with_context(|| format!("deleting {name}"))?;
                Outcome::Deleted
            }
            None => Outcome::Nothing,
        });
    }
    let main = repo
        .find_reference("refs/heads/main")
        .context("the site repo has no main")?
        .peel_to_commit()?;
    let mut update = git2::build::TreeUpdateBuilder::new();
    let mut paths = Vec::new();
    for (theme, files) in drafts {
        ensure!(is_theme_id(theme), "“{theme}” isn't a theme id");
        for (rel, text) in files {
            ensure!(
                is_draft_file(rel),
                "{rel}: a draft holds tokens.json, overrides.json and templates/*.json only"
            );
            let blob = repo.blob(text.as_bytes())?;
            let path = format!("themes/{theme}/{rel}");
            update.upsert(&path, blob, FileMode::Blob);
            paths.push(path);
        }
    }
    let tree_id = update.create_updated(&repo, &main.tree()?)?;
    if let Some(tip) = existing.as_ref().and_then(|r| r.peel_to_commit().ok())
        && tip.tree_id() == tree_id
        && tip.parent_ids().collect::<Vec<_>>() == [main.id()]
    {
        return Ok(Outcome::Unchanged);
    }
    let tree = repo.find_tree(tree_id)?;
    let message = format!(
        "Visual-editor draft\n\nUnpublished design changes, saved from the editor. Not part of main.\n\n{}\n\nDraft-Of: {user}\nBase: {}",
        paths.join("\n"),
        main.id()
    );
    let author = Author::builder();
    let sig = git2::Signature::now(&author.name, &author.email)?;
    let oid = repo.commit(None, &sig, &sig, &message, &tree, &[&main])?;
    repo.reference(&name, oid, true, "builder: visual-editor draft")?;
    Ok(Outcome::Committed(oid.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_declared_data_files() {
        for ok in [
            "tokens.json",
            "overrides.json",
            "templates/home.json",
            "templates/page.full-width.json",
        ] {
            assert!(is_draft_file(ok), "{ok}");
        }
        for bad in [
            "sections/hero.jinja",
            "templates/../site.toml",
            "templates/.json",
            "templates/Home.json",
            "theme.toml",
            "/tokens.json",
        ] {
            assert!(!is_draft_file(bad), "{bad}");
        }
    }
}
