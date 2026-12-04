//! Module lifecycle phases (E08-06, extension-api §2.6).
//!
//! - `install` and `migrate` run in the deployer once the new set is live in
//!   the deploying process, before the release pointer moves (so no other
//!   node runs the new code yet), in a write transaction each: `install` on a
//!   module's first activation (no `module_installs` row, or one marked
//!   uninstalled), `migrate` when its version differs from the installed one
//!   (`from` is the old version). A failure swaps the old set back and fails
//!   the release.
//! - `uninstall` runs for each module the outgoing release has and the new
//!   one doesn't, with the outgoing code and types live, after the new
//!   modules installed. The module is marked uninstalled in the transaction
//!   that moves the release pointer, and the data-retention choice
//!   (`module_installs.retention`, [`set_retention`], `keep` by default) is
//!   applied only once that has committed, so a release that fails never
//!   leaves a live module purged. `keep` leaves the module's tables and rows
//!   alone; `purge` ([`purge`]) erases its rows and what core keeps about
//!   them for good (hard deletes, not trash). Tables are never dropped here:
//!   only the physical-cleanup action does that. A failing `uninstall` hook
//!   is logged and keeps the data; it never blocks the release.
//! - `stop` (outgoing modules) and `start` (incoming ones) run read-only on
//!   every swap of the live set in a process: a deploy, a rollback, and the
//!   swap each node makes when it follows a release ([`switch`]). So `start`
//!   runs once per activation per node. A failure is logged. Lifecycle calls
//!   aren't counted in the release's health metrics: those measure traffic.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::codec::json_to_cbor;
use super::{Invocation, InvocationKind, Manifest, ModuleRuntime, Outcome};
use crate::error::{ApiError, ApiResult};
use crate::state::{AppState, Extensions};
use crate::types::TypeRegistry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    Install,
    Migrate,
    Start,
    Stop,
    Uninstall,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Install => "install",
            Phase::Migrate => "migrate",
            Phase::Start => "start",
            Phase::Stop => "stop",
            Phase::Uninstall => "uninstall",
        }
    }
}

/// What happens to a removed module's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retention {
    Keep,
    Purge,
}

impl Retention {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "keep" => Some(Retention::Keep),
            "purge" => Some(Retention::Purge),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Retention::Keep => "keep",
            Retention::Purge => "purge",
        }
    }
}

/// Phases run by this process so far, per module (tests and diagnostics).
#[derive(Debug, Default)]
pub struct Runs(std::sync::Mutex<HashMap<(String, Phase), u64>>);

impl Runs {
    fn record(&self, module: &str, phase: Phase) {
        if let Ok(mut m) = self.0.lock() {
            *m.entry((module.to_string(), phase)).or_default() += 1;
        }
    }

    /// How many times `phase` ran for `module` in this process.
    pub fn count(&self, module: &str, phase: Phase) -> u64 {
        self.0
            .lock()
            .ok()
            .and_then(|m| m.get(&(module.to_string(), phase)).copied())
            .unwrap_or(0)
    }
}

/// Runs one phase of `module` on `runtime`. A guest error or trap is an
/// `Err` with the reason.
async fn run(
    state: &AppState,
    runtime: &Arc<dyn ModuleRuntime>,
    module: &str,
    phase: Phase,
    from: Option<&str>,
) -> Result<(), String> {
    state.lifecycle_runs.record(module, phase);
    let invocation = Invocation {
        module: module.to_string(),
        kind: InvocationKind::Lifecycle,
        name: phase.as_str().to_string(),
        input: json_to_cbor(&json!({})),
        caller: None,
        key: from.map(str::to_string),
        request_id: Uuid::now_v7(),
    };
    match runtime.invoke(state, invocation).await {
        Ok(Outcome::Ok(_)) => Ok(()),
        Ok(Outcome::GuestError { code, message }) => Err(format!("{code}: {message}")),
        Ok(Outcome::Trap { message }) => Err(message),
        Err(e) => Err(e.message),
    }
}

/// The installed version and status of every module ever installed.
async fn installed(pool: &PgPool) -> sqlx::Result<HashMap<String, (String, String, String)>> {
    let rows: Vec<(String, String, String, String)> =
        sqlx::query_as("SELECT module, version, status, retention FROM module_installs")
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(m, v, s, r)| (m, (v, s, r)))
        .collect())
}

