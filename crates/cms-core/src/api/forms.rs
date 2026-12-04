//! `/forms` and `/form-submissions` (E16c-06). Editors and admins only:
//! submissions are personal data.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::JsonBody;
use crate::audit;
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::forms::{self, FormInput, Of};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/forms", get(list).post(create))
        .route("/forms/{id}", get(show).put(update).delete(remove))
        .route("/form-submissions", get(submissions))
        .route("/form-submissions/{id}", delete(remove_submission))
        .route("/form-submissions/{id}/files/{field}", get(download))
}

fn require_editor(user: &AuthUser) -> ApiResult<()> {
    if user.role.can_manage_terms() {
        Ok(())
    } else {
        Err(ApiError::forbidden("You can't manage forms."))
    }
}

fn input(body: serde_json::Map<String, Value>) -> ApiResult<FormInput> {
    serde_json::from_value(Value::Object(body))
        .map_err(|e| ApiError::bad_request(format!("Invalid form: {e}")))
}

async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    require_editor(&user)?;
    let items: Vec<Value> = forms::list(&state.pool)
        .await?
        .into_iter()
        .map(|(f, n)| {
            let mut v = json!(f);
            v["submissions"] = json!(n);
            v
        })
        .collect();
    let orphans: i64 =
        sqlx::query_scalar("SELECT count(*) FROM form_submissions WHERE form_id IS NULL")
            .fetch_one(&state.pool)
            .await?;
    Ok(Json(
        json!({ "items": items, "unfiled_submissions": orphans }),
    ))
}

async fn show(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    require_editor(&user)?;
    let form = forms::find(&state.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(json!(form)))
}

/// Body: `{ slug, title, fields?, submit_label?, mail?, messages?, retention_days? }`.
async fn create(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_editor(&user)?;
    let f = input(body)?;
    let mut tx = state.pool.begin().await?;
    let saved = forms::save(&mut tx, None, &f).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "form.create",
        Some(&saved.slug),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!(saved))))
}

/// Replaces a form; the body is the whole form, as for create.
async fn update(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    require_editor(&user)?;
    let f = input(body)?;
    let mut tx = state.pool.begin().await?;
    let saved = forms::save(&mut tx, Some(id), &f).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "form.update",
        Some(&saved.slug),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!(saved)))
}

async fn remove(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    require_editor(&user)?;
    let mut tx = state.pool.begin().await?;
    let f = forms::delete(&mut tx, id).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "form.delete",
        Some(&f.slug),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A file sent with a submission, as a download: never shown inline, so a
/// visitor's HTML or SVG can't run on the admin's origin.
async fn download(
    user: AuthUser,
    State(state): State<AppState>,
    Path((id, field)): Path<(Uuid, String)>,
) -> ApiResult<Response> {
    require_editor(&user)?;
    let s = forms::find_submission(&state.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let (name, bytes) = forms::read_file(&state, &s, &field).await?;
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
    let disposition = format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}");
    let mut res = bytes.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition).map_err(ApiError::internal)?,
    );
    Ok(res)
}

#[derive(Deserialize)]
struct SubmissionsQuery {
    /// A form id, or `none` for imported messages without a form.
    form: String,
    #[serde(default = "fifty")]
    limit: i64,
    #[serde(default)]
    offset: i64,
}

fn fifty() -> i64 {
    50
}

/// `GET /form-submissions?form=<id>|none&limit=&offset=`, newest first.
async fn submissions(
    user: AuthUser,
    State(state): State<AppState>,
    Query(q): Query<SubmissionsQuery>,
) -> ApiResult<Json<Value>> {
    require_editor(&user)?;
    let of = if q.form == "none" {
        Of::NoForm
    } else {
        Of::Form(
            q.form
                .parse()
                .map_err(|_| ApiError::bad_request("form must be a form id or none"))?,
        )
    };
    let (items, total) = forms::submissions(&state.pool, of, q.limit, q.offset).await?;
    Ok(Json(json!({ "items": items, "total": total })))
}

/// Deletes one submission (a privacy request, or spam that got through).
async fn remove_submission(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    require_editor(&user)?;
    let mut tx = state.pool.begin().await?;
    let s = forms::delete_submission(&mut tx, id).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "form.submission.delete",
        Some(&format!("form-submission/{}", s.id)),
        json!({ "form": s.form_title }),
    )
    .await?;
    tx.commit().await?;
    forms::remove_files(&state, s.id);
    Ok(StatusCode::NO_CONTENT)
}
