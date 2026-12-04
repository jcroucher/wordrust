//! `test-host --perf`: the checks gate's load profile (E11-11).
//!
//! Builds the site at `--site` the way `cms` serves it (its schemas, theme
//! and compiled modules) on a fresh Postgres schema, seeds synthetic rows,
//! and times GET requests through the full app in-process, with the page and
//! fragment caches off (every request renders). The builder runs this on
//! `main` and on the change request, alternately, and compares p95s.
//!
//! Routes: the home page and up to [`PER_TYPE`] item pages of every public
//! content type, so whatever the change touches (a template, a section's
//! queries, a filter, a type) is on a measured page. Each page's HTML also
//! gets the static accessibility checks ([`crate::a11y`]).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use axum::body::Body;
use axum::http::Request;
use serde::Serialize;
use sqlx::PgPool;
use tower::ServiceExt;

/// Item pages measured per content type.
pub const PER_TYPE: i64 = 3;
/// Synthetic rows seeded per type.
const ROWS: usize = 10;

#[derive(Debug, Clone)]
pub struct PerfArgs {
    /// The site checkout (worktree).
    pub site: PathBuf,
    /// Where the site's modules were built (`.../wasm32-wasip2/release`).
    pub wasm_dir: PathBuf,
    /// Core `schemas/`.
    pub core_schemas: PathBuf,
    /// Core `themes/`, for a site without its own theme.
    pub core_themes: PathBuf,
    /// Timed requests per route (after a warm-up of a tenth as many).
    pub requests: usize,
    pub concurrency: usize,
}

#[derive(Debug, Serialize)]
pub struct RouteResult {
    /// What the page is, the same on any database: `home`, or
    /// `<type>#<n>` (the type's n-th item page by path). Paths with ids
    /// differ between runs; keys don't.
    pub key: String,
    pub path: String,
    pub requests: usize,
    /// Responses that weren't 2xx.
    pub errors: usize,
    pub status: u16,
    pub p50_ms: f64,
    pub p95_ms: f64,
    /// Static accessibility findings on the page, by rule ([`crate::a11y`]).
    pub a11y: std::collections::BTreeMap<&'static str, crate::a11y::Finding>,
}

pub async fn run(
    args: &PerfArgs,
    pool: &PgPool,
    data_dir: &Path,
) -> anyhow::Result<Vec<RouteResult>> {
    let state = site_state(
        &args.site,
        &args.wasm_dir,
        &args.core_schemas,
        &args.core_themes,
        pool,
        data_dir,
    )
    .await?;
    cms_core::synthetic::seed(&state, ROWS).await?;
    timed(args, pool, state).await
}

/// The site at `site` as `cms` serves it (its schemas, theme and compiled
/// modules from `wasm_dir`) on `pool`'s fresh schema, with email captured.
pub async fn site_state(
    site: &Path,
    wasm_dir: &Path,
    core_schemas: &Path,
    core_themes: &Path,
    pool: &PgPool,
    data_dir: &Path,
) -> anyhow::Result<cms_core::AppState> {
    let site = &site.to_path_buf();
    let args = SiteArgs {
        wasm_dir,
        core_schemas,
        core_themes,
    };
    let mut dirs = vec![args.core_schemas.to_path_buf()];
    if site.join("schemas").is_dir() {
        dirs.push(site.join("schemas"));
    }
    let modules = module_dirs(site);
    dirs.extend(
        modules
            .iter()
            .map(|m| m.join("schemas"))
            .filter(|p| p.is_dir()),
    );
    let refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
    let types = cms_core::types::TypeRegistry::load_dirs(&refs)?;
    cms_core::db::migrate(pool, &types).await?;

    let theme = active_theme(site);
    let own_theme = site.join("themes").join(&theme);
    let theme_dir = if own_theme.is_dir() {
        own_theme.clone()
    } else if args.core_themes.join(&theme).is_dir() {
        args.core_themes.join(&theme)
    } else {
        args.core_themes.join("default")
    };
    let renderer = cms_theme::ThemeRenderer::load(&theme_dir)
        .with_context(|| format!("loading the theme at {}", theme_dir.display()))?;
    let config = cms_core::Config {
        data_dir: data_dir.to_path_buf(),
        base_url: "http://perf.invalid".into(),
        ..cms_core::Config::default()
    };
    let state = cms_core::AppState::with_renderer(config, pool.clone(), types, Arc::new(renderer));
    if own_theme.is_dir() {
        state.set_theme_dir(own_theme);
    }
    state.force_email_capture();

    let mut runtime = cms_host::WasmRuntime::new(&Default::default(), "perf")
        .map_err(|e| anyhow::anyhow!("{e:#}"))?;
    for dir in &modules {
        let manifest = cms_core::extension::Manifest::parse(&std::fs::read_to_string(
            dir.join("module.toml"),
        )?)?;
        let wasm_path = args
            .wasm_dir
            .join(format!("{}.wasm", package(dir)?.replace('-', "_")));
        let wasm = std::fs::read(&wasm_path)
            .with_context(|| format!("reading {}", wasm_path.display()))?;
        runtime.add(cms_host::LoadedModule::load(
            runtime.engine(),
            manifest,
            &wasm,
            None,
        )?)?;
    }
    state.install_runtime(Arc::new(runtime)).map_err(|errors| {
        anyhow::anyhow!(
            "the site's manifests are invalid: {}",
            errors
                .iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        )
    })?;
    cms_core::site_settings::load_permalinks(&state).await?;
    Ok(state)
}

