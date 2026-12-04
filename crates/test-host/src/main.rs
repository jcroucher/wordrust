//! `test-host`: runs a module's host-level scenarios against a real Postgres
//! database, with the module compiled to wasm32-wasip2 and run by `cms-host`
//! exactly as the site would run it (E09-10).
//!
//! Native `cargo test` with `cms_sdk::testing::MemSite` checks a module's logic;
//! these scenarios check it against the real host: transactions, grants, the
//! generated tables and concurrency. The builder runs them in the sandbox
//! against a preview database.
//!
//! ```text
//! test-host --module modules/events --wasm target/.../events.wasm \
//!           --schemas schemas --schemas modules/events/schemas \
//!           --scenario modules/events/tests/host.toml
//! ```
//!
//! Each run uses a fresh Postgres schema, dropped afterwards (`--keep` keeps it).
//!
//! `--perf` instead times the site's pages for the checks gate's perf budget
//! (E11-11, [`perf`]):
//!
//! ```text
//! test-host --perf --site . --wasm-dir target/wasm32-wasip2/release \
//!           --schemas /opt/wordrust/schemas --themes /opt/wordrust/themes
//! ```

mod a11y;
mod goldens;
mod perf;
mod scenario;

use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;

use anyhow::Context;
use clap::Parser;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Run a module's scenarios against Postgres through the real module host"
)]
struct Cli {
    /// The module directory (holds module.toml).
    #[arg(long, required_unless_present_any = ["perf"])]
    module: Option<PathBuf>,
    /// The compiled component. Defaults to `<module>/<id>.wasm`.
    #[arg(long)]
    wasm: Option<PathBuf>,
    /// Schema directories: core `schemas/` and the module's `schemas/`.
    #[arg(long = "schemas", required = true)]
    schemas: Vec<PathBuf>,
    /// Scenario files (TOML). Defaults to `<module>/tests/host.toml`.
    #[arg(long = "scenario")]
    scenarios: Vec<PathBuf>,
    /// Postgres URL of a database the runner may create schemas in.
    #[arg(
        long,
        env = "CMS_TEST_DATABASE_URL",
        default_value = "postgres:///wordrust_test?host=/tmp"
    )]
    database_url: String,
    /// Print the results as JSON (for the builder) instead of text.
    #[arg(long)]
    json: bool,
    /// Keep the schema after the run, for debugging.
    #[arg(long)]
    keep: bool,
    /// Write a coredump here for every trap (E09-14). Scenario results name
    /// the files.
    #[arg(long)]
    coredumps: Option<PathBuf>,
    /// Time the site's pages instead of running scenarios (E11-11).
    #[arg(long)]
    perf: bool,
    /// Replay `--module`'s goldens against the site instead (E16c-11).
    #[arg(long, requires = "module")]
    goldens: bool,
    /// `--perf`, `--goldens`: the site checkout.
    #[arg(long)]
    site: Option<PathBuf>,
    /// `--perf`, `--goldens`: where the site's modules were built for wasm32-wasip2.
    #[arg(long)]
    wasm_dir: Option<PathBuf>,
    /// `--perf`, `--goldens`: core themes, for a site without its own.
    #[arg(long)]
    themes: Option<PathBuf>,
    /// `--perf`: timed requests per route.
    #[arg(long, default_value_t = 200)]
    requests: usize,
    /// `--perf`: requests in flight at once.
    #[arg(long, default_value_t = 4)]
    concurrency: usize,
}

/// A new schema in the database at `url`: its name, an admin pool, and a
/// pool whose search path is the schema.
async fn fresh_schema(url: &str) -> anyhow::Result<(String, sqlx::PgPool, sqlx::PgPool)> {
    let schema = format!("testhost_{}", uuid::Uuid::now_v7().simple());
    let mut options = PgConnectOptions::from_str(url)?;
    if !url.contains('@') {
        options = options.username(&std::env::var("USER").unwrap_or_else(|_| "postgres".into()));
    }
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await?;
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}")))
        .execute(&admin)
        .await?;
    let pool = PgPoolOptions::new()
        .max_connections(16)
        .connect_with(options.options([("search_path", schema.as_str())]))
        .await?;
    Ok((schema, admin, pool))
}

async fn run_perf(cli: &Cli) -> anyhow::Result<bool> {
    let missing = |what: &str| anyhow::anyhow!("--perf needs --{what}");
    let args = perf::PerfArgs {
        site: cli.site.clone().ok_or_else(|| missing("site"))?,
        wasm_dir: cli.wasm_dir.clone().ok_or_else(|| missing("wasm-dir"))?,
        core_schemas: cli
            .schemas
            .first()
            .cloned()
            .ok_or_else(|| missing("schemas"))?,
        core_themes: cli.themes.clone().ok_or_else(|| missing("themes"))?,
        requests: cli.requests.max(1),
        concurrency: cli.concurrency.max(1),
    };
    let (schema, admin, pool) = fresh_schema(&cli.database_url).await?;
    let data_dir = std::env::temp_dir().join(&schema);
    let results = perf::run(&args, &pool, &data_dir).await;
    pool.close().await;
    if !cli.keep {
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE")))
            .execute(&admin)
            .await?;
    }
    let _ = std::fs::remove_dir_all(&data_dir);
    let results = results?;
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&results)?);
    } else {
        for r in &results {
            println!(
                "{:>8.2} ms p95 {:>8.2} ms p50  {} {}{}",
                r.p95_ms,
                r.p50_ms,
                r.status,
                r.path,
                if r.errors > 0 {
                    format!(" ({} errors)", r.errors)
                } else {
                    String::new()
                }
            );
        }
    }
    Ok(true)
}

