//! The visual editor's drafts and preview (M6: E16a-03, E16a-04).
//!
//! The editor edits only declared data (C7, ADR-005): `tokens.json`,
//! `overrides.json` and the JSON templates of the active theme. A draft is
//! the set of those files an admin has changed, stored per (user, theme) in
//! `theme_drafts` with the live release it started from; nothing lives only
//! in the browser (PLAN §14). The builder also commits each saved draft to
//! `drafts/<user>` in the site repo (E16a-08).
//!
//! - **Validation.** A draft is saved only if the theme loads with it
//!   ([`Renderer::draft`]): every template, setting and override is checked
//!   exactly as a release would be.
//! - **Preview.** `GET /_cms/editor/preview/<template>` renders a sample page
//!   for one of the theme's templates (the newest published item that uses
//!   it, the home page, an archive, search, the 404 page) with the admin's
//!   draft. It is `no-store` and `noindex`. Draft renderers name their assets
//!   under `/_cms/editor/asset/`, served from a small cache of recent drafts,
//!   so the live site's assets never change.
//! - **Draft commits.** Every save, discard and publish enqueues
//!   `builder.draft.commit` for the user (at most one queued): the builder
//!   commits the user's draft onto `main`'s tree at `drafts/<user id>`, or
//!   deletes the branch when there's no draft (E16a-08).
//! - **Publish** (E16a-09). With a fresh step-up, `cms` builds a release from
//!   the live one with the draft's files in its theme and deploys it, like a
//!   theme switch (`docs/module-theme-formats.md` §4.7), then enqueues
//!   `builder.theme.commit` with the edited paths: the builder copies them
//!   from the release into `themes/<id>/` on `main` in one commit. One
//!   commit, one release.
//! - **Staleness.** A draft started before the live release changed is
//!   `stale`: publishing it would overwrite whatever that release changed in
//!   the same files, so the editor shows the conflict state first.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::auth::step_up::require_step_up;
use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::objects::{self, PublicQuery};
use crate::public::{Asset, Page, Renderer, ThemeInfo};
use crate::state::AppState;

/// Where draft renderers' assets are served.
pub const ASSET_PREFIX: &str = "/_cms/editor/asset/";

/// Largest draft (all its files together).
pub const MAX_DRAFT_BYTES: usize = 1024 * 1024;

/// How many draft renderers stay loaded (one per recent draft state).
const CACHE_SIZE: usize = 8;

/// The files of a draft: path in the theme → contents.
pub type Files = BTreeMap<String, String>;

/// Recently loaded draft renderers, by content hash.
#[derive(Default)]
pub struct DraftCache {
    entries: Mutex<VecDeque<(String, Arc<dyn Renderer>)>>,
}

impl DraftCache {
    fn get(&self, key: &str) -> Option<Arc<dyn Renderer>> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let at = entries.iter().position(|(k, _)| k == key)?;
        let entry = entries.remove(at)?;
        let renderer = entry.1.clone();
        entries.push_front(entry);
        Some(renderer)
    }

    fn insert(&self, key: String, renderer: Arc<dyn Renderer>) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(k, _)| *k != key);
        entries.push_front((key, renderer));
        entries.truncate(CACHE_SIZE);
    }

    /// An asset of any loaded draft (names carry a content hash).
    fn asset(&self, name: &str) -> Option<Asset> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.iter().find_map(|(_, r)| r.asset(name))
    }
}

/// A saved draft.
#[derive(Debug, Clone, Serialize)]
pub struct Draft {
    pub theme: String,
    pub base_release: String,
    pub files: Files,
    pub revision: i32,
    pub updated_at: DateTime<Utc>,
    /// The live release changed since the draft started.
    pub stale: bool,
}

/// Admins only: the theme is the whole site's design, and publishing it is a
/// release.
pub fn require_admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "Only admins can edit the site's design.",
        ))
    }
}

/// The live release's commit, or `boot` when the site runs without one.
pub fn base_release(state: &AppState) -> String {
    state
        .active()
        .release
        .as_ref()
        .map(|r| r.commit.clone())
        .unwrap_or_else(|| "boot".into())
}

/// The active theme, or a 409 when the site has none the editor can edit.
pub fn active_theme(state: &AppState) -> ApiResult<ThemeInfo> {
    state
        .renderer()
        .info()
        .filter(|i| i.dir.is_some())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::CONFLICT,
                "no_theme",
                "This site has no theme the visual editor can edit.",
            )
        })
}

