//! The migration wizard's first steps (E14-04): `POST /migrations` (upload an
//! export; it is inventoried and gets a default plan), `GET /migrations`,
//! `GET /migrations/{id}`, `PUT /migrations/{id}/plan`,
//! `GET /migrations/{id}/preview`, and `POST /migrations/{id}/dry-run` (E14-05:
//! import into the staging schema; poll `GET /imports/{run_id}`). Admins only,
//! like imports.
//!
//! E14-13: `GET /migrations/{id}/urls` (the per-URL report, `?report=staging`
//! or `live`, filtered by `outcome`, `kind` and `q`, paged by `offset` and
//! `limit`) and `POST /migrations/{id}/commit` (import into the live site, a
//! resumable job; needs step-up).
//!
//! E14-14: `POST /migrations/{id}/delta` (multipart: a newer `wxr` of the same
//! site, optionally `uploads` and `users`): imports what changed since into the
//! live site, deleted items to the trash. Needs step-up and a finished commit.
//!
//! E14-15: `POST /migrations/rest` (`{url, user, app_password}`) reads the site
//! over the WordPress REST API instead of an uploaded export; the application
//! password is used for that read only and never stored.

use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::imports::{MAX_WXR, MAX_ZIP, check_wxr, require_admin, save_field};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::import::plan::MappingPlan;
use crate::import::{migration, sources};
use crate::objects::Actor;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/migrations",
            post(create).get(list).layer(DefaultBodyLimit::max(
                (MAX_WXR + MAX_ZIP + 1024 * 1024) as usize,
            )),
        )
        .route("/migrations/rest", post(create_from_rest))
        .route("/migrations/{id}", get(read))
        .route("/migrations/{id}/dry-run", post(dry_run))
        .route("/migrations/{id}/plan", put(save_plan))
        .route("/migrations/{id}/preview", get(preview))
        .route("/migrations/{id}/urls", get(urls))
        .route("/migrations/{id}/commit", post(commit))
        .route("/migrations/{id}/plugin-schemas", post(plugin_schemas))
        .route(
            "/migrations/{id}/delta",
            post(delta).layer(DefaultBodyLimit::max(
                (MAX_WXR + MAX_ZIP + 1024 * 1024) as usize,
            )),
        )
}

#[derive(Deserialize)]
struct UrlsQuery {
    report: Option<String>,
    outcome: Option<String>,
    kind: Option<String>,
    q: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

async fn urls(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<UrlsQuery>,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let file = match q.report.as_deref() {
        None | Some("staging") => migration::URLS_STAGING,
        Some("live") => migration::URLS_LIVE,
        Some(_) => return Err(ApiError::field("report", "Choose staging or live.")),
    };
    // 404 for a migration that doesn't exist; an empty report before the check.
    migration::get(&state, id).await?;
    let Some(saved) = migration::read_urls(&state, id, file).await else {
        return Ok(Json(
            json!({ "run_id": null, "summary": null, "total": 0, "items": [] }),
        ));
    };
    let rows = crate::import::urls::filter(
        &saved.report,
        q.outcome.as_deref().filter(|s| !s.is_empty()),
        q.kind.as_deref().filter(|s| !s.is_empty()),
        q.q.as_deref(),
    );
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let offset = q.offset.unwrap_or(0);
    let page: Vec<_> = rows.iter().skip(offset).take(limit).collect();
    Ok(Json(json!({
        "run_id": saved.run_id,
        "summary": saved.report.summary,
        "total": rows.len(),
        "items": page,
    })))
}

async fn commit(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_admin(&user)?;
    crate::auth::step_up::require_step_up(&user)?;
    let run_id = migration::start_commit(&state, Actor::from(&user), id).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "run_id": run_id }))))
}

/// Multipart fields: `wxr` (the export), `uploads` (a zip of
/// `wp-content/uploads`, optional), extracted next to the export, and `users`
/// (a database dump or CSV with password hashes, optional).
async fn create(
    user: AuthUser,
    State(state): State<AppState>,
    mut form: Multipart,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_admin(&user)?;
    let id = Uuid::now_v7();
    let dir = migration::dir(&state, id);
    let result = async {
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(ApiError::internal)?;
        let mut source = None;
        let zip = dir.join("uploads.zip");
        let mut has_zip = false;
        while let Some(mut field) = form
            .next_field()
            .await
            .map_err(|e| ApiError::bad_request(format!("Couldn't read the upload: {e}")))?
        {
            match field.name() {
                Some("wxr") => {
                    let name = field.file_name().unwrap_or_default().to_string();
                    let path = migration::export_path(&state, id);
                    if save_field(&mut field, "wxr", &path, MAX_WXR).await? > 0 {
                        source = Some(name);
                    }
                }
                Some("uploads") => {
                    has_zip = save_field(&mut field, "uploads", &zip, MAX_ZIP).await? > 0
                }
                Some("users") => {
                    save_field(
                        &mut field,
                        "users",
                        &migration::users_path(&state, id),
                        MAX_WXR,
                    )
                    .await?;
                }
                _ => {}
            }
        }
        let source =
            source.ok_or_else(|| ApiError::field("wxr", "Choose a WordPress export file."))?;
        check_wxr(&migration::export_path(&state, id)).await?;
        if has_zip {
            let out = migration::uploads_dir(&state, id);
            tokio::task::spawn_blocking(move || {
                sources::check_zip(&zip)?;
                sources::extract_zip(&zip, &out)?;
                std::fs::remove_file(&zip).map_err(|e| e.to_string())
            })
            .await
            .map_err(ApiError::internal)?
            .map_err(|m| ApiError::field("uploads", m))?;
        }
        migration::create(&state, user.id, id, &source).await
    }
    .await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_dir_all(&dir).await;
        return Err(e);
    }
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    Ok(Json(json!(migration::list(&state.pool).await?)))
}

