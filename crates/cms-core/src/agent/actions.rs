//! What humans do with an agent change request (E12-04, E12-08, E12-09,
//! E09d-04). Every action is an admin's; approving to deploy also needs a
//! step-up (C11) and goes through [`crate::releases::approval`], so neither
//! the agent nor MCP can approve or deploy anything.

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

use super::*;
use crate::auth::{AuthUser, Role};
use crate::releases::{self, DeployOptions};
use crate::state::AppState;

fn require_admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "Only admins can ask the AI for changes and decide on them.",
        ))
    }
}

/// Who may read change requests: admins and editors.
pub fn require_viewer(user: &AuthUser) -> ApiResult<()> {
    if matches!(user.role, Role::Admin | Role::Editor) {
        Ok(())
    } else {
        Err(ApiError::forbidden("You can't view change requests."))
    }
}

fn clean(text: &str, max: usize, field: &str) -> ApiResult<String> {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > max {
        return Err(ApiError::field(
            field,
            format!("Write between 1 and {max} characters."),
        ));
    }
    Ok(t.to_string())
}

async fn load(state: &AppState, id: &str) -> ApiResult<ChangeRequest> {
    get(&state.pool, id).await?.ok_or_else(ApiError::not_found)
}

/// A chat message that asks for a change: a new change request in `intake`,
/// handed to the builder's agent.
pub async fn create_from_chat(
    state: &AppState,
    user: &AuthUser,
    message: &str,
) -> ApiResult<ChangeRequest> {
    require_admin(user)?;
    let message = clean(message, 8000, "message")?;
    let first = message.lines().next().unwrap_or_default();
    let mut title: String = first.chars().take(100).collect();
    if first.chars().count() > 100 {
        title.push('…');
    }
    create(state, user.id, "chat", &title, &message, None).await
}

/// A WordPress plugin's conversion (E16c-12): a change request whose request
/// is the brief `cms_core::plugin_conversions` writes.
pub async fn create_conversion(
    state: &AppState,
    user: &AuthUser,
    title: &str,
    brief: &str,
) -> ApiResult<ChangeRequest> {
    require_admin(user)?;
    create(state, user.id, "chat", title, brief, None).await
}

/// "Ask AI about this" in the visual editor (E16a-11): a chat request scoped
/// to one element of the active theme. The request the agent reads names
/// the element and the files it may change; the checks gate enforces them.
pub async fn create_scoped(
    state: &AppState,
    user: &AuthUser,
    message: &str,
    template: &str,
    cms_id: &str,
) -> ApiResult<ChangeRequest> {
    require_admin(user)?;
    let message = clean(message, 8000, "message")?;
    let scope = crate::editor::scope_for(state, template, cms_id)?;
    let label = scope["label"].as_str().unwrap_or("element");
    let first = message.lines().next().unwrap_or_default();
    let mut title: String = format!("{label}: {first}").chars().take(100).collect();
    if title.chars().count() >= 100 {
        title.push('…');
    }
    let files: Vec<&str> = scope["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let request = format!(
        "{message}\n\nScope (asked from the visual editor): the {label} (`{cms_id}`) in the {template} template of the {} theme. Change only these files: {}. Keep the section's settings and its data-cms-id; if the change needs other files, say so instead of editing them.",
        scope["theme"].as_str().unwrap_or_default(),
        files.join(", ")
    );
    create(state, user.id, "chat", &title, &request, Some(scope)).await
}