/// A module the incoming release removes, after its `uninstall` hook ran.
#[derive(Debug, Clone)]
pub struct Removed {
    pub module: String,
    pub version: String,
    pub retention: Retention,
    /// Whether the hook succeeded; a failed hook keeps the data whatever the
    /// retention choice.
    pub hook_ok: bool,
}

/// Runs `uninstall` (with the outgoing code, `current` live) for each module
/// `current` has and `next` doesn't. Changes no core state: the deployer
/// marks them uninstalled with the pointer move ([`mark_uninstalled`]) and
/// applies the retention choice only once that has committed
/// ([`finish_uninstalls`]), so a release that fails later never leaves a
/// live module purged or marked uninstalled.
pub async fn uninstall_hooks(
    state: &AppState,
    current: &Extensions,
    next: &Extensions,
) -> Vec<Removed> {
    let incoming = next.runtime.manifests();
    let known = match installed(&state.pool).await {
        Ok(k) => k,
        Err(e) => {
            tracing::warn!(error = %e, "reading module installs failed; removed modules keep their data");
            HashMap::new()
        }
    };
    let mut removed = Vec::new();
    for m in current.runtime.manifests() {
        if incoming.iter().any(|n| n.id == m.id) {
            continue;
        }
        let retention = known
            .get(&m.id)
            .and_then(|(_, _, r)| Retention::parse(r))
            .unwrap_or(Retention::Keep);
        let hook_ok = match run(state, &current.runtime, &m.id, Phase::Uninstall, None).await {
            Ok(()) => true,
            Err(why) => {
                tracing::warn!(module = %m.id, error = %why, "module uninstall failed; its data is kept");
                false
            }
        };
        removed.push(Removed {
            module: m.id.clone(),
            version: m.version.clone(),
            retention,
            hook_ok,
        });
    }
    removed
}

/// Marks `removed` uninstalled, inside the transaction that moves the
/// release pointer.
pub async fn mark_uninstalled(conn: &mut PgConnection, removed: &[Removed]) -> sqlx::Result<()> {
    for r in removed {
        sqlx::query(
            "INSERT INTO module_installs (module, version, status) VALUES ($1, $2, 'uninstalled')
             ON CONFLICT (module) DO UPDATE SET status = 'uninstalled', updated_at = now()",
        )
        .bind(&r.module)
        .bind(&r.version)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// After the release that removed them is committed: purges the modules
/// whose retention is `purge` (and whose hook succeeded), and audits each
/// uninstall. `types` are the outgoing release's (they name the tables).
pub async fn finish_uninstalls(state: &AppState, types: &TypeRegistry, removed: &[Removed]) {
    for r in removed {
        let retention = if r.hook_ok {
            r.retention
        } else {
            Retention::Keep
        };
        let purged = match retention {
            Retention::Keep => Ok(Purged::default()),
            Retention::Purge => purge(&state.pool, types, &r.module).await,
        };
        let (purged, backups) = match purged {
            Ok(p) if retention == Retention::Purge => (p, scrub_backups(state, &r.module).await),
            Ok(p) => (p, None),
            Err(e) => {
                tracing::error!(module = %r.module, error = %e, "purging an uninstalled module's data failed; nothing was deleted");
                (Purged::default(), None)
            }
        };
        let _ = crate::audit::record(
            &state.pool,
            None,
            "module.uninstalled",
            Some(&r.module),
            json!({
                "retention": retention.as_str(),
                "hook_ok": r.hook_ok,
                "purged_items": purged.items,
                "purged_related": purged.related,
                "backups": backups,
            }),
        )
        .await;
    }
}

/// After a purge: records it in the backup ledger and queues the scrub of
/// older backups for the end of the grace period
/// (`purge_grace_days`, [`crate::ops::purges`]). Returns what to audit.
async fn scrub_backups(state: &AppState, module: &str) -> Option<String> {
    let root = state.config.data_root();
    let entry = match crate::ops::purges::record(&root, module, state.config.purge_grace_days) {
        Ok(e) => e,
        Err(e) => {
            tracing::error!(module, error = %e, "recording the purge for backups failed; older backups still hold the data");
            return Some(format!("not recorded: {e:#}"));
        }
    };
    if let Err(e) = crate::ops::purges::enqueue(&state.pool, &entry).await {
        // The nightly backup scrubs too.
        tracing::warn!(module, error = %e, "queueing the backup scrub failed");
    }
    tracing::warn!(
        module,
        purge = %entry.id,
        scrub_after = %entry.due(),
        "module data purged; older backups still hold it until then (`cms backup purge-cancel` keeps them)"
    );
    Some(format!(
        "purge {} recorded; backups are rewritten from {}",
        entry.id,
        entry.due()
    ))
}

/// With `next` live in this process: `install` / `migrate` for its modules.
/// A failure is the release's failure reason.
pub async fn install_or_migrate(state: &AppState, next: &Extensions) -> Result<(), String> {
    let known = installed(&state.pool).await.map_err(|e| e.to_string())?;
    for m in next.runtime.manifests() {
        let (phase, from) = match known.get(&m.id) {
            Some((_, status, _)) if status == "uninstalled" => (Phase::Install, None),
            None => (Phase::Install, None),
            Some((version, _, _)) if *version != m.version => {
                (Phase::Migrate, Some(version.as_str()))
            }
            Some(_) => continue,
        };
        run(state, &next.runtime, &m.id, phase, from)
            .await
            .map_err(|why| format!("module {} failed its {} step: {why}", m.id, phase.as_str()))?;
        record_installed(&state.pool, &m)
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!(module = %m.id, version = %m.version, phase = phase.as_str(), "module lifecycle step done");
    }
    Ok(())
}

async fn record_installed(pool: &PgPool, m: &Manifest) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO module_installs (module, version) VALUES ($1, $2)
         ON CONFLICT (module) DO UPDATE
            SET version = EXCLUDED.version, status = 'installed', updated_at = now()",
    )
    .bind(&m.id)
    .bind(&m.version)
    .execute(pool)
    .await?;
    Ok(())
}

