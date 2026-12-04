//! The production-clone migration dry run (E11-12, PLAN §10.2).
//!
//! For a change request whose schema changes include a backfill, the builder
//! copies the production database into a scratch `clone_*` schema
//! ([`cms_core::ops::clone`]), applies the change request's schemas to the
//! copy, and drops it. The step's report holds counts, timings and error codes
//! only ([`cms_core::ops::clone::Report`]): no rows reach the agent, the
//! change-request card or the logs. Production is only read, in one
//! REPEATABLE READ READ ONLY transaction. The clone never goes where the
//! sandbox can connect (the preview database): [`CloneDryRun::target_url`].

use std::path::{Path, PathBuf};
use std::time::Instant;

use cms_core::backfill::BackfillOptions;
use cms_core::ops::clone::{self, Report, TooLarge, safe_error};
use cms_core::types::TypeRegistry;
use cms_schema::diff::{self, MigrationClass};

use crate::checks::{Diagnostic, StepReport, StepStatus};
use crate::db;

/// Where the clone comes from and goes to.
#[derive(Debug, Clone)]
pub struct CloneDryRun {
    /// Production, read-only use.
    pub source_url: String,
    /// Where the scratch schema is made. Never the preview database: the
    /// sandbox can reach that one, and the clone holds production data.
    /// Defaults to the production database itself (a `clone_*` schema next
    /// to `public`), which the sandbox can't reach.
    pub target_url: String,
    /// Builder-private scratch space for the COPY files (removed after).
    pub scratch_dir: PathBuf,
    /// Refuse (skip) a clone of a larger database.
    pub max_bytes: i64,
}

/// The types of `next` whose change from `base` is backfill-class.
pub fn backfill_types(base: &TypeRegistry, next: &TypeRegistry) -> Vec<String> {
    next.all()
        .iter()
        .filter_map(|ty| {
            let old = base.all().iter().find(|t| t.id == ty.id)?;
            let m = diff::diff(old, ty).ok()?;
            (m.class == MigrationClass::Backfill).then(|| ty.id.clone())
        })
        .collect()
}

/// Runs the dry run for `next` (the change request's types) when it has a
/// backfill compared with `base` (main's). `None` when there's nothing to
/// backfill.
pub async fn run(
    change_request: &str,
    base: &TypeRegistry,
    next: &TypeRegistry,
    cfg: &CloneDryRun,
) -> Option<StepReport> {
    let backfills = backfill_types(base, next);
    if backfills.is_empty() {
        return None;
    }
    let started = Instant::now();
    let schema = format!(
        "clone_{}_{}",
        cms_core::preview::schema_name(change_request).trim_start_matches("preview_"),
        &uuid::Uuid::now_v7().simple().to_string()[..8]
    );
    let report = dry_run(&schema, next, cfg, started).await;
    Some(step(report, &backfills))
}

async fn dry_run(schema: &str, next: &TypeRegistry, cfg: &CloneDryRun, started: Instant) -> Report {
    let mut report = Report {
        status: "passed".into(),
        reason: None,
        source_bytes: 0,
        clone: None,
        types: Vec::new(),
        duration_ms: 0,
    };
    let result = async {
        let source = db::admin_pool(&cfg.source_url).await?;
        report.source_bytes = clone::source_bytes(&source).await?;
        let admin = db::admin_pool(&cfg.target_url).await?;
        db::recreate_schema(&admin, schema).await?;
        let applied = async {
            let target = db::schema_pool(&cfg.target_url, schema).await?;
            let scratch = cfg.scratch_dir.join(schema);
            let stats = clone::clone_into(&source, &target, &scratch, cfg.max_bytes).await?;
            report.clone = Some(stats);
            report.types = clone::apply(&target, next, &BackfillOptions::default()).await?;
            target.close().await;
            anyhow::Ok(())
        }
        .await;
        db::drop_schema(&admin, schema).await?;
        source.close().await;
        applied
    }
    .await;
    match result {
        Err(e) if e.downcast_ref::<TooLarge>().is_some() => {
            report.status = "skipped".into();
            report.reason = Some(e.to_string());
        }
        Err(e) => {
            report.status = "failed".into();
            report.reason = Some(safe_error(&e));
        }
        Ok(()) => {
            if let Some(t) = report.types.iter().find(|t| t.error.is_some()) {
                report.status = "failed".into();
                report.reason = Some(format!("{} didn't migrate", t.type_id));
            }
        }
    }
    report.duration_ms = started.elapsed().as_millis() as u64;
    report
}