/// Lifts a change request's scope (E16a-11): its next checks run judges any
/// file. Admins only.
pub async fn widen_scope(state: &AppState, user: &AuthUser, id: &str) -> ApiResult<ChangeRequest> {
    require_admin(user)?;
    let cr = load(state, id).await?;
    if cr.scope.is_none() {
        return Ok(cr);
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query("UPDATE change_requests SET scope = NULL, updated_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    record_event(
        &mut tx,
        id,
        Some(user.id),
        "scope_widened",
        None,
        None,
        json!({ "scope": cr.scope }),
    )
    .await?;
    tx.commit().await?;
    load(state, id).await
}

/// `cr_create` over MCP (E13-05): an admin token's request becomes a change
/// request in `intake`, like a chat message, except that its text is
/// untrusted: the builder reads it through the quarantined reader before the
/// agent sees it, and its title is a placeholder until then (titles reach
/// later changes' context). It waits for plan approval in the admin like any
/// other; nothing over MCP can approve or deploy it.
pub async fn create_from_mcp(
    state: &AppState,
    user: Uuid,
    role: Role,
    message: &str,
) -> ApiResult<ChangeRequest> {
    if role != Role::Admin {
        return Err(ApiError::forbidden(
            "Only admin tokens can ask the AI for changes.",
        ));
    }
    let message = clean(message, 8000, "request")?;
    create(
        state,
        user,
        "mcp",
        "Change requested over MCP",
        &message,
        None,
    )
    .await
}

async fn create(
    state: &AppState,
    user: Uuid,
    source: &str,
    title: &str,
    message: &str,
    scope: Option<Value>,
) -> ApiResult<ChangeRequest> {
    let id = crate::releases::change_requests::new_id();
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO change_requests (id, title, status, source, request, branch, created_by, scope)
         VALUES ($1, $2, 'intake', $3, $4, $5, $6, $7)",
    )
    .bind(&id)
    .bind(title)
    .bind(source)
    .bind(message)
    .bind(format!("cr/{id}"))
    .bind(user)
    .bind(scope)
    .execute(&mut *tx)
    .await?;
    record_event(
        &mut tx,
        &id,
        Some(user),
        "message",
        None,
        Some(INTAKE),
        json!({ "role": "user", "text": message, "source": source }),
    )
    .await?;
    audit::record(
        &mut *tx,
        Some(user),
        "change_request.create",
        Some(&id),
        json!({ "source": source }),
    )
    .await?;
    enqueue_agent(&mut tx, &id).await?;
    tx.commit().await?;
    load(state, &id).await
}

/// A chat message on an existing change request: answers the agent's
/// questions, or replies when it is waiting for the user.
pub async fn send_message(
    state: &AppState,
    user: &AuthUser,
    id: &str,
    text: &str,
) -> ApiResult<()> {
    require_admin(user)?;
    let text = clean(text, 8000, "message")?;
    let mut tx = state.pool.begin().await?;
    answer_pending(
        &mut tx,
        id,
        &["questions", "message"],
        json!({ "text": text }),
    )
    .await?;
    record_event(
        &mut tx,
        id,
        Some(user.id),
        "message",
        None,
        None,
        json!({ "role": "user", "text": text }),
    )
    .await?;
    enqueue_agent(&mut tx, id).await?;
    tx.commit().await?;
    Ok(())
}

/// [Approve plan]: the builder may now create the worktree and implement.
pub async fn approve_plan(
    state: &AppState,
    user: &AuthUser,
    id: &str,
    comments: Option<&str>,
) -> ApiResult<()> {
    require_admin(user)?;
    let comments = comments.map(str::trim).filter(|c| !c.is_empty());
    let mut tx = state.pool.begin().await?;
    transition(
        &mut tx,
        id,
        PLAN_APPROVED,
        Some(user.id),
        json!({ "comments": comments }),
    )
    .await?;
    answer_pending(
        &mut tx,
        id,
        &["plan"],
        json!({ "decision": "approved", "comments": comments }),
    )
    .await?;
    enqueue_agent(&mut tx, id).await?;
    tx.commit().await?;
    Ok(())
}

/// [Revise plan]: back to the agent with the comments.
pub async fn revise_plan(
    state: &AppState,
    user: &AuthUser,
    id: &str,
    comments: &str,
) -> ApiResult<()> {
    require_admin(user)?;
    let comments = clean(comments, 4000, "comments")?;
    let mut tx = state.pool.begin().await?;
    transition(
        &mut tx,
        id,
        INTAKE,
        Some(user.id),
        json!({ "comments": comments }),
    )
    .await?;
    answer_pending(
        &mut tx,
        id,
        &["plan"],
        json!({ "decision": "revise", "comments": comments }),
    )
    .await?;
    enqueue_agent(&mut tx, id).await?;
    tx.commit().await?;
    Ok(())
}

