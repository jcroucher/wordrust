//! Appearance: the themes a site can use and switching between them (E06-10).
//!
//! Switching the active theme **creates a release**, like any other change to
//! templates or tokens (`docs/ops/releases.md` §1). `cms` assembles it from
//! the live release (its modules, schemas and registry, copied as they are)
//! plus the chosen theme, seals it, opens a change request ("Switch theme to
//! …"), mints an approval token from the admin's step-up session and runs it
//! through the normal deployer. The switch is an in-process swap: no restart,
//! and the previous release stays loaded for a one-click rollback.
//!
//! Themes come from the site repo (`<data>/site/themes/<id>`, read-only to
//! `cms`) or the themes bundled with core (`themes_dir`); the site repo wins
//! when both have an id.
//!
//! **The site repo stays the source of truth** (ADR in
//! `docs/module-theme-formats.md` §4.7). `cms` can't write the repo (the
//! builder owns it), so in the same transaction that records the switch it
//! enqueues `builder.theme.commit`: the builder sets `site.toml [theme]
//! active` on `main` (vendoring a bundled theme into `themes/<id>/` from the
//! installed release) and commits it with the change request's trailers. Every
//! later builder release is built from a `main` that names the switched theme:
//! change requests opened before the switch can't merge until they're updated
//! from `main` (the merge refuses an untested tree, E11-08). A switch is
//! refused while an approved change is still merging or deploying, so no
//! release built before the commit can land after the switch.

use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::auth::step_up::require_step_up;
use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::releases::{self, DeployOptions, approval, change_requests};
use crate::state::AppState;

/// A theme the site can switch to.
#[derive(Debug, Clone, Serialize)]
pub struct AvailableTheme {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    /// `site` (the site repo) or `bundled` (shipped with core).
    pub source: &'static str,
    pub active: bool,
    #[serde(skip)]
    pub dir: PathBuf,
}

/// The parts of `theme.toml` the listing needs (the theme engine validates
/// the rest when the release loads).
#[derive(Deserialize)]
struct Meta {
    id: Option<String>,
    name: String,
    version: String,
    description: Option<String>,
}

fn is_theme_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The active theme's id, if the renderer is a theme.
pub fn active_id(state: &AppState) -> Option<String> {
    state.renderer().info().map(|i| i.id)
}