/// What a purge removed.
#[derive(Debug, Default, Clone, Copy)]
pub struct Purged {
    /// Rows of the module's own types.
    pub items: u64,
    /// Revisions, autosaves, term links, routes, jobs, email, events,
    /// command responses and settings of the module.
    pub related: u64,
}

/// Erases `module`'s data for good, in one transaction: every row of its own
/// types (`<module>.*`, including trashed and soft-deleted ones) and what
/// core keeps about them or the module: revisions, autosaves, term links,
/// routes, its jobs and email (payloads and addresses), events it emitted or
/// about its types, stored command responses and its settings. The tables
/// themselves stay (only the physical-cleanup action drops tables), and the
/// audit log keeps its record of what happened. Backups taken before the
/// purge are scrubbed afterwards ([`crate::ops::purges`]).
pub async fn purge(pool: &PgPool, types: &TypeRegistry, module: &str) -> anyhow::Result<Purged> {
    let prefix = format!("{module}.");
    let owned: Vec<&Arc<cms_schema::model::ObjectType>> = types
        .all()
        .iter()
        .filter(|t| t.id.starts_with(&prefix))
        .collect();
    let ids: Vec<String> = owned.iter().map(|t| t.id.clone()).collect();
    let like = |s: &str| {
        s.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    };
    let module_like = format!("{}%", like(&prefix));
    let content_like = format!("content.{}%", like(&prefix));
    let mut tx = pool.begin().await?;
    let mut purged = Purged::default();
    for ty in &owned {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM information_schema.tables
              WHERE table_schema = current_schema() AND table_name = $1)",
        )
        .bind(ty.table())
        .fetch_one(&mut *tx)
        .await?;
        if exists {
            purged.items += sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {}", ty.table())))
                .execute(&mut *tx)
                .await?
                .rows_affected();
        }
    }
    let settings_like = format!("module.{}%", like(&prefix));
    // (table, column it's matched on, condition). A backup from an older
    // core may lack one; none of the module's data can be in it then.
    let related: [(&str, &str, &str); 9] = [
        ("revisions", "type", "type = ANY($1)"),
        ("autosaves", "type", "type = ANY($1)"),
        ("term_assignments", "type", "type = ANY($1)"),
        ("routes", "target_type", "target_type = ANY($1)"),
        ("jobs", "module", "module = $1"),
        ("emails", "module", "module = $1"),
        ("event_outbox", "name", "name LIKE $1 OR name LIKE $2"),
        ("command_idempotency", "command", "command LIKE $1"),
        ("settings", "key", "key LIKE $1"),
    ];
    for (table, column, condition) in related {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM information_schema.columns
              WHERE table_schema = current_schema() AND table_name = $1 AND column_name = $2)",
        )
        .bind(table)
        .bind(column)
        .fetch_one(&mut *tx)
        .await?;
        if !exists {
            continue;
        }
        let sql = format!("DELETE FROM {table} WHERE {condition}");
        let q = sqlx::query(sqlx::AssertSqlSafe(sql));
        let q = match table {
            "revisions" | "autosaves" | "term_assignments" | "routes" => q.bind(&ids),
            "jobs" | "emails" => q.bind(module),
            "event_outbox" => q.bind(&module_like).bind(&content_like),
            "command_idempotency" => q.bind(&module_like),
            _ => q.bind(&settings_like),
        };
        purged.related += q.execute(&mut *tx).await?.rows_affected();
    }
    tx.commit().await?;
    Ok(purged)
}

