//! The checks gate, skeleton set (E11-07).
//!
//! Every step that runs repo code runs as a sandbox job: `cargo fmt --check`,
//! then per module `clippy -D warnings`, native tests, the `wasm32-wasip2`
//! build (one `cargo build -p <id>` per module: one workspace-wide build unifies
//! `cms-sdk` features across modules, so a module would import capabilities it
//! never declared) and its `test-host` scenarios against the preview database.
//! The migration dry-run and the contract diff against `main` (E08-10) run in
//! the builder (schemas and manifests are data, not code).
//! `cargo deny` and gitleaks run when available.
//!
//! The report records every step with structured diagnostics. Any failed step
//! makes the gate red, which blocks approval and merging.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::db;
use crate::sandbox::{Isolation, Program, SandboxBackend, SandboxJob, SandboxOutput, trim_output};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Passed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// `error`, `warning`, `note`…
    pub level: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Path relative to the site repo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    /// The compiler's rendered message, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendered: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepReport {
    /// `fmt`, `clippy`, `test-native`, `build-wasm`, `test-host`, `migrations`,
    /// `contracts`, `deny`, `gitleaks`.
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    pub status: StepStatus,
    pub duration_ms: u64,
    /// One line for the change-request card.
    pub summary: String,
    #[serde(default)]
    pub diagnostics: Vec<Diagnostic>,
    /// Trimmed output, for the details view.
    #[serde(default)]
    pub log: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModuleRef {
    pub id: String,
    /// Directory under `modules/`.
    pub dir: String,
    /// The Cargo package name (`-p`).
    pub package: String,
}

/// A built module, as the builder sees it on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub module: String,
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: u64,
}

/// A coredump a trap left in a `test-host` run (E09-14), copied into the
/// builder's store next to the artifacts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Coredump {
    pub module: String,
    /// The file name the trap message names (`… [coredump: <file>]`).
    pub file: String,
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChecksReport {
    pub change_request: String,
    /// The commit that was checked. A merge needs a green report for exactly
    /// the commit being merged.
    pub sha: String,
    pub ok: bool,
    pub sandbox: String,
    pub isolation: Isolation,
    pub started_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub modules: Vec<ModuleRef>,
    pub steps: Vec<StepReport>,
    pub artifacts: Vec<Artifact>,
    #[serde(default)]
    pub coredumps: Vec<Coredump>,
    /// Set when the only failed step is `perf` and an admin accepted the
    /// slowdown for this commit with a step-up (E11-11); `ok` is then true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perf_accepted: Option<PerfAccepted>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PerfAccepted {
    pub by: uuid::Uuid,
    pub reason: String,
    pub at: DateTime<Utc>,
}

impl ChecksReport {
    pub fn failed_steps(&self) -> impl Iterator<Item = &StepReport> {
        self.steps.iter().filter(|s| s.status == StepStatus::Failed)
    }
}

/// `test-host` scenarios: where the job finds things, as the sandbox sees them.
#[derive(Debug, Clone)]
pub struct TestHostSetup {
    /// The preview database, as reachable from the sandbox.
    pub database_url: String,
    /// The core `schemas/` directory inside the sandbox.
    pub core_schemas: PathBuf,
    /// The core `themes/` directory inside the sandbox: the `goldens` step
    /// renders pages. `None` skips it.
    pub core_themes: Option<PathBuf>,
}

/// The migration dry-run, run by the builder against the preview database.
#[derive(Debug, Clone)]
pub struct MigrationDryRun {
    pub database_url: String,
    /// Core `schemas/` as the builder sees it.
    pub core_schemas: PathBuf,
    /// The site's `main` checkout, whose schemas are applied first.
    pub base_site: PathBuf,
    /// When set, a change with a backfill is also tried on a production
    /// clone (E11-12).
    pub clone: Option<crate::clone::CloneDryRun>,
}

#[derive(Debug, Clone)]
pub struct ChecksConfig {
    /// Builder-owned store for built components, `<dir>/<cr>/<sha>/<id>.wasm`.
    /// The sandbox can't write here, so what was checked is what ships.
    pub artifacts_dir: PathBuf,
    pub step_timeout: Duration,
    pub test_host: Option<TestHostSetup>,
    pub migrations: Option<MigrationDryRun>,
    pub cargo_deny: bool,
    pub gitleaks: bool,
    /// Whether merges (and startup) queue a warm build of `main` for new
    /// change requests to start from (E11-04).
    pub warm_base: bool,
    /// The crate mirror (E11-09): the `crates` step checks the lockfile
    /// against it. `None` skips the step.
    pub mirror: Option<crate::mirror::MirrorConfig>,
    /// The perf budget (E11-11): `None` skips the `perf` step.
    pub perf: Option<PerfBudget>,
}

/// The `perf` step's settings: the change request's pages against `main`'s.
#[derive(Debug, Clone)]
pub struct PerfBudget {
    /// The site repo; the baseline is its `main`.
    pub site: PathBuf,
    /// Core `themes/` as the sandbox sees it.
    pub core_themes: PathBuf,
    /// A route regresses when its p95 is more than this fraction worse…
    pub threshold: f64,
    /// …and at least this many milliseconds worse (sub-millisecond pages
    /// jitter by more than 15% on their own).
    pub min_delta_ms: f64,
    pub requests: usize,
    pub concurrency: usize,
    /// Alternating rounds (main, change request, main, …); each route's best
    /// p95 counts, which discounts a noisy moment on the host.
    pub rounds: usize,
}

impl PerfBudget {
    /// Whether a page whose p95 was `main_ms` on main regressed at `cr_ms`.
    pub fn regressed(&self, main_ms: f64, cr_ms: f64) -> bool {
        cr_ms > main_ms * (1.0 + self.threshold) && cr_ms - main_ms >= self.min_delta_ms
    }

    pub fn new(site: &Path, core_themes: &Path) -> Self {
        Self {
            site: site.to_path_buf(),
            core_themes: core_themes.to_path_buf(),
            threshold: 0.15,
            min_delta_ms: 2.0,
            requests: 100,
            concurrency: 4,
            rounds: 3,
        }
    }
}

impl Default for ChecksConfig {
    fn default() -> Self {
        Self {
            artifacts_dir: "./data/cache/artifacts".into(),
            step_timeout: Duration::from_secs(900),
            test_host: None,
            migrations: None,
            cargo_deny: false,
            gitleaks: false,
            warm_base: true,
            mirror: None,
            perf: None,
        }
    }
}