/// `--goldens`: replays the module's goldens and prints the score. Fails
/// when a golden that isn't waived fails.
async fn run_goldens(cli: &Cli) -> anyhow::Result<bool> {
    let missing = |what: &str| anyhow::anyhow!("--goldens needs --{what}");
    let site = cli.site.clone().ok_or_else(|| missing("site"))?;
    let module = cli.module.clone().ok_or_else(|| missing("module"))?;
    let (schema, admin, pool) = fresh_schema(&cli.database_url).await?;
    let data_dir = std::env::temp_dir().join(&schema);
    let score = async {
        let state = perf::site_state(
            &site,
            cli.wasm_dir.as_deref().ok_or_else(|| missing("wasm-dir"))?,
            cli.schemas.first().ok_or_else(|| missing("schemas"))?,
            cli.themes.as_deref().ok_or_else(|| missing("themes"))?,
            &pool,
            &data_dir,
        )
        .await?;
        goldens::run(state, &module).await
    }
    .await;
    pool.close().await;
    if !cli.keep {
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE")))
            .execute(&admin)
            .await?;
    }
    let _ = std::fs::remove_dir_all(&data_dir);
    let score = score?;
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&score)?);
    } else {
        for o in &score.outcomes {
            let mark = match (&o.waived, o.passed) {
                (Some(_), _) => "waived",
                (None, true) => "pass",
                (None, false) => "FAIL",
            };
            println!(
                "{mark:>6} {} ({}){}",
                o.id,
                o.mode,
                if o.reasons.is_empty() {
                    String::new()
                } else {
                    format!(": {}", o.reasons.join("; "))
                }
            );
        }
        println!(
            "{} of {} goldens pass ({}%), {} waived",
            score.passed, score.total, score.percent, score.waived
        );
    }
    Ok(score.failed == 0)
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    // Timed requests shouldn't pay for a warning log line each.
    let quiet = if cli.perf { "error" } else { "warn" };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| quiet.into()),
        )
        .with_writer(std::io::stderr)
        .init();
    match run(cli).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("test-host: {e:#}");
            ExitCode::from(2)
        }
    }
}

async fn run(cli: Cli) -> anyhow::Result<bool> {
    if cli.perf {
        return run_perf(&cli).await;
    }
    if cli.goldens {
        return run_goldens(&cli).await;
    }
    let module_dir = cli.module.clone().expect("required without --perf");
    let manifest_path = module_dir.join("module.toml");
    let manifest = cms_core::extension::Manifest::parse(
        &std::fs::read_to_string(&manifest_path)
            .with_context(|| format!("reading {}", manifest_path.display()))?,
    )
    .with_context(|| format!("parsing {}", manifest_path.display()))?;
    let wasm_path = cli
        .wasm
        .clone()
        .unwrap_or_else(|| module_dir.join(format!("{}.wasm", manifest.id)));
    let wasm =
        std::fs::read(&wasm_path).with_context(|| format!("reading {}", wasm_path.display()))?;
    let scenarios = if cli.scenarios.is_empty() {
        vec![module_dir.join("tests/host.toml")]
    } else {
        cli.scenarios.clone()
    };

    let engine = cms_host::EngineConfig {
        coredumps: cli.coredumps.clone(),
        ..Default::default()
    };
    let mut runtime =
        cms_host::WasmRuntime::new(&engine, "test-host").map_err(|e| anyhow::anyhow!("{e:#}"))?;
    let module = cms_host::LoadedModule::load(runtime.engine(), manifest.clone(), &wasm, None)?;
    runtime.add(module)?;

    let dirs: Vec<&std::path::Path> = cli.schemas.iter().map(PathBuf::as_path).collect();
    let types = cms_core::types::TypeRegistry::load_dirs(&dirs)?;

    let (schema, admin, pool) = fresh_schema(&cli.database_url).await?;

    let outcome = async {
        cms_core::db::migrate(&pool, &types).await?;
        let data_dir = std::env::temp_dir().join(&schema);
        let config = cms_core::Config {
            data_dir,
            ..cms_core::Config::default()
        };
        let state = cms_core::AppState::new(config, pool.clone(), types);
        // Sandbox runs capture email; they never reach real recipients (E09b-05).
        state.force_email_capture();
        let runtime = std::sync::Arc::new(runtime);
        state.install_runtime(runtime.clone()).map_err(|errors| {
            anyhow::anyhow!(
                "the module's manifest is invalid:\n{}",
                errors
                    .iter()
                    .map(|e| format!("- {e}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        })?;
        let mut results = Vec::new();
        for path in &scenarios {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            let file: scenario::File =
                toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
            for s in file.scenario {
                results.push(scenario::run(&state, &manifest.id, &s).await);
            }
        }
        anyhow::Ok(results)
    }
    .await;

    pool.close().await;
    if !cli.keep {
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE")))
            .execute(&admin)
            .await?;
    } else {
        eprintln!("kept schema {schema}");
    }
    let results = outcome?;
    let passed = results.iter().all(|r| r.passed);
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&results)?);
    } else {
        for r in &results {
            println!("{} {}", if r.passed { "ok  " } else { "FAIL" }, r.name);
            for f in &r.failures {
                println!("     {f}");
            }
            for d in &r.coredumps {
                println!("     coredump: {d}");
            }
        }
        let n = results.iter().filter(|r| r.passed).count();
        println!("{n}/{} scenarios passed", results.len());
    }
    Ok(passed)
}