struct SiteArgs<'a> {
    wasm_dir: &'a Path,
    core_schemas: &'a Path,
    core_themes: &'a Path,
}

async fn timed(
    args: &PerfArgs,
    pool: &PgPool,
    state: cms_core::AppState,
) -> anyhow::Result<Vec<RouteResult>> {
    let mut paths = vec![("home".to_string(), "/".to_string())];
    paths.extend(
        sqlx::query_as::<_, (String, i64, String)>(
            "SELECT target_type, n, path FROM (
               SELECT path, target_type,
                      row_number() OVER (PARTITION BY target_type ORDER BY path) AS n
                 FROM routes WHERE kind = 'object') r
              WHERE n <= $1 ORDER BY target_type, path",
        )
        .bind(PER_TYPE)
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|(ty, n, path)| (format!("{ty}#{n}"), path)),
    );

    let app = cms_core::server::app(state);
    // Warm every route before timing any: the first route measured mustn't
    // pay for what the first requests after seeding do (statement and
    // template caches, connections), or its p95 swings run to run.
    let warm = (args.requests / 10).max(1);
    for _ in 0..warm {
        for (_, path) in &paths {
            let _ = get(&app, path).await;
        }
    }
    let mut results = Vec::new();
    for (key, path) in paths {
        let a11y = crate::a11y::check(&page(&app, &path).await);
        for _ in 0..warm {
            let _ = get(&app, &path).await;
        }
        let per_task = args.requests.div_ceil(args.concurrency.max(1));
        let mut tasks = Vec::new();
        for _ in 0..args.concurrency.max(1) {
            let (app, path) = (app.clone(), path.clone());
            tasks.push(tokio::spawn(async move {
                let mut out = Vec::with_capacity(per_task);
                for _ in 0..per_task {
                    out.push(get(&app, &path).await);
                }
                out
            }));
        }
        let mut samples: Vec<(Duration, u16)> = Vec::new();
        for t in tasks {
            samples.extend(t.await?);
        }
        let mut times: Vec<Duration> = samples.iter().map(|(d, _)| *d).collect();
        times.sort();
        let errors = samples
            .iter()
            .filter(|(_, s)| !(200..300).contains(s))
            .count();
        results.push(RouteResult {
            key,
            requests: samples.len(),
            errors,
            status: samples.first().map(|(_, s)| *s).unwrap_or(0),
            p50_ms: percentile(&times, 0.50),
            p95_ms: percentile(&times, 0.95),
            path,
            a11y,
        });
    }
    Ok(results)
}

/// One page's HTML.
async fn page(app: &axum::Router, path: &str) -> String {
    let req = Request::get(path)
        .header("host", "perf.invalid")
        .body(Body::empty())
        .expect("a request");
    match app.clone().oneshot(req).await {
        Ok(res) => axum::body::to_bytes(res.into_body(), 16 * 1024 * 1024)
            .await
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default(),
        Err(e) => match e {},
    }
}

async fn get(app: &axum::Router, path: &str) -> (Duration, u16) {
    let started = Instant::now();
    let req = Request::get(path)
        .header("host", "perf.invalid")
        .body(Body::empty())
        .expect("a request");
    let status = match app.clone().oneshot(req).await {
        Ok(res) => {
            let status = res.status().as_u16();
            let _ = axum::body::to_bytes(res.into_body(), 16 * 1024 * 1024).await;
            status
        }
        Err(e) => match e {},
    };
    (started.elapsed(), status)
}

fn percentile(sorted: &[Duration], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() as f64 * p).ceil() as usize).clamp(1, sorted.len()) - 1;
    sorted[i].as_secs_f64() * 1000.0
}

fn module_dirs(site: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(site.join("modules"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("module.toml").is_file())
        .collect();
    dirs.sort();
    dirs
}

/// The Cargo package name of a module (its `.wasm` file name).
fn package(dir: &Path) -> anyhow::Result<String> {
    let cargo: toml::Table = toml::from_str(&std::fs::read_to_string(dir.join("Cargo.toml"))?)?;
    Ok(cargo
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            dir.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        }))
}

/// `[theme] active` in `site.toml`, or `default`.
fn active_theme(site: &Path) -> String {
    std::fs::read_to_string(site.join("site.toml"))
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
        .and_then(|t| t.get("theme")?.get("active")?.as_str().map(str::to_string))
        .filter(|t| cms_core::preview::valid_change_request_id(t))
        .unwrap_or_else(|| "default".into())
}