async fn read(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    Ok(Json(migration::get(&state, id).await?))
}

/// `POST /migrations/{id}/plugin-schemas`: opens (or returns) the change
/// request adding the CPT UI types the migration found.
async fn plugin_schemas(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_admin(&user)?;
    let cr = migration::propose_schemas(&state, user.id, id).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "change_request": cr }))))
}

async fn save_plan(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(plan): Json<MappingPlan>,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let plan = migration::save_plan(&state, id, plan).await?;
    Ok(Json(json!({ "plan": plan })))
}

#[derive(Deserialize)]
struct PreviewQuery {
    post_type: Option<String>,
    wp_id: Option<u64>,
    limit: Option<usize>,
}

async fn preview(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<PreviewQuery>,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let items = migration::preview(&state, id, q.post_type, q.wp_id, q.limit.unwrap_or(5)).await?;
    Ok(Json(json!({ "items": items })))
}

async fn dry_run(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    body: Option<Json<migration::DryRunOptions>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_admin(&user)?;
    let opts = body.map(|b| b.0).unwrap_or_default();
    let run = migration::prepare_dry_run(&state, Actor::from(&user), id, opts).await?;
    let run_id = run.run_id;
    run.spawn(state);
    Ok((StatusCode::ACCEPTED, Json(json!({ "run_id": run_id }))))
}

async fn delta(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    mut form: Multipart,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_admin(&user)?;
    crate::auth::step_up::require_step_up(&user)?;
    migration::get(&state, id).await?;
    let path = migration::delta_path(&state, id);
    let zip = migration::dir(&state, id).join("uploads-delta.zip");
    let result = async {
        let mut source = None;
        let mut has_zip = false;
        while let Some(mut field) = form
            .next_field()
            .await
            .map_err(|e| ApiError::bad_request(format!("Couldn't read the upload: {e}")))?
        {
            match field.name() {
                Some("wxr") => {
                    let name = field.file_name().unwrap_or_default().to_string();
                    if save_field(&mut field, "wxr", &path, MAX_WXR).await? > 0 {
                        source = Some(name);
                    }
                }
                Some("uploads") => {
                    has_zip = save_field(&mut field, "uploads", &zip, MAX_ZIP).await? > 0
                }
                Some("users") => {
                    save_field(
                        &mut field,
                        "users",
                        &migration::users_path(&state, id),
                        MAX_WXR,
                    )
                    .await?;
                }
                _ => {}
            }
        }
        let source =
            source.ok_or_else(|| ApiError::field("wxr", "Choose the newer WordPress export."))?;
        check_wxr(&path).await?;
        if has_zip {
            let out = migration::uploads_dir(&state, id);
            let zip = zip.clone();
            tokio::task::spawn_blocking(move || {
                sources::check_zip(&zip)?;
                sources::extract_zip(&zip, &out)?;
                std::fs::remove_file(&zip).map_err(|e| e.to_string())
            })
            .await
            .map_err(ApiError::internal)?
            .map_err(|m| ApiError::field("uploads", m))?;
        }
        migration::start_delta(&state, Actor::from(&user), id, &source).await
    }
    .await;
    let _ = tokio::fs::remove_file(&path).await;
    let _ = tokio::fs::remove_file(&zip).await;
    let run_id = result?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "run_id": run_id }))))
}

#[derive(Deserialize)]
struct RestBody {
    url: String,
    user: String,
    app_password: String,
}

async fn create_from_rest(
    user: AuthUser,
    State(state): State<AppState>,
    Json(body): Json<RestBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_admin(&user)?;
    if body.user.trim().is_empty() || body.app_password.trim().is_empty() {
        return Err(ApiError::field(
            "app_password",
            "Enter the WordPress username and an application password.",
        ));
    }
    // From the web, the site must be on the public internet.
    let src = crate::import::rest::RestSource {
        site: body.url,
        user: body.user,
        app_password: body.app_password,
        allow_private: false,
    };
    let site = crate::import::rest::read_site(&src)
        .await
        .map_err(|m| ApiError::field("url", m))?;
    let id = Uuid::now_v7();
    let dir = migration::dir(&state, id);
    let result = async {
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(ApiError::internal)?;
        let path = migration::export_path(&state, id);
        let wxr = site.wxr;
        tokio::task::spawn_blocking(move || {
            let f = std::fs::File::create(&path)?;
            cms_wp::write_wxr(&wxr, f)
        })
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
        tokio::fs::write(
            dir.join("site-options.json"),
            serde_json::to_vec(&site.options).map_err(ApiError::internal)?,
        )
        .await
        .map_err(ApiError::internal)?;
        let host = url::Url::parse(&src.site)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        migration::create(&state, user.id, id, &format!("REST API: {host}")).await
    }
    .await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_dir_all(&dir).await;
        return Err(e);
    }
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}
