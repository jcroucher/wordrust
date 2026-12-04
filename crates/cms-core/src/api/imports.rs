//! `POST /imports/wxr`, `GET /imports`, `GET /imports/{id}`. Admins only: an
//! import creates users and can overwrite content.

use std::path::Path as FsPath;

use axum::extract::{DefaultBodyLimit, Multipart, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::import::{self, Input, Options, Uploads, UsersSource, sources};
use crate::objects::Actor;
use crate::state::AppState;

/// Largest WXR file accepted.
pub(super) const MAX_WXR: u64 = 256 * 1024 * 1024;
/// Largest uploads zip accepted.
pub(super) const MAX_ZIP: u64 = 2 * 1024 * 1024 * 1024;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/imports/wxr",
            post(start).layer(DefaultBodyLimit::max(
                (MAX_WXR + MAX_ZIP + 1024 * 1024) as usize,
            )),
        )
        .route("/imports", get(list))
        .route("/imports/{id}", get(read))
}

pub(super) fn require_admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "Only administrators can import content.",
        ))
    }
}

/// Multipart fields: `wxr` (the export, required), `uploads` (a zip of
/// `wp-content/uploads`, optional), `users` (a database dump or CSV with
/// password hashes, optional), `fetch_media` and `overwrite` (`"true"`).
async fn start(
    user: AuthUser,
    State(state): State<AppState>,
    form: Multipart,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_admin(&user)?;
    let run_id = Uuid::now_v7();
    let dir = import::work_dir(&state, run_id);
    let (input, source) = match receive(&dir, form).await {
        Ok(received) => received,
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            return Err(e);
        }
    };
    if let Err(e) = import::create_run(&state.pool, run_id, user.id, &source, &input.options).await
    {
        let _ = tokio::fs::remove_dir_all(&dir).await;
        return Err(e.into());
    }
    import::spawn(state.clone(), Actor::from(&user), run_id, input);
    Ok((StatusCode::ACCEPTED, Json(json!({ "run_id": run_id }))))
}

/// Streams the form to `dir` (never all in memory) and checks it.
async fn receive(dir: &FsPath, mut form: Multipart) -> ApiResult<(Input, String)> {
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(ApiError::internal)?;
    let mut options = Options::default();
    let mut wxr_name = None;
    let mut zip = false;
    let mut users = false;
    while let Some(mut field) = form
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Couldn't read the upload: {e}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "users" => {
                if save_field(&mut field, "users", &dir.join("users.dat"), MAX_WXR).await? > 0 {
                    users = true;
                }
            }
            "wxr" | "uploads" => {
                let (target, max) = if name == "wxr" {
                    (dir.join("export.xml"), MAX_WXR)
                } else {
                    (dir.join("uploads.zip"), MAX_ZIP)
                };
                let filename = field.file_name().unwrap_or_default().to_string();
                let written = save_field(&mut field, &name, &target, max).await?;
                if written == 0 {
                    // An empty optional file input: ignore it.
                    let _ = tokio::fs::remove_file(&target).await;
                    if name == "wxr" {
                        return Err(ApiError::field("wxr", "Choose a WordPress export file."));
                    }
                    continue;
                }
                if name == "wxr" {
                    wxr_name = Some(filename);
                } else {
                    zip = true;
                }
            }
            "fetch_media" | "overwrite" => {
                let text = field.text().await.unwrap_or_default();
                let on = matches!(text.trim(), "true" | "1" | "on" | "yes");
                if name == "fetch_media" {
                    options.fetch_media = on;
                } else {
                    options.overwrite = on;
                }
            }
            _ => {}
        }
    }
    let Some(wxr_name) = wxr_name else {
        return Err(ApiError::field("wxr", "Choose a WordPress export file."));
    };
    check_wxr(&dir.join("export.xml")).await?;
    if zip {
        let path = dir.join("uploads.zip");
        tokio::task::spawn_blocking(move || sources::check_zip(&path))
            .await
            .map_err(ApiError::internal)?
            .map_err(|m| ApiError::field("uploads", m))?;
    }
    // Of a users dump, keep only the accounts (and the few site options the
    // import uses), not the whole database, for as long as the run lasts.
    // What the plugin importers need (E16c) is read from it first.
    let (users, wp_options, plugins) = if users {
        let path = dir.join("users.dat");
        tokio::task::spawn_blocking(move || {
            let src = UsersSource::detect(&path).map_err(ApiError::internal)?;
            let plugins = match &src {
                UsersSource::Dump(p) => {
                    Some(crate::import::plugins::Found::read_file(p).map_err(|e| {
                        ApiError::field("users", format!("The database dump can't be read: {e}."))
                    })?)
                    .filter(|f| !f.is_empty())
                }
                UsersSource::Csv(_) => None,
            };
            let options = src.options();
            let list = src.read().map_err(|m| ApiError::field("users", m))?;
            crate::import::migration::keep_only_accounts(&path, &list)
                .map_err(ApiError::internal)?;
            let src = UsersSource::detect(&path).map_err(ApiError::internal)?;
            Ok::<_, ApiError>((Some(src), Some(options), plugins))
        })
        .await
        .map_err(ApiError::internal)??
    } else {
        (None, None, None)
    };
    let input = Input {
        wxr: dir.join("export.xml"),
        uploads: zip.then(|| Uploads::Zip(dir.join("uploads.zip"))),
        options,
        plan: None,
        users,
        wp_options,
        plugins,
    };
    Ok((input, wxr_name))
}

/// Streams one multipart file to `target`, refusing more than `max` bytes.
/// Returns the bytes written.
pub(super) async fn save_field(
    field: &mut axum::extract::multipart::Field<'_>,
    name: &str,
    target: &FsPath,
    max: u64,
) -> ApiResult<u64> {
    // Owner-only: an export, an uploads zip or a users dump is private until
    // it's processed (a dump holds password hashes).
    let mut opts = tokio::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut out = opts.open(target).await.map_err(ApiError::internal)?;
    let mut written = 0u64;
    while let Some(chunk) = field
        .chunk()
        .await
        .map_err(|e| ApiError::bad_request(format!("Upload interrupted: {e}")))?
    {
        written += chunk.len() as u64;
        if written > max {
            return Err(ApiError::field(
                name,
                format!("That file is larger than {} MB.", max / 1024 / 1024),
            ));
        }
        out.write_all(&chunk).await.map_err(ApiError::internal)?;
    }
    out.flush().await.map_err(ApiError::internal)?;
    Ok(written)
}

/// A quick look before queueing, so an obviously wrong file fails at once.
pub(super) async fn check_wxr(path: &FsPath) -> ApiResult<()> {
    let mut head = vec![0u8; 64 * 1024];
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(ApiError::internal)?;
    let n = tokio::io::AsyncReadExt::read(&mut file, &mut head)
        .await
        .map_err(ApiError::internal)?;
    let text = String::from_utf8_lossy(&head[..n]);
    if text.contains("<rss") && text.contains("wordpress.org/export/") {
        Ok(())
    } else {
        Err(ApiError::field(
            "wxr",
            "That isn't a WordPress export. In WordPress, use Tools → Export → All content.",
        ))
    }
}

async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    Ok(Json(json!(import::list_runs(&state.pool).await?)))
}

async fn read(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    import::get_run(&state.pool, id)
        .await?
        .map(Json)
        .ok_or_else(ApiError::not_found)
}