/// The declared-data files of the live theme as they are now:
/// `tokens.json`, `overrides.json` (when present) and `templates/*.json`.
pub fn live_files(theme: &ThemeInfo) -> ApiResult<Files> {
    let dir = theme
        .dir
        .as_ref()
        .ok_or_else(|| ApiError::internal("theme without a directory"))?;
    let mut files = Files::new();
    for name in ["tokens.json", "overrides.json"] {
        if let Ok(text) = std::fs::read_to_string(dir.join(name)) {
            files.insert(name.to_string(), text);
        }
    }
    let mut templates: Vec<_> = std::fs::read_dir(dir.join("templates"))
        .map_err(ApiError::internal)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    templates.sort();
    for path in templates {
        if let (Some(name), Ok(text)) = (
            path.file_name().and_then(|n| n.to_str()),
            std::fs::read_to_string(&path),
        ) {
            files.insert(format!("templates/{name}"), text);
        }
    }
    Ok(files)
}

/// The renderer for the live theme with `files` laid over it, cached by
/// content. A draft that doesn't load is a 422 on `files`.
pub fn renderer_for(state: &AppState, files: &Files) -> ApiResult<Arc<dyn Renderer>> {
    let live = state.renderer();
    if files.is_empty() {
        return Ok(live);
    }
    let mut h = Sha256::new();
    h.update(base_release(state).as_bytes());
    if let Some(dir) = live.info().and_then(|i| i.dir) {
        h.update(dir.to_string_lossy().as_bytes());
    }
    for (path, text) in files {
        h.update(b"\0");
        h.update(path.as_bytes());
        h.update(b"\0");
        h.update(text.as_bytes());
    }
    let key = hex::encode(h.finalize());
    if let Some(r) = state.editor.get(&key) {
        return Ok(r);
    }
    let renderer = live
        .draft(files, ASSET_PREFIX)
        .map_err(|e| ApiError::field("files", e))?;
    state.editor.insert(key, renderer.clone());
    Ok(renderer)
}

type Row = (String, sqlx::types::Json<Files>, i32, DateTime<Utc>);

/// `user`'s draft of the active theme, if any.
pub async fn get(state: &AppState, user: Uuid) -> ApiResult<Option<Draft>> {
    let theme = active_theme(state)?;
    let row: Option<Row> = sqlx::query_as(
        "SELECT base_release, files, revision, updated_at FROM theme_drafts
          WHERE user_id = $1 AND theme = $2",
    )
    .bind(user)
    .bind(&theme.id)
    .fetch_optional(&state.pool)
    .await?;
    let base = base_release(state);
    Ok(
        row.map(|(base_release, files, revision, updated_at)| Draft {
            stale: base_release != base,
            theme: theme.id,
            base_release,
            files: files.0,
            revision,
            updated_at,
        }),
    )
}

/// Saves `files` as `user`'s draft. Files equal to the live theme's are
/// dropped; a draft left with none is discarded (`Ok(None)`). `revision`,
/// when given, must be the stored draft's (else 409 `draft_changed`, e.g.
/// another tab saved first). The draft must load ([`renderer_for`]).
pub async fn save(
    state: &AppState,
    user: Uuid,
    mut files: Files,
    revision: Option<i32>,
) -> ApiResult<Option<Draft>> {
    let theme = active_theme(state)?;
    let live = live_files(&theme)?;
    files.retain(|path, text| live.get(path) != Some(text));
    let size: usize = files.iter().map(|(k, v)| k.len() + v.len()).sum();
    if size > MAX_DRAFT_BYTES {
        return Err(ApiError::field(
            "files",
            format!("The draft is {size} bytes; at most {MAX_DRAFT_BYTES}."),
        ));
    }
    renderer_for(state, &files)?;

    let mut tx = state.pool.begin().await?;
    let current: Option<(i32,)> = sqlx::query_as(
        "SELECT revision FROM theme_drafts WHERE user_id = $1 AND theme = $2 FOR UPDATE",
    )
    .bind(user)
    .bind(&theme.id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(expected) = revision
        && current.map(|(r,)| r) != Some(expected)
        && !(current.is_none() && expected == 0)
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "draft_changed",
            "This draft was changed somewhere else. Reload the editor to see the latest version.",
        ));
    }
    enqueue_draft_commit(&mut tx, user).await?;
    if files.is_empty() {
        sqlx::query("DELETE FROM theme_drafts WHERE user_id = $1 AND theme = $2")
            .bind(user)
            .bind(&theme.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(None);
    }
    let base = base_release(state);
    let row: Row = sqlx::query_as(
        "INSERT INTO theme_drafts (user_id, theme, base_release, files)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (user_id, theme) DO UPDATE
            SET files = EXCLUDED.files, revision = theme_drafts.revision + 1, updated_at = now()
         RETURNING base_release, files, revision, updated_at",
    )
    .bind(user)
    .bind(&theme.id)
    .bind(&base)
    .bind(sqlx::types::Json(&files))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    let (base_release, files, revision, updated_at) = row;
    Ok(Some(Draft {
        stale: base_release != base,
        theme: theme.id,
        base_release,
        files: files.0,
        revision,
        updated_at,
    }))
}