/// [Request changes]: the same change request goes back to the agent with
/// feedback (E12-09). Earlier builds can't be approved any more: the next
/// green build replaces the commit and artifact an approval would bind.
/// A change request that failed in intake goes back to intake to plan again.
pub async fn request_changes(
    state: &AppState,
    user: &AuthUser,
    id: &str,
    feedback: &str,
) -> ApiResult<()> {
    require_admin(user)?;
    let feedback = clean(feedback, 4000, "feedback")?;
    if load(state, id).await?.source == "external" {
        // The agent doesn't rework someone else's commits (E09c-04).
        return Err(ApiError::conflict(
            "external_change",
            "These commits came from outside: ask their author for a new commit and pull again, or discard this change.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    // A run that failed in intake never had a plan approved: it plans again
    // rather than implementing a plan that doesn't exist.
    let failed_in_intake: bool = sqlx::query_scalar(
        "SELECT c.status = 'failed' AND COALESCE((
                SELECT e.from_status = 'intake' FROM change_request_events e
                 WHERE e.change_request_id = c.id AND e.kind = 'transition' AND e.to_status = 'failed'
                 ORDER BY e.id DESC LIMIT 1), false)
           FROM change_requests c WHERE c.id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or(false);
    let to = if failed_in_intake {
        INTAKE
    } else {
        IMPLEMENTING
    };
    let from = transition(
        &mut tx,
        id,
        to,
        Some(user.id),
        json!({ "feedback": feedback }),
    )
    .await?;
    let answer = json!({ "status": "changes_requested", "feedback": feedback });
    if from == READY {
        answer_pending(&mut tx, id, &["review"], answer).await?;
    } else {
        // A failed run (iteration limit, a red gate it couldn't fix): the
        // feedback continues the conversation as a user message.
        sqlx::query(
            "UPDATE agent_runs SET pending = $2, state = 'idle', error = NULL, updated_at = now()
              WHERE change_request_id = $1",
        )
        .bind(id)
        .bind(sqlx::types::Json(Pending {
            kind: "message".into(),
            tool_use_id: None,
            prompt: Value::Null,
            answer: Some(json!({ "text": format!("Changes requested: {feedback}") })),
        }))
        .execute(&mut *tx)
        .await?;
    }
    record_event(
        &mut tx,
        id,
        Some(user.id),
        "message",
        None,
        None,
        json!({ "role": "user", "text": feedback }),
    )
    .await?;
    enqueue_agent(&mut tx, id).await?;
    tx.commit().await?;
    Ok(())
}

/// [Resume] an interrupted change request from its last persisted step.
pub async fn resume(state: &AppState, user: &AuthUser, id: &str) -> ApiResult<()> {
    require_admin(user)?;
    let cr = load(state, id).await?;
    let to = cr
        .interrupted_from
        .clone()
        .filter(|_| cr.status == INTERRUPTED)
        .ok_or_else(|| ApiError::conflict("not_interrupted", "This change isn't interrupted."))?;
    let mut tx = state.pool.begin().await?;
    transition(&mut tx, id, &to, Some(user.id), json!({ "resumed": true })).await?;
    enqueue_agent(&mut tx, id).await?;
    tx.commit().await?;
    Ok(())
}

/// [Accept the slowdown] (E11-11): an admin, with a fresh step-up, accepts
/// that the change request's latest checked commit is slower than `main`
/// (its only failed step is `perf`). Recorded for that commit only and
/// audited; a later commit is timed again. The agent is woken so its next
/// submit goes through.
pub async fn accept_perf(
    state: &AppState,
    user: &AuthUser,
    id: &str,
    reason: &str,
) -> ApiResult<Value> {
    require_admin(user)?;
    crate::auth::step_up::require_step_up(user)?;
    let reason = clean(reason, 2000, "reason")?;
    load(state, id).await?;
    let latest: Option<(String, sqlx::types::Json<Value>)> = sqlx::query_as(
        "SELECT sha, report FROM builder_checks WHERE change_request = $1
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((sha, report)) = latest else {
        return Err(ApiError::conflict(
            "no_checks",
            "This change hasn't been checked yet.",
        ));
    };
    let failed: Vec<&str> = report.0["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["status"] == "failed")
        .filter_map(|s| s["name"].as_str())
        .collect();
    if failed != ["perf"] {
        return Err(ApiError::conflict(
            "not_perf_only",
            if failed.contains(&"perf") {
                "Other checks failed too; only a slowdown can be accepted."
            } else {
                "The latest checks don't report a slowdown to accept."
            },
        ));
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO perf_overrides (change_request, sha, approved_by, reason) VALUES ($1, $2, $3, $4)
         ON CONFLICT (change_request, sha) DO UPDATE SET approved_by = EXCLUDED.approved_by,
           reason = EXCLUDED.reason, created_at = now()",
    )
    .bind(id)
    .bind(&sha)
    .bind(user.id)
    .bind(&reason)
    .execute(&mut *tx)
    .await?;
    let regressions: Vec<Value> = report.0["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["name"] == "perf")
        .flat_map(|s| s["diagnostics"].as_array().cloned().unwrap_or_default())
        .map(|d| d["message"].clone())
        .collect();
    crate::audit::record(
        &mut *tx,
        Some(user.id),
        "checks.perf_accepted",
        Some(id),
        json!({ "sha": sha, "reason": reason, "regressions": regressions }),
    )
    .await?;
    record_event(
        &mut tx,
        id,
        Some(user.id),
        "perf_accepted",
        None,
        None,
        json!({ "sha": sha, "reason": reason }),
    )
    .await?;
    let cr = load(state, id).await?;
    if matches!(cr.status.as_str(), IMPLEMENTING | CHECKS) {
        enqueue_agent(&mut tx, id).await?;
    }
    tx.commit().await?;
    Ok(json!({ "sha": sha, "accepted": true }))
}

/// [Raise the budget] (E12-11): the agent paused at its budget
/// (`budget_reached`); an admin sets a higher one for this change request
/// and it carries on.
pub async fn raise_budget(
    state: &AppState,
    user: &AuthUser,
    id: &str,
    usd: f64,
) -> ApiResult<Value> {
    require_admin(user)?;
    if !usd.is_finite() || usd <= 0.0 || usd > 10_000.0 {
        return Err(ApiError::field(
            "usd",
            "Enter a budget in dollars, up to 10,000.",
        ));
    }
    let micros = (usd * 1_000_000.0).round() as i64;
    let spent: Option<i64> = sqlx::query_scalar(
        "SELECT sum(cost_micros)::bigint FROM ai_usage WHERE change_request_id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;
    if spent.is_some_and(|s| s >= micros) {
        return Err(ApiError::field(
            "usd",
            format!(
                "This change has already spent ${:.2}; set more than that.",
                spent.unwrap_or(0) as f64 / 1_000_000.0
            ),
        ));
    }
    let mut tx = state.pool.begin().await?;
    answer_pending(
        &mut tx,
        id,
        &["budget_reached"],
        json!({ "text": format!(
            "The owner raised this change's budget to ${usd:.2}. Carry on, and converge on the smallest change that meets the request."
        ) }),
    )
    .await?;
    sqlx::query("UPDATE change_requests SET budget_micros = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(micros)
        .execute(&mut *tx)
        .await?;
    record_event(
        &mut tx,
        id,
        Some(user.id),
        "budget_raised",
        None,
        None,
        json!({ "budget_micros": micros }),
    )
    .await?;
    crate::audit::record(
        &mut *tx,
        Some(user.id),
        "agent.budget_raised",
        Some(id),
        json!({ "budget_micros": micros }),
    )
    .await?;
    enqueue_agent(&mut tx, id).await?;
    tx.commit().await?;
    Ok(json!({ "budget_micros": micros }))
}

/// [Approve crate] (E12-14): adds a crate the agent asked for to the site's
/// allow-list and asks the builder to sync the mirror. A human decision with
/// a step-up: the allow-list applies to every later change. The change
/// itself still needs its own approval.
pub async fn approve_crate(
    state: &AppState,
    user: &AuthUser,
    id: &str,
    name: &str,
) -> ApiResult<Value> {
    require_admin(user)?;
    crate::auth::step_up::require_step_up(user)?;
    let cr = load(state, id).await?;
    if matches!(
        cr.status.as_str(),
        DISCARDED | MERGED | RELEASED | MONITORED | ROLLED_BACK
    ) {
        return Err(ApiError::conflict(
            "not_open",
            format!(
                "This change is {}; its crate requests are closed.",
                cr.status
            ),
        ));
    }
    let reason: Option<String> = sqlx::query_scalar(
        "SELECT reason FROM crate_requests WHERE change_request = $1 AND name = $2 AND status = 'pending'",
    )
    .bind(id)
    .bind(name)
    .fetch_optional(&state.pool)
    .await?;
    let Some(reason) = reason else {
        return Err(ApiError::not_found());
    };
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO crate_allowlist (name, reason, approved_by, change_request) VALUES ($1, $2, $3, $4)
         ON CONFLICT (name) DO NOTHING",
    )
    .bind(name)
    .bind(&reason)
    .bind(user.id)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE crate_requests SET status = 'approved', decided_by = $3, decided_at = now()
          WHERE change_request = $1 AND name = $2 AND status = 'pending'",
    )
    .bind(id)
    .bind(name)
    .bind(user.id)
    .execute(&mut *tx)
    .await?;
    crate::audit::record(
        &mut *tx,
        Some(user.id),
        "crates.approved",
        Some(name),
        json!({ "change_request": id, "reason": reason }),
    )
    .await?;
    record_event(
        &mut tx,
        id,
        Some(user.id),
        "crate_approved",
        None,
        None,
        json!({ "crate": name }),
    )
    .await?;
    enqueue_builder(
        &mut tx,
        "builder.mirror.sync",
        json!({ "job": "mirror_sync" }),
    )
    .await?;
    tx.commit().await?;
    Ok(json!({ "crate": name, "approved": true }))
}

/// What a run sent to the provider (E12-11's data-exposure panel): each
/// context section, the request, the agent's own messages, and every tool
/// call and result by tool, with sizes and how many values were redacted.
/// Every model call resends the conversation so far: this is its content,
/// counted once.
pub fn exposure(context: &Value, messages: &Value) -> Value {
    let mut components: Vec<Value> = context["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| json!({ "kind": "context", "name": s["name"], "tokens": s["tokens"], "truncated": s["truncated"] }))
        .collect();
    let mut tool_names = std::collections::HashMap::new();
    let mut by_tool: std::collections::BTreeMap<(String, String), (usize, usize, usize)> =
        Default::default();
    let redactions = |t: &str| {
        ["[email]", "[ip]", "[phone]", "[redacted"]
            .iter()
            .map(|m| t.matches(m).count())
            .sum::<usize>()
    };
    for (i, m) in messages.as_array().into_iter().flatten().enumerate() {
        let role = m["role"].as_str().unwrap_or_default();
        for b in m["content"].as_array().into_iter().flatten() {
            let (kind, name, text) = match b["type"].as_str() {
                Some("text") if role == "user" && i == 0 => (
                    "request",
                    "your request".to_string(),
                    b["text"].as_str().unwrap_or_default().to_string(),
                ),
                Some("text") if role == "user" => (
                    "message",
                    "your messages".to_string(),
                    b["text"].as_str().unwrap_or_default().to_string(),
                ),
                Some("text") => (
                    "message",
                    "the agent's messages".to_string(),
                    b["text"].as_str().unwrap_or_default().to_string(),
                ),
                Some("tool_use") => {
                    let name = b["name"].as_str().unwrap_or("?").to_string();
                    tool_names.insert(
                        b["id"].as_str().unwrap_or_default().to_string(),
                        name.clone(),
                    );
                    ("tool_call", name, b["input"].to_string())
                }
                Some("tool_result") => {
                    let name = tool_names
                        .get(b["tool_use_id"].as_str().unwrap_or_default())
                        .cloned()
                        .unwrap_or_else(|| "?".into());
                    (
                        "tool_result",
                        name,
                        b["content"].as_str().unwrap_or_default().to_string(),
                    )
                }
                _ => continue,
            };
            let e = by_tool.entry((kind.to_string(), name)).or_default();
            e.0 += 1;
            e.1 += text.len();
            e.2 += redactions(&text);
        }
    }
    let mut bytes = 0;
    let mut redacted = 0;
    for ((kind, name), (count, b, r)) in by_tool {
        bytes += b;
        redacted += r;
        components.push(
            json!({ "kind": kind, "name": name, "count": count, "bytes": b, "redactions": r }),
        );
    }
    json!({ "components": components, "bytes": bytes, "redactions": redacted })
}

/// [Discard]: throw the change away (worktree, branch and preview too).
pub async fn discard(state: &AppState, user: &AuthUser, id: &str) -> ApiResult<()> {
    require_admin(user)?;
    let mut tx = state.pool.begin().await?;
    transition(&mut tx, id, DISCARDED, Some(user.id), json!({})).await?;
    sqlx::query(
        "UPDATE agent_runs SET state = 'done', pending = NULL, updated_at = now()
          WHERE change_request_id = $1",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    enqueue_builder(
        &mut tx,
        JOB_DISCARD,
        json!({ "job": "discard", "change_request": id }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Before an approval of a `ready` change request is minted: seal the
/// builder's unsigned artifact into `data/releases/<commit>/` and check it is
/// the one the review showed (`artifact_hash`).
pub(crate) async fn prepare_approval(state: &AppState, cr_id: &str) -> ApiResult<()> {
    let cr = load(state, cr_id).await?;
    let (Some(commit), Some(hash)) = (cr.commit_sha, cr.artifact_hash) else {
        return Err(ApiError::conflict(
            "not_built",
            "This change hasn't been built yet, so there's nothing to approve.",
        ));
    };
    if !commit.chars().all(|c| c.is_ascii_hexdigit()) || commit.len() < 7 {
        return Err(ApiError::internal(
            "the change request's commit isn't a hash",
        ));
    }
    let unsigned = state
        .config
        .data_root()
        .releases()
        .join("unsigned")
        .join(&commit);
    let manifest = releases::install_artifact(state, &unsigned)?;
    if manifest.artifact_hash() != hash || manifest.commit != commit {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "artifact_changed",
            "The built artifact isn't the one the review showed. Run the checks again.",
        ));
    }
    Ok(())
}

/// Inside the approval's transaction, for a `ready` change request: move to
/// `approved`, answer the agent's `cr_submit`, and ask the builder to merge
/// the approved commit with its trailers.
pub(crate) async fn approved_in_tx(
    conn: &mut PgConnection,
    id: &str,
    approver: Uuid,
) -> ApiResult<()> {
    transition(conn, id, APPROVED, Some(approver), json!({})).await?;
    // The run is over: nothing more for the model to do.
    sqlx::query(
        "UPDATE agent_runs SET state = 'done', pending = NULL, updated_at = now()
          WHERE change_request_id = $1",
    )
    .bind(id)
    .execute(&mut *conn)
    .await?;
    let (commit, title, summary, agent, model): (
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT commit_sha, title, summary, agent, model FROM change_requests WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut *conn)
    .await?;
    let commit = commit.ok_or_else(|| ApiError::internal("approved without a commit"))?;
    enqueue_builder(
        conn,
        JOB_MERGE,
        json!({
            "job": "merge",
            "change_request": id,
            "approved_sha": commit,
            "summary": summary.unwrap_or(title),
            "agent": agent.unwrap_or_else(|| "human".into()),
            "model": model.unwrap_or_else(|| "none".into()),
        }),
    )
    .await?;
    Ok(())
}

/// Waits until the builder has merged change request `id`, then deploys it
/// with `token`. Returns the release id.
pub async fn deploy_when_merged(
    state: &AppState,
    id: &str,
    token: &str,
    opts: &DeployOptions,
    timeout: Duration,
) -> ApiResult<Uuid> {
    let started = tokio::time::Instant::now();
    loop {
        let cr = load(state, id).await?;
        match cr.status.as_str() {
            MERGED => {
                return releases::deploy(state, token, cr.commit_sha.as_deref(), opts).await;
            }
            APPROVED => {}
            other => {
                return Err(ApiError::conflict(
                    "not_merged",
                    format!(
                        "The change is {other}{}; nothing was deployed.",
                        cr.failure.map(|f| format!(" ({f})")).unwrap_or_default()
                    ),
                ));
            }
        }
        if started.elapsed() > timeout {
            return Err(ApiError::conflict(
                "merge_timeout",
                "The builder didn't merge the change in time; approve it again to deploy.",
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// [Approve & deploy] (E12-08): mints the approval (admin + step-up), which
/// moves the change request to `approved` and asks the builder to merge;
/// then deploys in the background once it's merged. The token never leaves
/// this process.
pub async fn approve_and_deploy(
    state: &AppState,
    user: &AuthUser,
    id: &str,
    confirm_purge: &[String],
) -> ApiResult<Value> {
    require_admin(user)?;
    let cr = load(state, id).await?;
    if cr.status != READY {
        return Err(ApiError::conflict(
            "not_ready",
            format!("This change is {}, not ready for approval.", cr.status),
        ));
    }
    let minted = releases::approval::mint(state, user, id, confirm_purge).await?;
    let bg = state.clone();
    let cr_id = id.to_string();
    tokio::spawn(async move {
        let opts = DeployOptions::default();
        if let Err(e) =
            deploy_when_merged(&bg, &cr_id, &minted.token, &opts, Duration::from_secs(1800)).await
        {
            tracing::warn!(change_request = %cr_id, error = %e.message, "approved change wasn't deployed");
        }
    });
    Ok(json!({ "status": APPROVED, "commit_sha": cr.commit_sha }))
}

/// Everything the change-request card shows.
/// Below this eval score (E12-15) the card warns that the model may not
/// manage changes like this one.
pub const LOW_EVAL_SCORE: f64 = 0.8;

/// `model`'s latest eval score, and whether to warn: it scored below
/// [`LOW_EVAL_SCORE`], or it was never scored.
pub async fn model_score(db: &sqlx::PgPool, model: &str) -> ApiResult<Value> {
    let latest: Option<(i32, i32, f64, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "SELECT passed, total, score, created_at FROM ai_eval_runs
          WHERE model = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(model)
    .fetch_optional(db)
    .await?;
    Ok(match latest {
        Some((passed, total, score, at)) => json!({
            "model": model, "passed": passed, "total": total, "score": score, "at": at,
            "warn": score < LOW_EVAL_SCORE,
        }),
        None => json!({ "model": model, "score": null, "warn": true }),
    })
}

pub async fn card(state: &AppState, id: &str) -> ApiResult<Value> {
    let cr = load(state, id).await?;
    let run = run_for(&state.pool, id).await?;
    let usage: (Option<i64>, Option<i64>, Option<i64>, i64) = sqlx::query_as(
        "SELECT sum(input_tokens + cache_read_tokens + cache_write_tokens)::bigint,
                sum(output_tokens)::bigint, sum(cost_micros)::bigint, count(*)
           FROM ai_usage WHERE change_request_id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;
    let checks: Option<(sqlx::types::Json<Value>,)> = sqlx::query_as(
        "SELECT report FROM builder_checks WHERE change_request = $1
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    let checks = checks.map(|(r,)| {
        let r = r.0;
        let steps: Vec<Value> = r["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| {
                json!({
                    "name": s["name"], "module": s["module"], "status": s["status"],
                    "summary": s["summary"], "duration_ms": s["duration_ms"],
                    "diagnostics": s["diagnostics"].as_array().map(|d| d.iter().take(20).cloned().collect::<Vec<_>>()),
                })
            })
            .collect();
        json!({ "ok": r["ok"], "sha": r["sha"], "sandbox": r["sandbox"],
                "isolation": r["isolation"], "duration_ms": r["duration_ms"], "steps": steps })
    });
    // A slowdown an admin accepted for the checked commit (E11-11).
    let perf_accepted = match checks.as_ref().and_then(|c| c["sha"].as_str()) {
        Some(sha) => sqlx::query_as::<_, (Uuid, String, chrono::DateTime<chrono::Utc>)>(
            "SELECT approved_by, reason, created_at FROM perf_overrides
              WHERE change_request = $1 AND sha = $2",
        )
        .bind(id)
        .bind(sha)
        .fetch_optional(&state.pool)
        .await?
        .map(|(by, reason, at)| json!({ "by": by, "reason": reason, "at": at })),
        None => None,
    };
    let preview = crate::preview::bundle_dir(&state.config.data_root().releases(), id)
        .join("preview.json")
        .is_file();
    let release = match cr.release_id {
        Some(r) => releases::get(&state.pool, r)
            .await?
            .map(|r| json!({ "id": r.id, "status": r.status, "rollback_reason": r.rollback_reason, "failure": r.failure })),
        None => None,
    };
    let run = run.map(|r| {
        json!({
            "state": r.state, "provider": r.provider, "model": r.model,
            "iterations": r.iterations, "turns": r.turns, "error": r.error,
            "pending": r.pending.map(|p| json!({ "kind": p.0.kind, "prompt": p.0.prompt, "answered": p.0.answer.is_some() })),
            "exposure": exposure(&r.context.0, &r.messages.0),
            "context": r.context.0,
        })
    });
    // Modules whose data approving this would erase (their retention is purge).
    let commit: Option<String> =
        sqlx::query_scalar("SELECT commit_sha FROM change_requests WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?
            .flatten();
    let purges = match commit {
        Some(c) => crate::extension::lifecycle::purged_by(&state.pool, &releases::dir(state, &c))
            .await
            .map_err(ApiError::internal)?,
        None => Vec::new(),
    };
    let budget_micros: Option<i64> =
        sqlx::query_scalar("SELECT budget_micros FROM change_requests WHERE id = $1")
            .bind(id)
            .fetch_one(&state.pool)
            .await?;
    let crate_requests: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT name, version, reason, status FROM crate_requests WHERE change_request = $1 ORDER BY requested_at",
    )
    .bind(id)
    .fetch_all(&state.pool)
    .await?;
    let crate_requests: Vec<Value> = crate_requests
        .into_iter()
        .map(|(name, version, reason, status)| json!({ "name": name, "version": version, "reason": reason, "status": status }))
        .collect();
    let model_score = match run.as_ref().and_then(|r| r["model"].as_str()) {
        Some(model) => Some(model_score(&state.pool, model).await?),
        None => None,
    };
    Ok(json!({
        "change_request": cr,
        "crate_requests": crate_requests,
        "model_score": model_score,
        "budget_micros": budget_micros,
        "perf_accepted": perf_accepted,
        "purges": purges,
        "run": run,
        "usage": { "input_tokens": usage.0.unwrap_or(0), "output_tokens": usage.1.unwrap_or(0),
                   "cost_micros": usage.2, "calls": usage.3 },
        "checks": checks,
        "preview": preview,
        "release": release,
        "events": events(&state.pool, id).await?,
    }))
}