/// `stop` for `old`'s modules, then `start` for `new`'s (read-only, each on
/// its own code).
pub async fn stop_and_start(state: &AppState, old: &Extensions, new: &Extensions) {
    for m in old.runtime.manifests() {
        if let Err(why) = run(state, &old.runtime, &m.id, Phase::Stop, None).await {
            tracing::warn!(module = %m.id, error = %why, "module stop failed");
        }
    }
    for m in new.runtime.manifests() {
        if let Err(why) = run(state, &new.runtime, &m.id, Phase::Start, None).await {
            tracing::warn!(module = %m.id, error = %why, "module start failed");
        }
    }
}

/// Makes `next` live in this process, then stops the outgoing modules and
/// starts the incoming ones. Every swap other than a deploy's goes through
/// here (a deploy installs between the swap and `start`).
pub async fn switch(state: &AppState, next: Arc<Extensions>) -> Arc<Extensions> {
    let old = state.swap_extensions(next.clone());
    stop_and_start(state, &old, &next).await;
    old
}

/// The installed modules whose retention is `purge` that the release at
/// `release_dir` (an installed artifact) doesn't have: deploying it erases
/// their data. Approval asks for these by name ([`crate::releases::approval`]).
pub async fn purged_by(
    pool: &PgPool,
    release_dir: &std::path::Path,
) -> anyhow::Result<Vec<String>> {
    if !release_dir.join(cms_release::MANIFEST_FILE).is_file() {
        // Not installed: it can't be deployed, so it purges nothing.
        return Ok(Vec::new());
    }
    let mut kept = std::collections::BTreeSet::new();
    if let Ok(dirs) = std::fs::read_dir(release_dir.join("modules")) {
        for d in dirs.flatten() {
            let file = d.path().join("module.toml");
            if let Ok(text) = std::fs::read_to_string(&file) {
                let m = Manifest::parse(&text)
                    .map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?;
                kept.insert(m.id);
            }
        }
    }
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT module FROM module_installs
          WHERE status = 'installed' AND retention = 'purge' ORDER BY module",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().filter(|m| !kept.contains(m)).collect())
}

/// Every module ever installed: `(module, version, status, retention)`.
pub async fn installs(pool: &PgPool) -> sqlx::Result<Vec<(String, String, String, String)>> {
    sqlx::query_as("SELECT module, version, status, retention FROM module_installs ORDER BY module")
        .fetch_all(pool)
        .await
}

/// Sets what happens to `module`'s data when a release removes it (`keep`
/// by default). Takes effect at that release's deploy.
pub async fn set_retention(pool: &PgPool, module: &str, retention: Retention) -> ApiResult<()> {
    let updated = sqlx::query(
        "UPDATE module_installs SET retention = $2, updated_at = now() WHERE module = $1",
    )
    .bind(module)
    .bind(retention.as_str())
    .execute(pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::new(
            axum::http::StatusCode::NOT_FOUND,
            "not_found",
            format!("Module {module} isn't installed."),
        ));
    }
    Ok(())
}