/// Throws `user`'s draft of the active theme away.
pub async fn discard(state: &AppState, user: Uuid) -> ApiResult<()> {
    let theme = active_theme(state)?;
    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM theme_drafts WHERE user_id = $1 AND theme = $2")
        .bind(user)
        .bind(&theme.id)
        .execute(&mut *tx)
        .await?;
    enqueue_draft_commit(&mut tx, user).await?;
    tx.commit().await?;
    Ok(())
}

/// Asks the builder to bring `drafts/<user>` up to date with the user's
/// draft, unless that is already queued.
pub async fn enqueue_draft_commit(conn: &mut sqlx::PgConnection, user: Uuid) -> sqlx::Result<()> {
    let payload = serde_json::json!({ "job": "draft", "user": user });
    let queued: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE name = $1 AND status = 'queued' AND payload = $2)",
    )
    .bind(crate::agent::JOB_DRAFT)
    .bind(payload.to_string().into_bytes())
    .fetch_one(&mut *conn)
    .await?;
    if !queued {
        crate::agent::enqueue_builder(conn, crate::agent::JOB_DRAFT, payload).await?;
    }
    Ok(())
}

/// What a publish produced.
#[derive(Debug, Clone, Serialize)]
pub struct Published {
    pub release_id: Uuid,
    pub change_request_id: String,
    /// The release's commit id (the builder's repo commit follows).
    pub commit_sha: String,
    /// The theme files the release changed.
    pub files: Vec<String>,
}

/// Publishes `user`'s draft as one theme release (see the module docs).
/// Admins only, with a fresh step-up; `revision` must be the stored draft's.
pub async fn publish(state: &AppState, user: &AuthUser, revision: i32) -> ApiResult<Published> {
    require_admin(user)?;
    require_step_up(user)?;
    crate::appearance::deploys_in_flight(state).await?;
    let theme = active_theme(state)?;
    let draft = get(state, user.id).await?.ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "no_draft",
            "There are no changes to publish.",
        )
    })?;
    if draft.revision != revision {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "draft_changed",
            "This draft was changed somewhere else. Reload the editor to see the latest version.",
        ));
    }
    // Still loads over the live theme (which may have changed since).
    renderer_for(state, &draft.files)?;
    let live_dir = theme
        .dir
        .clone()
        .ok_or_else(|| ApiError::internal("theme without a directory"))?;

    // The live theme with the draft's files, next to the releases.
    let staging = state
        .config
        .data_root()
        .releases()
        .join(format!(".edit-{}", Uuid::now_v7()));
    let theme_dir = staging.join("theme");
    let built = copy_theme(&live_dir, &theme_dir).and_then(|()| {
        for (path, text) in &draft.files {
            let target = theme_dir.join(path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(target, text)?;
        }
        Ok(())
    });
    let released = match built {
        Ok(()) => {
            crate::appearance::release_theme_dir(
                state,
                user.id,
                &publish_title(&draft.files),
                &theme.id,
                &theme_dir,
            )
            .await
        }
        Err(e) => Err(ApiError::internal(e)),
    };
    let _ = std::fs::remove_dir_all(&staging);
    let released = released?;

    let files: Vec<String> = draft.files.keys().cloned().collect();
    // The audit row, the repo commit and the end of the draft go together.
    let mut tx = state.pool.begin().await?;
    crate::audit::record(
        &mut *tx,
        Some(user.id),
        "appearance.design_published",
        Some(&theme.id),
        serde_json::json!({
            "release": released.release_id,
            "change_request": released.change_request,
            "files": files,
        }),
    )
    .await?;
    crate::agent::enqueue_builder(
        &mut tx,
        crate::agent::JOB_THEME,
        serde_json::json!({
            "job": "theme",
            "change_request": released.change_request,
            "theme": theme.id,
            "release": released.commit,
            "files": files,
        }),
    )
    .await?;
    sqlx::query("DELETE FROM theme_drafts WHERE user_id = $1 AND theme = $2")
        .bind(user.id)
        .bind(&theme.id)
        .execute(&mut *tx)
        .await?;
    enqueue_draft_commit(&mut tx, user.id).await?;
    tx.commit().await?;
    Ok(Published {
        release_id: released.release_id,
        change_request_id: released.change_request,
        commit_sha: released.commit,
        files,
    })
}