/// Whether `report` passes [`clone::REPORT_SCHEMA`].
pub fn schema_checked(report: &Report) -> bool {
    let schema: serde_json::Value =
        serde_json::from_str(clone::REPORT_SCHEMA).expect("the report schema is valid JSON");
    let validator = jsonschema::validator_for(&schema).expect("the report schema compiles");
    serde_json::to_value(report).is_ok_and(|v| validator.is_valid(&v))
}

/// The checks step for a report. The log is the report as JSON. A report that
/// fails its schema check is replaced by a bare failure, so nothing
/// unexpected leaves the builder.
fn step(mut report: Report, backfills: &[String]) -> StepReport {
    if !schema_checked(&report) {
        tracing::error!("a clone dry-run report failed its schema check; withheld");
        report = Report {
            status: "failed".into(),
            reason: Some("the dry-run report failed its schema check and was withheld".into()),
            source_bytes: report.source_bytes,
            clone: None,
            types: Vec::new(),
            duration_ms: report.duration_ms,
        };
    }
    let rows = report.clone.as_ref().map_or(0, |c| c.rows);
    let backfilled: i64 = report.types.iter().map(|t| t.backfilled_rows).sum();
    let (status, summary) = match report.status.as_str() {
        "passed" => (
            StepStatus::Passed,
            format!(
                "Passed on a production clone ({rows} rows): {} backfilled {backfilled} rows in {} ms.",
                backfills.join(", "),
                report.types.iter().map(|t| t.duration_ms).sum::<u64>()
            ),
        ),
        "skipped" => (
            StepStatus::Skipped,
            format!(
                "Skipped: {}.",
                report.reason.as_deref().unwrap_or("no clone")
            ),
        ),
        _ => (
            StepStatus::Failed,
            "The migration failed on a production clone.".to_string(),
        ),
    };
    let diagnostics = report
        .types
        .iter()
        .filter_map(|t| t.error.as_ref().map(|e| (t.type_id.clone(), e.clone())))
        .chain(
            (report.status == "failed" && report.types.iter().all(|t| t.error.is_none())).then(
                || {
                    (
                        "clone".to_string(),
                        report.reason.clone().unwrap_or_default(),
                    )
                },
            ),
        )
        .map(|(what, message)| Diagnostic {
            level: "error".into(),
            message: format!("{what}: {message}"),
            ..Diagnostic::default()
        })
        .collect();
    StepReport {
        name: STEP.into(),
        module: None,
        status,
        duration_ms: report.duration_ms,
        summary,
        diagnostics,
        log: serde_json::to_string_pretty(&report).unwrap_or_default(),
    }
}

/// The step's name in a checks report.
pub const STEP: &str = "migrations-clone";

/// What the agent sees of a clone step: its status and, when it failed, each
/// failing type with the SQLSTATE only. Row counts, sizes, timings and the
/// constraint, table and column names in the full report describe production
/// data, so they stay on the change-request card (for the human approving it)
/// and never reach the model.
pub fn model_view(step: &StepReport) -> serde_json::Value {
    let report: Option<Report> = serde_json::from_str(&step.log).ok();
    let summary = match step.status {
        StepStatus::Passed => "The migration passed on a production clone.",
        StepStatus::Skipped => "Skipped: no production clone was made.",
        _ => "The migration failed on a production clone.",
    };
    let mut view = serde_json::json!({
        "name": step.name,
        "module": step.module,
        "status": step.status,
        "summary": summary,
    });
    if step.status == StepStatus::Failed {
        let types = report
            .as_ref()
            .map(|r| r.types.as_slice())
            .unwrap_or_default();
        let mut diagnostics: Vec<serde_json::Value> = types
            .iter()
            .filter_map(|t| {
                let error = t.error.as_deref()?;
                Some(serde_json::json!({
                    "level": "error",
                    "message": format!("{}: {}", t.type_id, error_code(error)),
                }))
            })
            .collect();
        if diagnostics.is_empty() {
            let reason = report
                .as_ref()
                .and_then(|r| r.reason.as_deref())
                .unwrap_or("");
            diagnostics.push(serde_json::json!({
                "level": "error",
                "message": format!("clone: {}", error_code(reason)),
            }));
        }
        view["diagnostics"] = serde_json::Value::Array(diagnostics);
    }
    view
}

/// `database error <SQLSTATE>` from one of our error strings, without the
/// object names that follow it; anything else is reported generically.
fn error_code(message: &str) -> String {
    message
        .split("database error ")
        .nth(1)
        .and_then(|rest| rest.get(..5))
        .filter(|code| code.chars().all(|c| c.is_ascii_alphanumeric()))
        .map_or_else(
            || "the migration failed (details are on the change request)".to_string(),
            |code| format!("database error {code} (details are on the change request)"),
        )
}

/// The scratch directory under the builder's data root.
pub fn scratch_dir(data_root: &Path) -> PathBuf {
    data_root.join("cache/clones")
}