/// Every theme in the site repo and the bundled themes directory, by id.
pub fn available(state: &AppState) -> Vec<AvailableTheme> {
    let active = active_id(state);
    let mut out: Vec<AvailableTheme> = Vec::new();
    let roots = [
        (state.config.data_root().site().join("themes"), "site"),
        (state.config.themes_dir.clone(), "bundled"),
    ];
    for (root, source) in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            // Plain directories only: a symlinked theme could point anywhere.
            let plain = std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir());
            let Some(meta) = plain
                .then(|| std::fs::read_to_string(dir.join("theme.toml")).ok())
                .flatten()
                .and_then(|t| toml::from_str::<Meta>(&t).ok())
            else {
                continue;
            };
            let Some(dir_name) = dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let id = meta.id.unwrap_or_else(|| dir_name.to_string());
            if !is_theme_id(&id) || out.iter().any(|t| t.id == id) {
                continue;
            }
            out.push(AvailableTheme {
                active: active.as_deref() == Some(id.as_str()),
                id,
                name: meta.name,
                version: meta.version,
                description: meta.description,
                source,
                dir,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    out
}

/// What a switch produced.
#[derive(Debug, Clone, Serialize)]
pub struct Switched {
    pub theme: String,
    pub release_id: Uuid,
    pub change_request_id: String,
    pub commit_sha: String,
}

/// Makes `theme_id` the active theme through a release. Admins only, with a
/// fresh step-up (the approval token comes from it).
pub async fn switch(state: &AppState, user: &AuthUser, theme_id: &str) -> ApiResult<Switched> {
    if user.role != Role::Admin {
        return Err(ApiError::forbidden("Only admins can change the theme."));
    }
    require_step_up(user)?;
    release_theme(state, user.id, theme_id).await
}

/// Releases `theme_id` approved by `approver`, who has just authenticated:
/// a stepped-up admin ([`switch`]) or the install wizard's new admin.
pub(crate) async fn release_theme(
    state: &AppState,
    approver: Uuid,
    theme_id: &str,
) -> ApiResult<Switched> {
    deploys_in_flight(state).await?;
    let themes = available(state);
    let theme = themes
        .iter()
        .find(|t| t.id == theme_id)
        .ok_or_else(|| ApiError::field("theme", "There's no theme with that id."))?;
    if theme.active {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_active",
            format!("{} is already the active theme.", theme.name),
        ));
    }
    let released = release_theme_dir(
        state,
        approver,
        &format!("Switch theme to {}", theme.name),
        &theme.id,
        &theme.dir,
    )
    .await?;
    let (release_id, cr, commit) = (
        released.release_id,
        released.change_request,
        released.commit,
    );
    // The audit row and the builder's repo commit go together: a switch that
    // is live is always on its way into `site.toml`.
    let mut tx = state.pool.begin().await?;
    crate::audit::record(
        &mut *tx,
        Some(approver),
        "appearance.theme_switched",
        Some(&theme.id),
        serde_json::json!({ "release": release_id, "change_request": cr }),
    )
    .await?;
    crate::agent::enqueue_builder(
        &mut tx,
        crate::agent::JOB_THEME,
        serde_json::json!({
            "job": "theme",
            "change_request": cr,
            "theme": theme.id,
            "release": commit,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(Switched {
        theme: theme.id.clone(),
        release_id,
        change_request_id: cr,
        commit_sha: commit,
    })
}

/// A theme release `cms` built and deployed itself.
pub(crate) struct Released {
    pub release_id: Uuid,
    pub change_request: String,
    /// The release's (synthetic) commit id: its files are under
    /// `<releases>/<commit>/theme/`.
    pub commit: String,
}

/// Builds a release from the live one (its modules, schemas and registry)
/// with the theme at `theme_dir` as `theme_id`, opens the change request
/// `title` for it and deploys it, approved by `approver` (who has just
/// authenticated). Used by a theme switch and by the visual editor's
/// publish (E16a-09); the caller records the audit row and enqueues the
/// builder's repo commit.
pub(crate) async fn release_theme_dir(
    state: &AppState,
    approver: Uuid,
    title: &str,
    theme_id: &str,
    theme_dir: &Path,
) -> ApiResult<Released> {
    if state.release_loader().is_none() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "releases_unavailable",
            "This server can't deploy releases, so the theme can't be changed here.",
        ));
    }
    let live = state.active();
    let base_dir = match &live.release {
        Some(r) => Some(releases::dir(state, &r.commit)),
        None if !live.runtime.manifests().is_empty() => {
            // Local modules (`CMS_MODULES_DIR`) aren't part of any release, so
            // a release can't carry them; deploying one would unload them.
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "local_modules",
                "This server runs local modules outside a release. Change the theme with a change request instead.",
            ));
        }
        None => None,
    };
    let base_commit = live
        .release
        .as_ref()
        .map(|r| r.commit.clone())
        .unwrap_or_else(|| "boot".into());
    let commit = synthetic_commit(&base_commit, theme_id, theme_dir)?;

    // Assemble next to the releases (same filesystem), install, clean up.
    let releases_root = state.config.data_root().releases();
    let staging = releases_root.join(format!(".theme-{commit}"));
    let _ = std::fs::remove_dir_all(&staging);
    let inputs = inputs(&commit, base_dir.as_deref(), theme_dir)?;
    let assembled = cms_release::assemble(&inputs, &staging).map_err(releases::artifact_error);
    let installed = assembled.and_then(|_| releases::install_artifact(state, &staging));
    let _ = std::fs::remove_dir_all(&staging);
    let manifest = installed?;

    let cr = change_requests::create(&state.pool, title, Some(approver)).await?;
    change_requests::set_artifact(&state.pool, &cr.id, &commit, &manifest.artifact_hash()).await?;
    let minted = approval::mint_for(state, approver, &cr.id, approval::TOKEN_TTL, &[]).await?;
    let release_id = releases::deploy(
        state,
        &minted.token,
        Some(&commit),
        &DeployOptions::default(),
    )
    .await?;
    Ok(Released {
        release_id,
        change_request: cr.id,
        commit,
    })
}

/// How long an approved change may take to merge and deploy (the deployer
/// waits 30 minutes for the merge, `agent::approve_and_deploy`).
const DEPLOY_WINDOW_MINUTES: i32 = 30;

/// Refuses a switch while an approved change is merging or deploying: its
/// release was built from a `main` that names the old theme and would undo
/// the switch when it lands.
pub(crate) async fn deploys_in_flight(state: &AppState) -> ApiResult<()> {
    let busy: Option<String> = sqlx::query_scalar(
        "SELECT title FROM change_requests
          WHERE status IN ('approved', 'merged')
            AND updated_at > now() - make_interval(mins => $1)
          ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(DEPLOY_WINDOW_MINUTES)
    .fetch_optional(&state.pool)
    .await?;
    match busy {
        Some(title) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "deploy_in_progress",
            format!("“{title}” is being deployed. Switch the theme once it's live."),
        )),
        None => Ok(()),
    }
}