/// "Publish design changes: tokens, the home template".
fn publish_title(files: &Files) -> String {
    let parts: Vec<String> = files
        .keys()
        .map(|p| match p.as_str() {
            "tokens.json" => "tokens".to_string(),
            "overrides.json" => "styles".to_string(),
            other => format!(
                "the {} template",
                other
                    .trim_start_matches("templates/")
                    .trim_end_matches(".json")
            ),
        })
        .collect();
    format!("Publish design changes: {}", parts.join(", "))
}

/// Copies the plain files and directories under `from` to `to`.
fn copy_theme(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let target = to.join(entry.file_name());
        if ty.is_dir() {
            copy_theme(&entry.path(), &target)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// The editor's view of the theme with `files` laid over it, plus the live
/// files (for the publish diff).
pub fn view(state: &AppState, files: &Files) -> ApiResult<Value> {
    let theme = active_theme(state)?;
    let renderer = renderer_for(state, files)?;
    let mut view = renderer
        .editor()
        .ok_or_else(|| ApiError::internal("theme without an editor view"))?;
    view["live_files"] = serde_json::to_value(live_files(&theme)?).map_err(ApiError::internal)?;
    Ok(view)
}

/// The scope of an "Ask AI about this" request (E16a-11) for the element
/// `cms_id` in `template` of the live theme: `{theme, template, cms_id,
/// section, label, files}`. `files` are the repo paths the change may touch:
/// the section's template file and its block types', the JSON templates
/// that hold it (every template that has a part), `overrides.json` and the
/// theme stylesheet (which styles sections) [I]. A page's own section is
/// content, not theme, and has no scope (422).
pub fn scope_for(state: &AppState, template: &str, cms_id: &str) -> ApiResult<Value> {
    let theme = active_theme(state)?;
    let view = state
        .renderer()
        .editor()
        .ok_or_else(|| ApiError::internal("theme without an editor view"))?;
    let bad = || ApiError::field("scope", "That element isn't in the template.");
    let sections = view["templates"][template]["sections"]
        .as_array()
        .ok_or_else(bad)?;
    let types = view["types"]["sections"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let type_of = |kind: &str| {
        types
            .iter()
            .find(|t| t["type"] == kind)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let region = |kind: &str| {
        type_of(kind)["region"]
            .as_str()
            .unwrap_or("main")
            .to_string()
    };
    let section_id = |s: &Value| {
        let kind = s["type"].as_str().unwrap_or_default();
        let id = s["id"].as_str().unwrap_or_default();
        if region(kind) == "main" {
            format!("{template}/{id}")
        } else {
            format!("part/{id}")
        }
    };
    let (section, block) = sections
        .iter()
        .find_map(|s| {
            let sid = section_id(s);
            if sid == cms_id {
                return Some((s.clone(), None));
            }
            s["blocks"].as_array().into_iter().flatten().find_map(|b| {
                (format!("{sid}/{}", b["id"].as_str().unwrap_or_default()) == cms_id)
                    .then(|| (s.clone(), Some(b.clone())))
            })
        })
        .ok_or_else(bad)?;
    let kind = section["type"].as_str().unwrap_or_default().to_string();
    let def = type_of(&kind);
    let base = format!("themes/{}", theme.id);
    let mut files = vec![format!("{base}/sections/{kind}.jinja")];
    for b in def["blocks"]["allowed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        files.push(format!("{base}/blocks/{b}.jinja"));
    }
    // The templates that have this section (a part is in several).
    let names: Vec<String> = if region(&kind) == "main" {
        vec![template.to_string()]
    } else {
        view["templates"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, t)| {
                t["sections"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|s| s["id"] == section["id"] && s["type"] == section["type"])
            })
            .map(|(name, _)| name.clone())
            .collect()
    };
    for name in names {
        files.push(format!("{base}/templates/{name}.json"));
    }
    files.push(format!("{base}/overrides.json"));
    files.push(format!("{base}/assets/theme.css"));
    files.sort();
    files.dedup();
    let mut label = def["name"].as_str().unwrap_or(&kind).to_string();
    if let Some(b) = &block {
        let block_type = b["type"].as_str().unwrap_or_default();
        let name = view["types"]["blocks"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| t["type"] == block_type)
            .and_then(|t| t["name"].as_str())
            .unwrap_or(block_type);
        label = format!("{label} › {name}");
    }
    Ok(serde_json::json!({
        "theme": theme.id,
        "template": template,
        "cms_id": cms_id,
        "section": kind,
        "label": label,
        "files": files,
    }))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/_cms/editor/preview/{template}",
            axum::routing::get(preview),
        )
        .route("/_cms/editor/asset/{name}", axum::routing::get(asset))
}

/// The page a template is previewed with: the newest published item that
/// renders with it, or the page it is for. `None` when the site has nothing
/// to show it with yet.
async fn sample(
    state: &AppState,
    renderer: &dyn Renderer,
    template: &str,
) -> ApiResult<Option<Page>> {
    Ok(Some(match template {
        "home" => Page::Home { page: 1 },
        "404" => Page::NotFound {
            path: "/no-such-page".into(),
        },
        "search" => Page::Search {
            query: String::new(),
            page: 1,
        },
        "archive" => {
            let mut term = None;
            for taxonomy in ["core.category", "core.tag"] {
                if let Some(t) = crate::terms::list(&state.pool, taxonomy)
                    .await?
                    .into_iter()
                    .next()
                {
                    term = Some((taxonomy, t));
                    break;
                }
            }
            match term {
                Some((taxonomy, term)) => Page::Archive {
                    taxonomy: taxonomy.to_string(),
                    term,
                    page: 1,
                },
                None => return Ok(None),
            }
        }
        name => {
            // `<base>[.<variant>]`: an item of the type whose id ends in
            // `<base>` (`page` → `core.page`), shown with that variant.
            let (base, variant) = name.split_once('.').unwrap_or((name, "default"));
            let types = state.types();
            let Some(ty) = types
                .content_types()
                .find(|t| t.id.rsplit('.').next() == Some(base))
                .or_else(|| {
                    (base == "page")
                        .then(|| types.content("core.page"))
                        .flatten()
                })
            else {
                return Ok(None);
            };
            if !renderer.templates(&ty.id).iter().any(|t| t == variant) {
                return Ok(None);
            }
            let query = PublicQuery {
                term: None,
                term_children: false,
                limit: 1,
                offset: 0,
            };
            let Some(mut object) = objects::list_public(state, &ty.id, &query)
                .await?
                .into_iter()
                .next()
            else {
                return Ok(None);
            };
            object["template"] = Value::from(variant);
            Page::Object {
                type_id: ty.id.clone(),
                object,
            }
        }
    }))
}

async fn preview(
    user: AuthUser,
    State(state): State<AppState>,
    Path(template): Path<String>,
) -> Response {
    let mut res = match render_preview(&state, &user, &template).await {
        Ok(r) => r,
        Err(e) => e.into_response(),
    };
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    res
}

async fn render_preview(state: &AppState, user: &AuthUser, template: &str) -> ApiResult<Response> {
    require_admin(user)?;
    let files = get(state, user.id)
        .await?
        .map(|d| d.files)
        .unwrap_or_default();
    let renderer = renderer_for(state, &files)?;
    match sample(state, renderer.as_ref(), template).await? {
        Some(page) => renderer.render(state, page).await,
        None => Ok((
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            format!(
                "<!doctype html><html lang=\"en\"><title>No preview</title><body><p>Nothing published uses the {} template yet, so it can't be previewed.</p></body></html>",
                crate::public::escape(template)
            ),
        )
            .into_response()),
    }
}

async fn asset(
    user: AuthUser,
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Response {
    if require_admin(&user).is_err() {
        return StatusCode::NOT_FOUND.into_response();
    }
    match state
        .editor
        .asset(&name)
        .or_else(|| state.renderer().asset(&name))
    {
        Some(a) => (
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(a.content_type),
                ),
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("private, max-age=3600"),
                ),
            ],
            a.bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