/// Finds the site's modules: every `modules/<dir>/module.toml`.
pub fn discover_modules(site: &Path) -> anyhow::Result<Vec<ModuleRef>> {
    let mut modules = Vec::new();
    let Ok(entries) = std::fs::read_dir(site.join("modules")) else {
        return Ok(modules);
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let manifest = dir.join("module.toml");
        if !std::fs::symlink_metadata(&manifest).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let m = cms_core::extension::Manifest::parse(&read_site_text(site, &manifest)?)
            .map_err(|e| anyhow::anyhow!("{}: {e}", manifest.display()))?;
        let cargo: toml::Table = toml::from_str(&read_site_text(site, &dir.join("Cargo.toml"))?)?;
        let package = cargo
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or(&m.id)
            .to_string();
        // The package name becomes a file name in the target dir and a `-p`
        // argument, so hold it to Cargo's own grammar.
        anyhow::ensure!(
            !package.is_empty()
                && package.len() <= 64
                && package
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "{}: the package name `{package}` isn't a valid Cargo package name",
            dir.join("Cargo.toml").display()
        );
        let mut id_chars = m.id.chars();
        anyhow::ensure!(
            id_chars.next().is_some_and(|c| c.is_ascii_lowercase())
                && id_chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
            "{}: the module id `{}` must match [a-z][a-z0-9_]*",
            manifest.display(),
            m.id
        );
        modules.push(ModuleRef {
            id: m.id,
            dir: entry.file_name().to_string_lossy().into_owned(),
            package,
        });
    }
    modules.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(modules)
}

/// Runs the gate on `worktree` (the builder's path to the change request's
/// checkout, already committed at `sha`).
pub async fn run(
    backend: &dyn SandboxBackend,
    change_request: &str,
    worktree: &Path,
    sha: &str,
    config: &ChecksConfig,
) -> ChecksReport {
    let started_at = Utc::now();
    let started = Instant::now();
    let mut steps = Vec::new();
    let mut artifacts = Vec::new();
    let mut coredumps = Vec::new();
    let paths = backend.job_paths(change_request);
    let modules = match discover_modules(worktree) {
        Ok(m) => m,
        Err(e) => {
            steps.push(StepReport {
                name: "modules".into(),
                module: None,
                status: StepStatus::Failed,
                duration_ms: 0,
                summary: format!("A module manifest is invalid: {e:#}"),
                diagnostics: Vec::new(),
                log: String::new(),
            });
            Vec::new()
        }
    };
    let job = |args: Vec<String>| SandboxJob {
        change_request: change_request.to_string(),
        program: Program::Cargo,
        args,
        env: Vec::new(),
        timeout: config.step_timeout,
        needs_database: false,
    };
    let strs = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    if let Some(mirror) = &config.mirror {
        steps.push(crates_step(worktree, mirror));
    }

    // Pattern rules over new lines of module code and templates (E11-11).
    if let Some(dry) = &config.migrations {
        let started = Instant::now();
        let diagnostics = crate::rules::check(worktree, &dry.base_site);
        let errors = diagnostics.iter().filter(|d| d.level == "error").count();
        let warnings = diagnostics.len() - errors;
        steps.push(StepReport {
            name: "rules".into(),
            module: None,
            status: if errors == 0 {
                StepStatus::Passed
            } else {
                StepStatus::Failed
            },
            duration_ms: started.elapsed().as_millis() as u64,
            summary: match (errors, warnings) {
                (0, 0) => "Passed.".into(),
                (0, w) => format!("Passed, with {w} warnings."),
                (e, w) => format!("Failed: {e} errors, {w} warnings."),
            },
            diagnostics,
            log: String::new(),
        });
    }

    // Do the READMEs and the code still say what the manifests do (E12-16)?
    // Warnings only.
    if !modules.is_empty() {
        let diagnostics = crate::drift::check(worktree);
        steps.push(StepReport {
            name: "drift".into(),
            module: None,
            status: StepStatus::Passed,
            duration_ms: 0,
            summary: if diagnostics.is_empty() {
                "Passed.".into()
            } else {
                format!("Passed, with {} drift warnings.", diagnostics.len())
            },
            diagnostics,
            log: String::new(),
        });
    }

    if !modules.is_empty() {
        // Only the site's modules: `--all` would also format path dependencies
        // (the SDK), which aren't the change request's code.
        let mut args = vec!["fmt".to_string()];
        for m in &modules {
            args.extend(["-p".to_string(), m.package.clone()]);
        }
        args.extend(["--".to_string(), "--check".to_string()]);
        let out = backend.run(&job(args), worktree).await;
        steps.push(step("fmt", None, out, |o| fmt_diagnostics(o, &paths.work)));
    }

    for m in &modules {
        let p = m.package.as_str();
        let out = backend.run(&job(clippy_args(p)), worktree).await;
        steps.push(step("clippy", Some(&m.id), out, |o| {
            cargo_diagnostics(&o.stdout, &paths.work)
        }));

        let out = backend.run(&job(test_args(p)), worktree).await;
        steps.push(step("test-native", Some(&m.id), out, |o| {
            cargo_diagnostics(&o.stdout, &paths.work)
        }));

        let out = backend.run(&job(wasm_args(p)), worktree).await;
        let built = out.as_ref().is_ok_and(|o| o.success);
        steps.push(step("build-wasm", Some(&m.id), out, |o| {
            cargo_diagnostics(&o.stdout, &paths.work)
        }));
        let wasm_name = format!("{}.wasm", p.replace('-', "_"));
        if built {
            let target = backend.host_target_dir(change_request);
            let host = target.join("wasm32-wasip2/release").join(&wasm_name);
            let store = config.artifacts_dir.join(change_request).join(sha);
            match store_artifact(&m.id, &target, &host, &store) {
                Ok(a) => artifacts.push(a),
                Err(e) => steps.push(StepReport {
                    name: "build-wasm".into(),
                    module: Some(m.id.clone()),
                    status: StepStatus::Failed,
                    duration_ms: 0,
                    summary: format!("The build succeeded but {} is missing: {e}", host.display()),
                    diagnostics: Vec::new(),
                    log: String::new(),
                }),
            }
        }

        let scenario = worktree
            .join("modules")
            .join(&m.dir)
            .join("tests/host.toml");
        let step_report = match (&config.test_host, built, scenario.is_file()) {
            (_, _, false) => skipped(
                "test-host",
                Some(&m.id),
                "The module has no tests/host.toml.",
            ),
            (None, _, true) => skipped("test-host", Some(&m.id), "No test database is configured."),
            (_, false, true) => skipped("test-host", Some(&m.id), "The wasm build failed."),
            (Some(th), true, true) => {
                let module_dir = paths.work.join("modules").join(&m.dir);
                let mut args = vec![
                    "--module".to_string(),
                    module_dir.display().to_string(),
                    "--wasm".into(),
                    paths
                        .target
                        .join("wasm32-wasip2/release")
                        .join(&wasm_name)
                        .display()
                        .to_string(),
                    "--schemas".into(),
                    th.core_schemas.display().to_string(),
                ];
                if worktree.join("schemas").is_dir() {
                    args.extend([
                        "--schemas".into(),
                        paths.work.join("schemas").display().to_string(),
                    ]);
                }
                if worktree
                    .join("modules")
                    .join(&m.dir)
                    .join("schemas")
                    .is_dir()
                {
                    args.extend([
                        "--schemas".into(),
                        module_dir.join("schemas").display().to_string(),
                    ]);
                }
                args.extend([
                    "--scenario".into(),
                    module_dir.join("tests/host.toml").display().to_string(),
                    "--coredumps".into(),
                    paths
                        .target
                        .join(COREDUMP_DIR)
                        .join(&m.id)
                        .display()
                        .to_string(),
                    "--json".into(),
                ]);
                // Only this run's dumps are collected afterwards.
                let dumps = backend
                    .host_target_dir(change_request)
                    .join(COREDUMP_DIR)
                    .join(&m.id);
                let _ = std::fs::remove_dir_all(&dumps);
                let job = SandboxJob {
                    change_request: change_request.to_string(),
                    program: Program::TestHost,
                    args,
                    env: vec![("CMS_TEST_DATABASE_URL".into(), th.database_url.clone())],
                    timeout: config.step_timeout,
                    needs_database: true,
                };
                let out = backend.run(&job, worktree).await;
                let store = config.artifacts_dir.join(change_request).join(sha);
                coredumps.extend(store_coredumps(
                    &m.id,
                    &backend.host_target_dir(change_request),
                    &store,
                ));
                step("test-host", Some(&m.id), out, |o| {
                    test_host_diagnostics(&o.stdout)
                })
            }
        };
        steps.push(step_report);

        // A converted plugin's goldens (E16c-11): replayed against the site
        // with the module, scored; a failing golden that isn't waived fails.
        let goldens = worktree.join("modules").join(&m.dir).join("tests/goldens");
        if goldens.is_dir() {
            let report = match (&config.test_host, built) {
                (None, _) => skipped("goldens", Some(&m.id), "No test database is configured."),
                (
                    Some(TestHostSetup {
                        core_themes: None, ..
                    }),
                    _,
                ) => skipped(
                    "goldens",
                    Some(&m.id),
                    "No core themes are configured to render pages with.",
                ),
                (_, false) => skipped("goldens", Some(&m.id), "The wasm build failed."),
                (Some(th), true) => {
                    let module_dir = paths.work.join("modules").join(&m.dir);
                    let job = SandboxJob {
                        change_request: change_request.to_string(),
                        program: Program::TestHost,
                        args: vec![
                            "--goldens".into(),
                            "--module".into(),
                            module_dir.display().to_string(),
                            "--site".into(),
                            paths.work.display().to_string(),
                            "--wasm-dir".into(),
                            paths
                                .target
                                .join("wasm32-wasip2/release")
                                .display()
                                .to_string(),
                            "--schemas".into(),
                            th.core_schemas.display().to_string(),
                            "--themes".into(),
                            th.core_themes
                                .as_ref()
                                .map(|t| t.display().to_string())
                                .unwrap_or_default(),
                            "--json".into(),
                        ],
                        env: vec![("CMS_TEST_DATABASE_URL".into(), th.database_url.clone())],
                        timeout: config.step_timeout,
                        needs_database: true,
                    };
                    let out = backend.run(&job, worktree).await;
                    let score = out
                        .as_ref()
                        .ok()
                        .and_then(|o| serde_json::from_str::<Value>(o.stdout.trim()).ok());
                    let mut report = step("goldens", Some(&m.id), out, goldens_diagnostics);
                    if let Some(s) = score {
                        report.summary = format!(
                            "{} of {} goldens pass ({}%){}.",
                            s["passed"],
                            s["total"],
                            s["percent"],
                            match s["waived"].as_u64() {
                                Some(0) | None => String::new(),
                                Some(n) => format!(", {n} waived"),
                            }
                        );
                    }
                    report
                }
            };
            steps.push(report);
        }
    }

    if let (Some(budget), Some(th)) = (&config.perf, &config.test_host)
        && !modules.is_empty()
    {
        let built = !steps
            .iter()
            .any(|s| s.name == "build-wasm" && s.status == StepStatus::Failed);
        if built {
            let timed = perf_step(
                backend,
                change_request,
                worktree,
                th,
                budget,
                config.step_timeout,
            )
            .await;
            steps.extend(timed);
        } else {
            steps.push(skipped(
                "perf",
                None,
                "A module didn't build, so pages can't be timed.",
            ));
        }
    }

    if let Some(dry) = &config.migrations {
        let report = migration_dry_run(change_request, worktree, dry).await;
        let passed = report.status == StepStatus::Passed;
        steps.push(report);
        // Backfills are also tried on a copy of production (E11-12), once
        // they apply on the preview database.
        if let (true, Some(clone)) = (passed, &dry.clone)
            && let (Ok(base), Ok(next)) = (
                db::load_types(&dry.core_schemas, &dry.base_site),
                db::load_types(&dry.core_schemas, worktree),
            )
            && let Some(step) = crate::clone::run(change_request, &base, &next, clone).await
        {
            steps.push(step);
        }
        // `main`'s checkout is the base for the contract diff too, and for
        // the visual editor's override-survival contract (E16a-10).
        steps.push(contracts_diff(worktree, dry));
        steps.push(crate::theme_contract::step(worktree, &dry.base_site));
        if let Some(step) = design_safety(worktree) {
            steps.push(step);
        }
    }

    if config.cargo_deny {
        if worktree.join("deny.toml").is_file() {
            let out = backend
                .run(
                    &job(strs(&[
                        "deny",
                        "--offline",
                        "check",
                        "bans",
                        "licenses",
                        "sources",
                    ])),
                    worktree,
                )
                .await;
            steps.push(step("deny", None, out, |_| Vec::new()));
        } else {
            steps.push(skipped("deny", None, "The site has no deny.toml."));
        }
    }

    if config.gitleaks {
        let job = SandboxJob {
            change_request: change_request.to_string(),
            program: Program::Gitleaks,
            args: strs(&[
                "dir",
                ".",
                "--no-banner",
                "--redact",
                "--report-format",
                "json",
                "--report-path",
                "-",
                "--exit-code",
                "1",
            ]),
            env: Vec::new(),
            timeout: config.step_timeout,
            needs_database: false,
        };
        let out = backend.run(&job, worktree).await;
        steps.push(step("gitleaks", None, out, |o| {
            gitleaks_diagnostics(&o.stdout)
        }));
    }

    let ok = !steps.iter().any(|s| s.status == StepStatus::Failed);
    ChecksReport {
        change_request: change_request.to_string(),
        sha: sha.to_string(),
        ok,
        sandbox: backend.name().to_string(),
        isolation: backend.isolation(),
        started_at,
        duration_ms: started.elapsed().as_millis() as u64,
        modules,
        steps,
        artifacts,
        coredumps,
        perf_accepted: None,
    }
}

