//! Developer → Health, Logs, Jobs (E07-10). Admins only.
//!
//! - `GET /developer/health`
//! - `GET /developer/logs?module=&level=&q=&limit=`: recent events, redacted.
//! - `GET /developer/jobs?status=&module=&limit=`
//! - `POST /developer/jobs/{id}/retry`: re-queue a dead-lettered job.
//! - `GET /developer/perf`: the perf harness's latest report (E15) and the
//!   checks gate's recent perf budgets (E11-11), for Developer → Performance
//!   (E07-12). The registry for Developer → Contracts is `GET /registry`.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::{AuthUser, Role};
use crate::diagnostics;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/developer/health", get(health))
        .route("/developer/logs", get(logs))
        .route("/developer/jobs", get(jobs))
        .route("/developer/jobs/{id}/retry", post(retry))
        .route("/developer/perf", get(perf))
}

async fn perf(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    admin(&user)?;
    let path = diagnostics::perf_report_path(&state);
    let harness = match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let report: Value = serde_json::from_slice(&bytes)
                .map_err(|e| ApiError::internal(format!("{}: {e}", path.display())))?;
            let modified = tokio::fs::metadata(&path)
                .await
                .ok()
                .and_then(|m| m.modified().ok())
                .map(chrono::DateTime::<chrono::Utc>::from);
            let scenarios: Vec<Value> = report["scenarios"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(key, s)| {
                    json!({
                        "key": key, "label": s["label"], "rps": s["rps"],
                        "p50_ms": s["p50_ms"], "p95_ms": s["p95_ms"], "p99_ms": s["p99_ms"],
                        "error_rate": s["error_rate"],
                        "pass": s["checks"].as_array().is_none_or(|c| c.iter().all(|c| c["pass"] == true)),
                    })
                })
                .collect();
            Some(json!({
                "at": modified, "scenarios": scenarios, "rss_mb_max": report["rss_mb_max"],
                "targets_pass": report["targets_pass"], "machine": report["machine"],
            }))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(ApiError::internal(e)),
    };
    let gate: Vec<(String, String, chrono::DateTime<chrono::Utc>, Value)> = sqlx::query_as(
        "SELECT change_request, sha, created_at, step FROM (
           SELECT change_request, sha, created_at, jsonb_array_elements(report->'steps') AS step
             FROM builder_checks ORDER BY created_at DESC LIMIT 200) s
          WHERE step->>'name' = 'perf' ORDER BY created_at DESC LIMIT 20",
    )
    .fetch_all(&state.pool)
    .await?;
    let gate: Vec<Value> = gate
        .into_iter()
        .map(|(cr, sha, at, step)| {
            json!({ "change_request": cr, "sha": sha, "at": at,
                    "status": step["status"], "summary": step["summary"] })
        })
        .collect();
    Ok(Json(
        json!({ "harness": harness, "gate": gate, "report_path": path }),
    ))
}

fn admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "Only admins can see the developer screens.",
        ))
    }
}

async fn health(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    admin(&user)?;
    Ok(Json(diagnostics::health(&state).await?))
}

#[derive(Deserialize)]
struct LogQuery {
    module: Option<String>,
    level: Option<String>,
    q: Option<String>,
    limit: Option<usize>,
}

async fn logs(user: AuthUser, Query(q): Query<LogQuery>) -> ApiResult<Json<Value>> {
    admin(&user)?;
    let items = diagnostics::recent(
        q.module.as_deref(),
        q.level.as_deref(),
        q.q.as_deref(),
        q.limit.unwrap_or(200).min(diagnostics::LOG_CAPACITY),
    );
    Ok(Json(
        json!({ "items": items, "modules": diagnostics::modules_seen() }),
    ))
}

#[derive(Deserialize)]
struct JobQuery {
    status: Option<String>,
    module: Option<String>,
    limit: Option<i64>,
}

async fn jobs(
    user: AuthUser,
    State(state): State<AppState>,
    Query(q): Query<JobQuery>,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    let status = q.status.as_deref().filter(|s| !s.is_empty());
    Ok(Json(
        diagnostics::jobs(&state, status, q.module.as_deref(), q.limit.unwrap_or(100)).await?,
    ))
}

async fn retry(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    Ok(Json(diagnostics::retry(&state, user.id, id).await?))
}
