//! The release artifact of a merged change request (E10-01, owned by
//! `cms-release`).
//!
//! The builder assembles an **unsigned** artifact from the checked build
//! outputs into `data/releases/unsigned/<commit>/`. The deployer in `cms`
//! re-hashes it, installs it under `data/releases/<commit>/` and signs it with
//! a key the builder never sees, so the builder can't produce a deployable
//! release on its own.

use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::checks::{ChecksReport, verified_bytes};
use crate::preview::{active_theme, refuse_symlinks};

/// Where the builder leaves unsigned artifacts for the deployer.
pub fn unsigned_dir(releases: &Path, commit: &str) -> PathBuf {
    releases.join("unsigned").join(commit)
}

/// Assembles the artifact for `commit` from the change request's worktree and
/// the build outputs of its green `checks` (the merge refuses anything but the
/// checked tree, so they match `commit`). Re-running is a no-op.
pub fn build_artifact(
    releases: &Path,
    worktree: &Path,
    commit: &str,
    checks: &ChecksReport,
) -> anyhow::Result<(PathBuf, cms_release::Manifest)> {
    anyhow::ensure!(checks.ok, "the checks for {} aren't green", checks.sha);
    let out = unsigned_dir(releases, commit);
    if out.exists() {
        let manifest = cms_release::verify_unsigned(&out)
            .with_context(|| format!("existing artifact {}", out.display()))?;
        check_components(&manifest, checks)?;
        return Ok((out, manifest));
    }
    std::fs::create_dir_all(releases.join("unsigned"))?;
    // The components go in from verified bytes: the stored copy must still hash
    // to what the checks recorded. They're staged in a fresh directory so
    // nothing can swap the file between the check and the copy.
    let staging = releases
        .join("unsigned")
        .join(format!(".wasm-{}", uuid::Uuid::now_v7().simple()));
    std::fs::create_dir_all(&staging)?;
    let result = (|| {
        let mut modules = Vec::new();
        for m in &checks.modules {
            let artifact = checks
                .artifacts
                .iter()
                .find(|a| a.module == m.id)
                .with_context(|| format!("module {} has no build", m.id))?;
            let wasm = staging.join(format!("{}.wasm", m.id));
            std::fs::write(&wasm, verified_bytes(artifact)?)?;
            let dir = worktree.join("modules").join(&m.dir);
            refuse_symlinks(worktree, &dir)?;
            modules.push(cms_release::ModuleInput { dir, wasm });
        }
        let schemas = worktree.join("schemas");
        let theme_id = active_theme(worktree);
        let theme = worktree.join("themes").join(&theme_id);
        refuse_symlinks(worktree, &schemas)?;
        refuse_symlinks(worktree, &theme)?;
        // The repo is the source of truth for the theme (E06-10): a release
        // without the theme `site.toml` names would silently fall back to
        // the boot theme.
        anyhow::ensure!(
            theme.join("theme.toml").is_file(),
            "site.toml names the theme {theme_id:?}, but themes/{theme_id}/theme.toml doesn't exist"
        );
        let inputs = cms_release::ArtifactInputs {
            commit: commit.to_string(),
            modules,
            schemas_dir: schemas.is_dir().then_some(schemas),
            theme_dir: Some(theme),
            registry_json: None,
        };
        let manifest = cms_release::assemble(&inputs, &out)?;
        check_components(&manifest, checks)?;
        anyhow::Ok(manifest)
    })();
    let _ = std::fs::remove_dir_all(&staging);
    Ok((out, result?))
}

/// Every module's component in the artifact is the one the checks built.
fn check_components(manifest: &cms_release::Manifest, checks: &ChecksReport) -> anyhow::Result<()> {
    for a in &checks.artifacts {
        let key = format!("modules/{0}/{0}.wasm", a.module);
        let entry = manifest
            .files
            .get(&key)
            .with_context(|| format!("the artifact has no {key}"))?;
        anyhow::ensure!(
            entry.sha256 == a.sha256,
            "{key} in the artifact isn't the component the checks built"
        );
    }
    Ok(())
}