/// The artifact inputs: the live release's modules, schemas and registry
/// (when there is one) with `theme` in place of its theme.
fn inputs(
    commit: &str,
    base: Option<&Path>,
    theme: &Path,
) -> ApiResult<cms_release::ArtifactInputs> {
    let mut inputs = cms_release::ArtifactInputs {
        commit: commit.to_string(),
        theme_dir: Some(theme.to_path_buf()),
        ..Default::default()
    };
    let Some(base) = base else {
        return Ok(inputs);
    };
    let modules = base.join("modules");
    if modules.is_dir() {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&modules)
            .map_err(ApiError::internal)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("module.toml").is_file())
            .collect();
        dirs.sort();
        for dir in dirs {
            let id = dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string();
            inputs.modules.push(cms_release::ModuleInput {
                wasm: dir.join(format!("{id}.wasm")),
                dir,
            });
        }
    }
    let schemas = base.join("schemas");
    if schemas.is_dir() {
        inputs.schemas_dir = Some(schemas);
    }
    if let Ok(bytes) = std::fs::read(base.join("registry.json")) {
        inputs.registry_json = Some(bytes);
    }
    Ok(inputs)
}

/// A stable id for "the release `base` with theme `id` at these bytes": the
/// same switch twice gives the same artifact, which installs idempotently.
fn synthetic_commit(base: &str, id: &str, dir: &Path) -> ApiResult<String> {
    let mut h = Sha256::new();
    h.update(b"wordrust theme switch v1\0");
    h.update(base.as_bytes());
    h.update(b"\0");
    h.update(id.as_bytes());
    let mut files = Vec::new();
    collect(dir, dir, &mut files).map_err(ApiError::internal)?;
    files.sort();
    for (rel, path) in files {
        h.update(b"\0");
        h.update(rel.as_bytes());
        h.update(b"\0");
        h.update(std::fs::read(&path).map_err(ApiError::internal)?);
    }
    Ok(hex::encode(h.finalize())[..40].to_string())
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ty = entry.file_type()?;
        if ty.is_dir() {
            collect(root, &path, out)?;
        } else if ty.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, path));
        }
    }
    Ok(())
}

/// Largest theme zip an admin may upload.
pub const MAX_THEME_UPLOAD: usize = 25 * 1024 * 1024;

/// "Import a WordPress theme" (E16b-06): stores the zip and opens a change
/// request the builder converts it into (`builder.theme.import`): the
/// converted theme arrives as `themes/<id>/` with its compatibility report,
/// through the checks gate and a human approval like any outside change.
/// Admins only. Returns the change request's id.
pub async fn import_theme(
    state: &AppState,
    user: &AuthUser,
    filename: &str,
    bytes: Vec<u8>,
) -> ApiResult<String> {
    if user.role != Role::Admin {
        return Err(ApiError::forbidden("Only admins can import themes."));
    }
    if bytes.len() > MAX_THEME_UPLOAD {
        return Err(ApiError::field(
            "theme",
            format!(
                "The file is larger than {} MB.",
                MAX_THEME_UPLOAD / 1024 / 1024
            ),
        ));
    }
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err(ApiError::field("theme", "Upload the theme as a .zip file."));
    }
    let name: String = filename
        .chars()
        .filter(|c| c.is_alphanumeric() || " .-_()".contains(*c))
        .take(100)
        .collect();
    let id = change_requests::new_id();
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO change_requests (id, title, branch, created_by, source, agent, model, request)
         VALUES ($1, $2, $3, $4, 'external', 'theme import', 'none', $5)",
    )
    .bind(&id)
    .bind(format!("Import the WordPress theme {name}"))
    .bind(format!("cr/{id}"))
    .bind(user.id)
    .bind(format!("Convert the WordPress theme uploaded as {name}."))
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO theme_uploads (change_request, filename, bytes) VALUES ($1, $2, $3)")
        .bind(&id)
        .bind(&name)
        .bind(&bytes)
        .execute(&mut *tx)
        .await?;
    crate::audit::record(
        &mut *tx,
        Some(user.id),
        "appearance.theme_import",
        Some(&id),
        serde_json::json!({ "file": name, "bytes": bytes.len() }),
    )
    .await?;
    crate::agent::enqueue_builder(
        &mut tx,
        crate::agent::JOB_THEME_IMPORT,
        serde_json::json!({ "job": "theme_import", "change_request": id }),
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}