/// One route's timing from `test-host --perf`.
#[derive(Debug, Clone, Deserialize)]
struct RouteTiming {
    /// `home` or `<type>#<n>`: matches the same page across databases.
    key: String,
    path: String,
    status: u16,
    errors: usize,
    p95_ms: f64,
    #[serde(default)]
    a11y: std::collections::BTreeMap<String, A11yFinding>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct A11yFinding {
    count: usize,
    example: String,
}

/// The perf budget (E11-11): times the site's pages on `main` and on the
/// change request, alternately, in the sandbox (`test-host --perf`). A page
/// whose best p95 is more than the threshold (and the minimum delta) worse,
/// or that fails where `main`'s doesn't, fails the step. Only a human can
/// accept that, with a step-up (`cms_core::agent::accept_perf`).
///
/// The same pages' static accessibility findings make the `a11y` step: a
/// rule a page breaks more often than on `main` fails it.
pub(crate) async fn perf_step(
    backend: &dyn SandboxBackend,
    change_request: &str,
    worktree: &Path,
    th: &TestHostSetup,
    budget: &PerfBudget,
    timeout: Duration,
) -> Vec<StepReport> {
    let started = Instant::now();
    let base_id = crate::sandbox::cache::BASE;
    let finish = |status, summary: String, diagnostics, log: String| StepReport {
        name: "perf".into(),
        module: None,
        status,
        duration_ms: started.elapsed().as_millis() as u64,
        summary,
        diagnostics,
        log: trim_output(&log, 16_000),
    };
    // `main` as a throwaway export the sandbox can see (no branch), built
    // like the change request (the warm base makes this incremental).
    let base = match crate::worktree::SiteRepo::open(&budget.site)
        .and_then(|site| site.export_main(base_id))
    {
        Ok(dir) => dir,
        Err(e) => {
            return vec![skipped(
                "perf",
                None,
                &format!("main couldn't be checked out to compare: {e}"),
            )];
        }
    };
    let cleanup = || {
        if let Ok(site) = crate::worktree::SiteRepo::open(&budget.site) {
            let _ = site.remove_export(base_id);
        }
    };
    for m in discover_modules(&base).unwrap_or_default() {
        let job = SandboxJob {
            change_request: base_id.to_string(),
            program: Program::Cargo,
            args: wasm_args(&m.package),
            env: Vec::new(),
            timeout,
            needs_database: false,
        };
        if !backend.run(&job, &base).await.is_ok_and(|o| o.success) {
            cleanup();
            return vec![skipped(
                "perf",
                None,
                "main's modules didn't build, so there's nothing to compare with.",
            )];
        }
    }
    let timing_job = |id: &str| {
        let paths = backend.job_paths(id);
        SandboxJob {
            change_request: id.to_string(),
            program: Program::TestHost,
            args: vec![
                "--perf".into(),
                "--site".into(),
                paths.work.display().to_string(),
                "--wasm-dir".into(),
                paths
                    .target
                    .join("wasm32-wasip2/release")
                    .display()
                    .to_string(),
                "--schemas".into(),
                th.core_schemas.display().to_string(),
                "--themes".into(),
                budget.core_themes.display().to_string(),
                "--requests".into(),
                budget.requests.to_string(),
                "--concurrency".into(),
                budget.concurrency.to_string(),
                "--json".into(),
            ],
            env: vec![("CMS_TEST_DATABASE_URL".into(), th.database_url.clone())],
            timeout,
            needs_database: true,
        }
    };
    let mut best: [std::collections::BTreeMap<String, RouteTiming>; 2] = Default::default();
    let mut log = String::new();
    for round in 0..budget.rounds.max(1) {
        for (side, (id, tree)) in [(base_id, base.as_path()), (change_request, worktree)]
            .into_iter()
            .enumerate()
        {
            let out = backend.run(&timing_job(id), tree).await;
            let parsed = out
                .as_ref()
                .ok()
                .filter(|o| o.success)
                .and_then(|o| serde_json::from_str::<Vec<RouteTiming>>(o.stdout.trim()).ok());
            let Some(timings) = parsed else {
                cleanup();
                let why = match &out {
                    Ok(o) => trim_output(o.stderr.trim(), 4000),
                    Err(e) => e.to_string(),
                };
                let whose = if side == 0 {
                    "main"
                } else {
                    "the change request"
                };
                return vec![finish(
                    StepStatus::Failed,
                    format!("The pages of {whose} couldn't be timed."),
                    Vec::new(),
                    why,
                )];
            };
            for t in timings {
                let keep = best[side]
                    .get(&t.key)
                    .is_none_or(|b| t.p95_ms < b.p95_ms || t.errors > 0);
                if keep {
                    best[side].insert(t.key.clone(), t);
                }
            }
        }
        log.push_str(&format!("round {} done\n", round + 1));
    }
    cleanup();
    let [main, cand] = best;
    let mut diagnostics = Vec::new();
    log.push_str("p95 in ms, main → change request:\n");
    for (key, c) in &cand {
        let path = &c.path;
        let Some(b) = main.get(key) else {
            log.push_str(&format!("{path}: new, {:.2}\n", c.p95_ms));
            continue;
        };
        log.push_str(&format!("{path}: {:.2} → {:.2}\n", b.p95_ms, c.p95_ms));
        if c.errors > 0 && b.errors == 0 {
            diagnostics.push(Diagnostic {
                level: "error".into(),
                message: format!("GET {path} answers {} (on main: {})", c.status, b.status),
                ..Diagnostic::default()
            });
        } else if budget.regressed(b.p95_ms, c.p95_ms) {
            diagnostics.push(Diagnostic {
                level: "error".into(),
                message: format!(
                    "GET {path}: p95 {:.1} ms, {:.1} ms on main (+{:.0}%)",
                    c.p95_ms,
                    b.p95_ms,
                    (c.p95_ms / b.p95_ms.max(0.001) - 1.0) * 100.0
                ),
                ..Diagnostic::default()
            });
        }
    }
    let perf = if diagnostics.is_empty() {
        finish(
            StepStatus::Passed,
            format!(
                "Passed: {} pages within {:.0}% of main.",
                cand.len(),
                budget.threshold * 100.0
            ),
            diagnostics,
            log,
        )
    } else {
        let n = diagnostics.len();
        finish(
            StepStatus::Failed,
            format!(
                "Failed: {n} pages are slower than main by more than {:.0}% (p95), or broke. Only an admin can accept this, with a step-up.",
                budget.threshold * 100.0
            ),
            diagnostics,
            log,
        )
    };
    let mut a11y = Vec::new();
    for (key, c) in &cand {
        for (rule, f) in &c.a11y {
            let before = main
                .get(key)
                .and_then(|b| b.a11y.get(rule))
                .map_or(0, |b| b.count);
            if f.count > before {
                a11y.push(Diagnostic {
                    level: "error".into(),
                    code: Some(rule.clone()),
                    message: format!(
                        "GET {}: {rule}, {} more than on main, e.g. {}",
                        c.path,
                        f.count - before,
                        f.example
                    ),
                    ..Diagnostic::default()
                });
            }
        }
    }
    let a11y = StepReport {
        name: "a11y".into(),
        module: None,
        status: if a11y.is_empty() {
            StepStatus::Passed
        } else {
            StepStatus::Failed
        },
        duration_ms: 0,
        summary: if a11y.is_empty() {
            format!(
                "Passed: no new accessibility problems on {} pages.",
                cand.len()
            )
        } else {
            format!("Failed: {} new accessibility problems.", a11y.len())
        },
        diagnostics: a11y,
        log: String::new(),
    };
    vec![perf, a11y]
}

/// Every crates.io package in `Cargo.lock` must be allow-listed and served by
/// the mirror (E11-09). Data only: the lockfile is read, never resolved here.
/// The sandbox enforces the same rules by resolving only from the mirror;
/// this step says why a crate isn't there.
fn crates_step(worktree: &Path, mirror: &crate::mirror::MirrorConfig) -> StepReport {
    let started = Instant::now();
    let finish = |status, summary: String, diagnostics| StepReport {
        name: "crates".into(),
        module: None,
        status,
        duration_ms: started.elapsed().as_millis() as u64,
        summary,
        diagnostics,
        log: String::new(),
    };
    let state = match crate::mirror::MirrorState::load(&mirror.dir) {
        Ok(Some(s)) => s,
        Ok(None) => {
            return finish(
                StepStatus::Failed,
                "The crate mirror hasn't synced yet, so no crate can be checked.".into(),
                Vec::new(),
            );
        }
        Err(e) => {
            return finish(
                StepStatus::Failed,
                format!("The crate mirror's state is unreadable: {e:#}"),
                Vec::new(),
            );
        }
    };
    let lock = worktree.join("Cargo.lock");
    if !std::fs::symlink_metadata(&lock).is_ok_and(|m| m.is_file()) {
        return skipped(
            "crates",
            None,
            "The site has no Cargo.lock; builds resolve from the mirror only.",
        );
    }
    let text = match read_site_text(worktree, &lock) {
        Ok(t) => t,
        Err(e) => {
            return finish(
                StepStatus::Failed,
                format!("Cargo.lock can't be read: {e}"),
                Vec::new(),
            );
        }
    };
    match crate::mirror::check_lockfile(&text, &state, &state.allowed) {
        Ok(diags) => {
            let errors = diags.iter().filter(|d| d.level == "error").count();
            if errors == 0 {
                finish(StepStatus::Passed, "Passed.".into(), diags)
            } else {
                finish(
                    StepStatus::Failed,
                    format!("Failed: {errors} crates aren't available from the mirror."),
                    diags,
                )
            }
        }
        Err(e) => finish(StepStatus::Failed, format!("{e:#}"), Vec::new()),
    }
}

/// The gate's cargo invocations per module. The warm build ([`warm`]) runs the
/// same ones, so their fingerprints match.
fn clippy_args(package: &str) -> Vec<String> {
    owned(&[
        "clippy",
        "--offline",
        "-p",
        package,
        "--all-targets",
        "--message-format=json",
        "--",
        "-D",
        "warnings",
    ])
}

fn test_args(package: &str) -> Vec<String> {
    owned(&["test", "--offline", "-p", package, "--message-format=json"])
}

fn wasm_args(package: &str) -> Vec<String> {
    owned(&[
        "build",
        "--offline",
        "--release",
        "--target",
        "wasm32-wasip2",
        "-p",
        package,
        "--message-format=json",
    ])
}

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| s.to_string()).collect()
}

/// What a warm build did.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Warmed {
    pub modules: usize,
    /// Cargo invocations that failed (a broken `main` warms what it can).
    pub failed: usize,
    /// The first failure's output, trimmed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub duration_ms: u64,
}

/// Builds every module of the checkout at `worktree` the way [`run`] does
/// (clippy, the native test binaries, the wasm build), into `id`'s target
/// directory, without running anything the builds produce.
pub async fn warm(
    backend: &dyn SandboxBackend,
    id: &str,
    worktree: &Path,
    config: &ChecksConfig,
) -> Warmed {
    let started = Instant::now();
    let modules = discover_modules(worktree).unwrap_or_default();
    let mut failed = 0;
    let mut error = None;
    for m in &modules {
        let mut test = test_args(&m.package);
        test.push("--no-run".into());
        for args in [clippy_args(&m.package), test, wasm_args(&m.package)] {
            let job = SandboxJob {
                change_request: id.to_string(),
                program: Program::Cargo,
                args,
                env: Vec::new(),
                timeout: config.step_timeout,
                needs_database: false,
            };
            let why = match backend.run(&job, worktree).await {
                Ok(o) if o.success => continue,
                Ok(o) => trim_output(o.stderr.trim(), 4000),
                Err(e) => e.to_string(),
            };
            failed += 1;
            error.get_or_insert(why);
        }
    }
    Warmed {
        modules: modules.len(),
        failed,
        error,
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

fn skipped(name: &str, module: Option<&str>, why: &str) -> StepReport {
    StepReport {
        name: name.into(),
        module: module.map(str::to_string),
        status: StepStatus::Skipped,
        duration_ms: 0,
        summary: why.into(),
        diagnostics: Vec::new(),
        log: String::new(),
    }
}

fn step(
    name: &str,
    module: Option<&str>,
    out: std::io::Result<SandboxOutput>,
    diagnostics: impl FnOnce(&SandboxOutput) -> Vec<Diagnostic>,
) -> StepReport {
    let module = module.map(str::to_string);
    let out = match out {
        Ok(o) => o,
        Err(e) => {
            return StepReport {
                name: name.into(),
                module,
                status: StepStatus::Failed,
                duration_ms: 0,
                summary: format!("The sandbox couldn't run this step: {e}"),
                diagnostics: Vec::new(),
                log: String::new(),
            };
        }
    };
    let diags = diagnostics(&out);
    let errors = diags.iter().filter(|d| d.level == "error").count();
    let warnings = diags.iter().filter(|d| d.level == "warning").count();
    let summary = if out.timed_out {
        format!("Stopped after {}s (time cap).", out.elapsed_ms / 1000)
    } else if out.success {
        "Passed.".to_string()
    } else if errors + warnings > 0 {
        format!("Failed: {errors} errors, {warnings} warnings.")
    } else {
        format!(
            "Failed (exit code {}).",
            out.exit_code.map_or("none".into(), |c| c.to_string())
        )
    };
    // JSON message lines are in the diagnostics; keep the human-readable rest.
    let human: String = out
        .stdout
        .lines()
        .filter(|l| !l.starts_with('{'))
        .collect::<Vec<_>>()
        .join("\n");
    let log = trim_output(&format!("{}\n{}", out.stderr.trim(), human.trim()), 16_000);
    StepReport {
        name: name.into(),
        module,
        status: if out.success {
            StepStatus::Passed
        } else {
            StepStatus::Failed
        },
        duration_ms: out.elapsed_ms,
        summary,
        diagnostics: diags,
        log: log.trim().to_string(),
    }
}

/// Copies a built component out of the sandbox-writable target directory into
/// the builder's store and records the hash of the bytes copied. Later steps
/// (preview, release) read the copy and check it against the hash.
///
/// `built` is under `target`, which sandbox jobs write. No sandbox job runs
/// while this does, but the file or a directory above it may have been left
/// as a symlink to something only the builder can read: those are refused, and
/// the final open doesn't follow links either.
fn store_artifact(
    module: &str,
    target: &Path,
    built: &Path,
    store: &Path,
) -> std::io::Result<Artifact> {
    crate::preview::refuse_symlinks(target, built)?;
    let bytes = read_regular_file(built, MAX_COMPONENT_BYTES)?;
    std::fs::create_dir_all(store)?;
    let path = store.join(format!("{module}.wasm"));
    // Never write through a symlink, and replace rather than modify in place.
    let tmp = store.join(format!(".{module}.wasm.{}", uuid::Uuid::now_v7().simple()));
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, &path)?;
    Ok(Artifact {
        module: module.to_string(),
        path,
        sha256: hex::encode(Sha256::digest(&bytes)),
        bytes: bytes.len() as u64,
    })
}

/// Under a change request's target directory: `<COREDUMP_DIR>/<module>/`.
const COREDUMP_DIR: &str = "coredumps";

/// The most coredumps kept per module and run, and the largest one.
const MAX_COREDUMPS: usize = 10;
const MAX_COREDUMP_BYTES: u64 = 64 * 1024 * 1024;

/// Copies the coredumps one `test-host` run left under the (sandbox-written)
/// target directory into the builder's store. Like [`store_artifact`]: no
/// symlinks, regular files only, a size cap. What can't be copied is skipped
/// with a warning; the trap itself is already in the step's diagnostics.
fn store_coredumps(module: &str, target: &Path, store: &Path) -> Vec<Coredump> {
    let dir = target.join(COREDUMP_DIR).join(module);
    if crate::preview::refuse_symlinks(target, &dir).is_err() {
        tracing::warn!(module, "the coredump directory is a symlink; ignored");
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .filter(|n| {
            n.ends_with(".coredump")
                && n.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
        .collect();
    files.sort();
    let mut out = Vec::new();
    for file in files.into_iter().take(MAX_COREDUMPS) {
        let copied = read_regular_file(&dir.join(&file), MAX_COREDUMP_BYTES).and_then(|bytes| {
            let to_dir = store.join(COREDUMP_DIR);
            std::fs::create_dir_all(&to_dir)?;
            let path = to_dir.join(&file);
            let tmp = to_dir.join(format!(".{file}.{}", uuid::Uuid::now_v7().simple()));
            std::fs::write(&tmp, &bytes)?;
            std::fs::rename(&tmp, &path)?;
            Ok(Coredump {
                module: module.to_string(),
                file,
                path,
                sha256: hex::encode(Sha256::digest(&bytes)),
                bytes: bytes.len() as u64,
            })
        });
        match copied {
            Ok(c) => out.push(c),
            Err(e) => tracing::warn!(module, error = %e, "couldn't keep a coredump"),
        }
    }
    out
}

/// Reads a small text file from the site repo. A committed symlink (from a
/// merge or an external commit) must not make the builder read its own files.
fn read_site_text(site: &Path, path: &Path) -> std::io::Result<String> {
    crate::preview::refuse_symlinks(site, path)?;
    let bytes = read_regular_file(path, 1024 * 1024)?;
    String::from_utf8(bytes).map_err(std::io::Error::other)
}

/// The largest component the builder will copy out of the sandbox.
const MAX_COMPONENT_BYTES: u64 = 64 * 1024 * 1024;

/// Reads a regular file without following a symlink at the last component,
/// refusing anything larger than `max` bytes.
fn read_regular_file(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK: opening a FIFO a job left behind must not hang the builder.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > max {
        return Err(std::io::Error::other(format!(
            "{} isn't a regular file of at most {max} bytes",
            path.display()
        )));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(std::io::Error::other(format!(
            "{} grew past {max} bytes",
            path.display()
        )));
    }
    Ok(bytes)
}

/// Reads a stored component and checks it against the hash in the checks
/// report it came from.
pub fn verified_bytes(artifact: &Artifact) -> anyhow::Result<Vec<u8>> {
    let bytes = std::fs::read(&artifact.path)
        .map_err(|e| anyhow::anyhow!("{}: {e}", artifact.path.display()))?;
    let hash = hex::encode(Sha256::digest(&bytes));
    anyhow::ensure!(
        hash == artifact.sha256,
        "{} changed since the checks ran (sha256 {hash}, checked {})",
        artifact.path.display(),
        artifact.sha256
    );
    Ok(bytes)
}

/// Makes a job-side path relative to the site repo.
fn relative(path: &str, work: &Path) -> String {
    let work = work.display().to_string();
    path.strip_prefix(&work)
        .map(|p| p.trim_start_matches('/'))
        .unwrap_or(path)
        .to_string()
}

/// `cargo --message-format=json` compiler messages.
pub fn cargo_diagnostics(stdout: &str, work: &Path) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for line in stdout.lines().filter(|l| l.starts_with('{')) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("reason").and_then(Value::as_str) != Some("compiler-message") {
            continue;
        }
        let Some(msg) = v.get("message") else {
            continue;
        };
        let level = msg.get("level").and_then(Value::as_str).unwrap_or("error");
        if level == "failure-note" {
            continue;
        }
        let span = msg.get("spans").and_then(Value::as_array).and_then(|s| {
            s.iter()
                .find(|sp| sp.get("is_primary").and_then(Value::as_bool) == Some(true))
        });
        let diag = Diagnostic {
            level: level.to_string(),
            message: msg
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            code: msg
                .get("code")
                .and_then(|c| c.get("code"))
                .and_then(Value::as_str)
                .map(str::to_string),
            file: span
                .and_then(|s| s.get("file_name"))
                .and_then(Value::as_str)
                .map(|f| relative(f, work)),
            line: span
                .and_then(|s| s.get("line_start"))
                .and_then(Value::as_u64)
                .map(|n| n as u32),
            column: span
                .and_then(|s| s.get("column_start"))
                .and_then(Value::as_u64)
                .map(|n| n as u32),
            rendered: msg
                .get("rendered")
                .and_then(Value::as_str)
                .map(|r| trim_output(r, 4000)),
        };
        if !out.contains(&diag) {
            out.push(diag);
        }
    }
    out
}

/// `cargo fmt --check` prints `Diff in <file>:<line>:` per hunk.
fn fmt_diagnostics(out: &SandboxOutput, work: &Path) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    for line in out.stdout.lines().chain(out.stderr.lines()) {
        let Some(rest) = line.strip_prefix("Diff in ") else {
            continue;
        };
        let rest = rest.trim_end_matches(':');
        let (file, line_no) = match rest.rsplit_once(':') {
            Some((f, n)) if n.chars().all(|c| c.is_ascii_digit()) => (f, n.parse().ok()),
            _ => (rest, None),
        };
        diags.push(Diagnostic {
            level: "error".into(),
            message: "not formatted with rustfmt".into(),
            file: Some(relative(file, work)),
            line: line_no,
            ..Diagnostic::default()
        });
    }
    diags
}

/// `test-host --json`: `[{name, passed, failures}]`.
/// A failing golden (not waived) per diagnostic.
fn goldens_diagnostics(out: &SandboxOutput) -> Vec<Diagnostic> {
    let Ok(score) = serde_json::from_str::<Value>(out.stdout.trim()) else {
        return Vec::new();
    };
    score["outcomes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["passed"] == false && o["waived"].is_null())
        .map(|o| Diagnostic {
            level: "error".into(),
            message: format!(
                "golden “{}” ({}) failed: {}",
                o["id"].as_str().unwrap_or("?"),
                o["mode"].as_str().unwrap_or("?"),
                o["reasons"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
            ..Diagnostic::default()
        })
        .collect()
}

fn test_host_diagnostics(stdout: &str) -> Vec<Diagnostic> {
    let Ok(results) = serde_json::from_str::<Vec<Value>>(stdout.trim()) else {
        return Vec::new();
    };
    results
        .iter()
        .filter(|r| r.get("passed").and_then(Value::as_bool) == Some(false))
        .map(|r| {
            let failures: Vec<&str> = r
                .get("failures")
                .and_then(Value::as_array)
                .map(|f| f.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            Diagnostic {
                level: "error".into(),
                message: format!(
                    "scenario “{}” failed: {}",
                    r.get("name").and_then(Value::as_str).unwrap_or("?"),
                    failures.join("; ")
                ),
                ..Diagnostic::default()
            }
        })
        .collect()
}

/// gitleaks JSON findings. Secrets are redacted by `--redact`; only the rule,
/// file and line are kept.
fn gitleaks_diagnostics(stdout: &str) -> Vec<Diagnostic> {
    let start = stdout.find('[').unwrap_or(0);
    let Ok(findings) = serde_json::from_str::<Vec<Value>>(stdout[start..].trim()) else {
        return Vec::new();
    };
    findings
        .iter()
        .map(|f| Diagnostic {
            level: "error".into(),
            message: format!(
                "possible secret: {}",
                f.get("Description")
                    .and_then(Value::as_str)
                    .unwrap_or("secret")
            ),
            code: f.get("RuleID").and_then(Value::as_str).map(str::to_string),
            file: f
                .get("File")
                .and_then(Value::as_str)
                .map(|p| p.trim_start_matches("./").to_string()),
            line: f.get("StartLine").and_then(Value::as_u64).map(|n| n as u32),
            ..Diagnostic::default()
        })
        .collect()
}

/// Applies `main`'s schemas, then the change request's, to a scratch schema in
/// the preview database. A destructive change or a broken schema fails here.
async fn migration_dry_run(
    change_request: &str,
    worktree: &Path,
    dry: &MigrationDryRun,
) -> StepReport {
    let started = Instant::now();
    let schema = format!(
        "dryrun_{}_{}",
        cms_core::preview::schema_name(change_request).trim_start_matches("preview_"),
        &uuid::Uuid::now_v7().simple().to_string()[..8]
    );
    let result = async {
        let base = db::load_types(&dry.core_schemas, &dry.base_site)?;
        let next = db::load_types(&dry.core_schemas, worktree)?;
        let admin = db::admin_pool(&dry.database_url).await?;
        db::recreate_schema(&admin, &schema).await?;
        let applied = async {
            let pool = db::schema_pool(&dry.database_url, &schema).await?;
            cms_core::db::migrate(&pool, &base).await?;
            cms_core::db::migrate(&pool, &next).await?;
            pool.close().await;
            anyhow::Ok(next.all().len())
        }
        .await;
        db::drop_schema(&admin, &schema).await?;
        applied
    }
    .await;
    let duration_ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(n) => StepReport {
            name: "migrations".into(),
            module: None,
            status: StepStatus::Passed,
            duration_ms,
            summary: format!("Passed: {n} object types apply on top of main."),
            diagnostics: Vec::new(),
            log: String::new(),
        },
        Err(e) => StepReport {
            name: "migrations".into(),
            module: None,
            status: StepStatus::Failed,
            duration_ms,
            summary: "The schema migration dry-run failed.".into(),
            diagnostics: vec![Diagnostic {
                level: "error".into(),
                message: format!("{e:#}"),
                ..Diagnostic::default()
            }],
            log: String::new(),
        },
    }
}

/// `cms contracts diff` between `main` and the change request (E08-10): a
/// breaking change to a contract fails the gate.
pub fn contracts_diff(worktree: &Path, dry: &MigrationDryRun) -> StepReport {
    use cms_core::extension::contracts;
    let started = Instant::now();
    let result = contracts::load_registry(&dry.core_schemas, &dry.base_site)
        .context("main's registry")
        .and_then(|old| {
            let new = contracts::load_registry(&dry.core_schemas, worktree)?;
            anyhow::Ok(contracts::diff(&old, &new))
        });
    let duration_ms = started.elapsed().as_millis() as u64;
    let (status, summary, diagnostics) = match result {
        Ok(findings) => {
            let breaking = findings.iter().filter(|f| f.breaking).count();
            let diagnostics = findings
                .iter()
                .map(|f| Diagnostic {
                    level: if f.breaking { "error" } else { "note" }.into(),
                    message: format!("{}: {}", f.contract, f.message),
                    code: Some("contract".into()),
                    ..Diagnostic::default()
                })
                .collect();
            if breaking > 0 {
                (
                    StepStatus::Failed,
                    format!(
                        "{breaking} breaking contract change(s): a new major (name@N+1) or a \
                         deprecation is needed."
                    ),
                    diagnostics,
                )
            } else {
                (
                    StepStatus::Passed,
                    format!("Passed: {} compatible contract change(s).", findings.len()),
                    diagnostics,
                )
            }
        }
        Err(e) => (
            StepStatus::Failed,
            "The contract diff couldn't build a registry.".into(),
            vec![Diagnostic {
                level: "error".into(),
                message: format!("{e:#}"),
                ..Diagnostic::default()
            }],
        ),
    };
    StepReport {
        name: "contracts".into(),
        module: None,
        status,
        duration_ms,
        summary,
        diagnostics,
        log: String::new(),
    }
}

/// Design-from-URL's safeguards (E16b-10) on every theme made from a site
/// (one with `design-source.json`): no remote assets, fetched files, copied
/// text or CSS, or the source's name. `None` when no theme was.
pub fn design_safety(worktree: &Path) -> Option<StepReport> {
    let started = Instant::now();
    let mut diagnostics = Vec::new();
    let mut any = false;
    for entry in std::fs::read_dir(worktree.join("themes"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let dir = entry.path();
        // Symlinks are refused by the theme contract; don't follow one here.
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Some(result) = cms_themeconv::design::recheck(&dir) else {
            continue;
        };
        any = true;
        let rel = format!("themes/{}", entry.file_name().to_string_lossy());
        match result {
            Ok(checks) => {
                for c in checks.into_iter().filter(|c| !c.passed) {
                    for f in c.findings {
                        diagnostics.push(Diagnostic {
                            level: "error".into(),
                            message: format!("{}: {f}", c.name),
                            code: Some("design_safety".into()),
                            file: Some(rel.clone()),
                            ..Diagnostic::default()
                        });
                    }
                }
            }
            Err(e) => diagnostics.push(Diagnostic {
                level: "error".into(),
                message: format!("design-source.json can't be read: {e:#}"),
                code: Some("design_safety".into()),
                file: Some(rel),
                ..Diagnostic::default()
            }),
        }
    }
    if !any {
        return None;
    }
    let failed = !diagnostics.is_empty();
    Some(StepReport {
        name: "design-safety".into(),
        module: None,
        status: if failed {
            StepStatus::Failed
        } else {
            StepStatus::Passed
        },
        duration_ms: started.elapsed().as_millis() as u64,
        summary: if failed {
            format!(
                "Failed: {} finding(s) of copying from the source site.",
                diagnostics.len()
            )
        } else {
            "Passed: nothing copied from the source site.".into()
        },
        diagnostics,
        log: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_fails_a_breaking_contract_change() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = |fields: &str, minor: u32| {
            format!(
                "id = \"shop\"\nversion = \"1.0.0\"\ncontract = \"cms@1\"\nlicense = \"MIT\"\n\
                 provides = {{ commands = [\"shop.order@1\"] }}\n\
                 [commands.\"shop.order@1\"]\npermission = \"authenticated\"\nminor = {minor}\n{fields}"
            )
        };
        let write = |dir: &str, text: String| {
            let d = tmp.path().join(dir).join("modules/shop");
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("module.toml"), text).unwrap();
            tmp.path().join(dir)
        };
        let qty = "[commands.\"shop.order@1\".fields]\nqty = { type = \"int\" }\n";
        let base = write("main", manifest(qty, 0));
        let dry = |base: PathBuf| MigrationDryRun {
            database_url: String::new(),
            core_schemas: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
            base_site: base,
            clone: None,
        };
        let required = write(
            "required",
            manifest(
                &format!("{qty}note = {{ type = \"text\", required = true }}\n"),
                1,
            ),
        );
        let step = contracts_diff(&required, &dry(base.clone()));
        assert_eq!(step.status, StepStatus::Failed, "{}", step.summary);
        assert!(
            step.diagnostics
                .iter()
                .any(|d| d.level == "error" && d.message.contains("required field `note` added"))
        );

        let optional = write(
            "optional",
            manifest(&format!("{qty}note = {{ type = \"text\" }}\n"), 1),
        );
        let step = contracts_diff(&optional, &dry(base));
        assert_eq!(step.status, StepStatus::Passed, "{:?}", step.diagnostics);
    }

    #[test]
    fn a_page_regresses_only_past_both_the_fraction_and_the_delta() {
        let b = PerfBudget::new(Path::new("/site"), Path::new("/themes"));
        assert!(b.regressed(20.0, 23.1), "+15.5%, +3.1 ms");
        assert!(!b.regressed(20.0, 22.9), "+14.5%");
        assert!(!b.regressed(1.0, 1.9), "+90% but under 2 ms");
        assert!(b.regressed(1.0, 3.1));
        assert!(!b.regressed(20.0, 19.0));
    }

    #[test]
    fn parses_cargo_json_diagnostics() {
        let line = r#"{"reason":"compiler-message","message":{"level":"warning","message":"unused variable: `x`","code":{"code":"unused_variables"},"spans":[{"file_name":"/work/modules/events/src/lib.rs","line_start":3,"column_start":9,"is_primary":true}],"rendered":"warning: unused variable"}}"#;
        let stdout =
            format!("{line}\n{{\"reason\":\"build-finished\",\"success\":false}}\nnot json\n");
        let d = cargo_diagnostics(&stdout, Path::new("/work"));
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].level, "warning");
        assert_eq!(d[0].file.as_deref(), Some("modules/events/src/lib.rs"));
        assert_eq!(d[0].line, Some(3));
        assert_eq!(d[0].code.as_deref(), Some("unused_variables"));
    }

    #[test]
    fn parses_fmt_and_gitleaks_output() {
        let out = SandboxOutput {
            stdout: "Diff in /work/modules/events/src/lib.rs:12:\n-fn x(){}\n".into(),
            ..SandboxOutput::default()
        };
        let d = fmt_diagnostics(&out, Path::new("/work"));
        assert_eq!(d[0].file.as_deref(), Some("modules/events/src/lib.rs"));
        assert_eq!(d[0].line, Some(12));
        let leaks = r#"[{"Description":"AWS key","RuleID":"aws-access-token","File":"modules/x/src/lib.rs","StartLine":4,"Secret":"REDACTED"}]"#;
        let d = gitleaks_diagnostics(leaks);
        assert_eq!(d[0].code.as_deref(), Some("aws-access-token"));
        assert_eq!(d[0].line, Some(4));
        assert!(!d[0].message.contains("REDACTED"));
    }

    #[test]
    fn parses_test_host_results() {
        let d = test_host_diagnostics(
            r#"[{"name":"capacity","passed":false,"failures":["expected 10, got 11"]},{"name":"ok","passed":true,"failures":[]}]"#,
        );
        assert_eq!(d.len(), 1);
        assert!(d[0].message.contains("capacity") && d[0].message.contains("expected 10"));
    }
}

#[cfg(all(test, unix))]
mod store_tests {
    use super::{discover_modules, store_artifact};
    use std::os::unix::fs::symlink;

    #[test]
    fn a_planted_symlink_in_the_target_dir_is_not_copied() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        let release = target.join("wasm32-wasip2/release");
        std::fs::create_dir_all(&release).unwrap();
        let secret = tmp.path().join("builder-only.env");
        std::fs::write(&secret, "LLM_KEY=x").unwrap();
        let store = tmp.path().join("store");

        // The component itself is a link.
        symlink(&secret, release.join("events.wasm")).unwrap();
        assert!(store_artifact("events", &target, &release.join("events.wasm"), &store).is_err());

        // A directory above it is a link.
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("events.wasm"), b"\0asm").unwrap();
        std::fs::remove_dir_all(target.join("wasm32-wasip2")).unwrap();
        std::fs::create_dir_all(target.join("wasm32-wasip2")).unwrap();
        symlink(&elsewhere, &release).unwrap();
        assert!(store_artifact("events", &target, &release.join("events.wasm"), &store).is_err());
        assert!(!store.join("events.wasm").exists());

        // A FIFO doesn't hang the copy.
        std::fs::remove_file(&release).unwrap();
        std::fs::create_dir_all(&release).unwrap();
        let fifo = std::ffi::CString::new(release.join("events.wasm").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(store_artifact("events", &target, &release.join("events.wasm"), &store).is_err());
        std::fs::remove_file(release.join("events.wasm")).unwrap();

        // A plain file is copied and hashed.
        std::fs::write(release.join("events.wasm"), b"\0asm").unwrap();
        let a = store_artifact("events", &target, &release.join("events.wasm"), &store).unwrap();
        assert_eq!(a.bytes, 4);
    }

    #[test]
    fn a_symlinked_module_manifest_is_not_read() {
        let tmp = tempfile::tempdir().unwrap();
        let site = tmp.path().join("site");
        let module = site.join("modules/events");
        std::fs::create_dir_all(&module).unwrap();
        let secret = tmp.path().join("builder.toml");
        // A valid manifest, so only the symlink can make discovery fail.
        std::fs::copy(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../examples/modules/events/module.toml"
            ),
            &secret,
        )
        .unwrap();
        symlink(&secret, module.join("module.toml")).unwrap();
        // A symlinked manifest isn't a module at all.
        assert!(discover_modules(&site).unwrap().is_empty());
        // A plain manifest next to a symlinked Cargo.toml is refused.
        std::fs::remove_file(module.join("module.toml")).unwrap();
        std::fs::copy(&secret, module.join("module.toml")).unwrap();
        std::fs::write(
            tmp.path().join("Cargo.toml"),
            "[package]\nname = \"events\"\n",
        )
        .unwrap();
        std::fs::copy(tmp.path().join("Cargo.toml"), module.join("Cargo.toml")).unwrap();
        assert_eq!(discover_modules(&site).unwrap().len(), 1);
        std::fs::remove_file(module.join("Cargo.toml")).unwrap();
        symlink(tmp.path().join("Cargo.toml"), module.join("Cargo.toml")).unwrap();
        let err = discover_modules(&site).unwrap_err().to_string();
        assert!(err.contains("symlink"), "{err}");
    }
}
