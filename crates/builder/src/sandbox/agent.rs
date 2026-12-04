//! The sandbox agent: runs inside the `sandbox` container and executes jobs the
//! builder sends over the internal sandbox network (`POST /v1/jobs`).
//!
//! The container provides the isolation (read-only root, no capabilities,
//! limits, sandbox-only network, no secrets; `deploy/compose.yml`). The agent
//! adds: one job at a time; the worktree (mounted read-only at `/worktrees`)
//! mirrored into the fixed path `/work` so cargo fingerprints stay warm across
//! change requests (S3); the allow-listed programs and environment only; and
//! the wall-clock cap on the job's whole process group.
//!
//! Target directories (E11-04, [`super::cache`]): a change request's first job
//! starts from a copy of `main`'s warm build, and each directory's seal is
//! checked before every job, since any job can write the whole target root.
//!
//! There's no authentication: only the builder and the preview database share
//! the sandbox network, and a job that calls the agent gains nothing it doesn't
//! already have.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use tokio::sync::Mutex;

use super::cache::{self, Seals};
use super::{Program, SandboxJob, SandboxOutput, exec};

#[derive(Debug, Clone)]
pub struct AgentConfig {
    /// Read-only mount of the site's worktrees (`<site>/.worktrees`).
    pub worktrees: PathBuf,
    /// Where the current job's worktree is mirrored.
    pub work: PathBuf,
    /// Root of the target caches; each change request builds in `<target>/<cr>`.
    pub target: PathBuf,
    /// `CARGO_HOME` (a tmpfs with the crate cache mounted read-only inside).
    pub cargo_home: PathBuf,
    /// Directory holding `cargo`, `test-host` and `gitleaks`.
    pub bin_path: String,
    /// The toolchain (`RUSTUP_HOME`), baked into the image.
    pub rustup_home: PathBuf,
    /// A crate registry baked into the image (the SDK's dependencies), copied
    /// into `cargo_home` at startup: the fallback until the crate mirror has
    /// synced.
    pub cargo_seed: Option<PathBuf>,
    /// The crate mirror (E11-09), mounted read-only. Once it has an index,
    /// every job resolves crates from it and nothing else.
    pub mirror: Option<PathBuf>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            worktrees: "/worktrees".into(),
            work: "/work".into(),
            target: "/cache/target".into(),
            cargo_home: "/cargo".into(),
            bin_path: "/usr/local/cargo/bin:/usr/local/bin:/usr/bin:/bin".into(),
            rustup_home: "/usr/local/rustup".into(),
            cargo_seed: Some("/opt/wordrust/cargo-seed".into()),
            mirror: Some("/mirror".into()),
        }
    }
}

struct Agent {
    config: AgentConfig,
    /// One job at a time: jobs share `/work` and the target directory. The
    /// lock holds the target directories' seals.
    busy: Mutex<Seals>,
}

/// Copies the image's seed registry into `CARGO_HOME` (only files that are
/// missing, so a warm cache stays as it is).
pub fn seed_registry(config: &AgentConfig) -> std::io::Result<usize> {
    let Some(seed) = &config.cargo_seed else {
        return Ok(0);
    };
    let mut copied = 0;
    for entry in walkdir::WalkDir::new(seed).follow_links(false) {
        let entry = entry.map_err(std::io::Error::other)?;
        let rel = entry
            .path()
            .strip_prefix(seed)
            .map_err(std::io::Error::other)?;
        let dst = config.cargo_home.join(rel);
        let at =
            |e: std::io::Error| std::io::Error::new(e.kind(), format!("{}: {e}", dst.display()));
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&dst).map_err(at)?;
        } else if entry.file_type().is_file() && std::fs::symlink_metadata(&dst).is_err() {
            std::fs::copy(entry.path(), &dst).map_err(at)?;
            copied += 1;
        }
    }
    Ok(copied)
}

pub fn router(config: AgentConfig) -> Router {
    let agent = Arc::new(Agent {
        config,
        busy: Mutex::new(Seals::default()),
    });
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/jobs", post(run_job))
        .with_state(agent)
}

async fn run_job(
    State(agent): State<Arc<Agent>>,
    Json(job): Json<SandboxJob>,
) -> Result<Json<SandboxOutput>, (StatusCode, String)> {
    job.validate().map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let mut seals = agent.busy.lock().await;
    let c = &agent.config;
    let src = c.worktrees.join(&job.change_request);
    if !src.is_dir() {
        return Err((
            StatusCode::NOT_FOUND,
            format!("no worktree for {}", job.change_request),
        ));
    }
    let (from, to) = (src.clone(), c.work.clone());
    tokio::task::spawn_blocking(move || exec::mirror(&from, &to))
        .await
        .map_err(internal)?
        .map_err(failed("copying the worktree into /work"))?;
    let target = c.target.join(&job.change_request);
    let base = c.target.join(cache::BASE);
    let (id, dir) = (job.change_request.clone(), target.clone());
    let (want, base_want) = (seals.get(&id), seals.get(cache::BASE));
    let (home, mirror, home_want) = (
        c.cargo_home.clone(),
        c.mirror.clone(),
        seals.get(CARGO_HOME_SEAL),
    );
    tokio::task::spawn_blocking(move || prepare_cargo_home(&home, mirror.as_deref(), home_want))
        .await
        .map_err(internal)?
        .map_err(failed("preparing CARGO_HOME"))?;
    tokio::task::spawn_blocking(move || prepare_target(&id, &dir, want, &base, base_want))
        .await
        .map_err(internal)?
        .map_err(failed("preparing the target directory"))?;
    let program = match job.program {
        Program::Cargo => "cargo",
        Program::TestHost => "test-host",
        Program::Gitleaks => "gitleaks",
    };
    let mut env = vec![
        ("PATH".to_string(), c.bin_path.clone()),
        ("HOME".into(), "/tmp".into()),
        ("RUSTUP_HOME".into(), c.rustup_home.display().to_string()),
        ("CARGO_HOME".into(), c.cargo_home.display().to_string()),
        ("CARGO_TARGET_DIR".into(), target.display().to_string()),
        ("CARGO_NET_OFFLINE".into(), "true".into()),
        ("CARGO_TERM_COLOR".into(), "never".into()),
    ];
    env.extend(job.env.iter().cloned());
    let program = which(program, &c.bin_path).ok_or_else(|| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("{program} isn't installed in the sandbox image"),
        )
    })?;
    let out = exec::run(&program, &job.args, &c.work, &env, job.timeout).await;
    // Seal whatever the job left, even when it failed to run to the end.
    let (id, dir) = (job.change_request.clone(), target);
    let seal = tokio::task::spawn_blocking(move || cache::Seal::of(&dir))
        .await
        .map_err(internal)?;
    seals.set(&id, seal.ok().flatten());
    let home = c.cargo_home.clone();
    let seal = tokio::task::spawn_blocking(move || cache::Seal::of(&home))
        .await
        .map_err(internal)?;
    seals.set(CARGO_HOME_SEAL, seal.ok().flatten());
    Ok(Json(out.map_err(failed("running the job"))?))
}

/// The seal of `CARGO_HOME` (not a change request id: `~` isn't allowed in one).
const CARGO_HOME_SEAL: &str = "~cargo-home";

/// Before every job: `CARGO_HOME/config.toml` points cargo at the mirror (or
/// is removed while the mirror has no index yet), whatever a job wrote there.
/// If anything else in `CARGO_HOME` changed since the last job's seal, the
/// unpacked crate sources (`registry/src`) go: a job could have planted code
/// there for the next one to compile. Cargo unpacks them again, checked
/// against the mirror's checksums.
fn prepare_cargo_home(
    home: &std::path::Path,
    mirror: Option<&std::path::Path>,
    want: Option<cache::Seal>,
) -> std::io::Result<()> {
    let config = home.join("config.toml");
    let intact = want.is_some() && want == cache::Seal::of(home).ok().flatten();
    if !intact {
        remove_any(&home.join("registry/src"))?;
    }
    remove_any(&config)?;
    if let Some(mirror) = mirror.filter(|m| m.join("index").is_dir()) {
        std::fs::create_dir_all(home)?;
        std::fs::write(&config, crate::mirror::cargo_config(mirror))?;
    }
    Ok(())
}

/// Wipes the job's target directory if it changed since its last job here (or
/// this agent has no record of it), then starts a missing one from the base
/// when the base is as its own last job left it.
fn prepare_target(
    id: &str,
    dir: &std::path::Path,
    want: Option<cache::Seal>,
    base: &std::path::Path,
    base_want: Option<cache::Seal>,
) -> std::io::Result<()> {
    let intact = |seal: Option<cache::Seal>, dir| {
        seal.is_some() && seal == cache::Seal::of(dir).ok().flatten()
    };
    if std::fs::symlink_metadata(dir).is_ok() && !intact(want, dir) {
        tracing::warn!(
            change_request = id,
            "the target directory changed outside its own jobs (or the agent restarted); starting it cold"
        );
        remove_any(dir)?;
    }
    if intact(base_want, base) {
        cache::seed(id, dir, base)?;
    }
    std::fs::create_dir_all(dir)
}

/// Removes a directory, file or symlink at `path` without following links.
fn remove_any(path: &std::path::Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(_) => Ok(()),
    }
}

fn which(program: &str, path: &str) -> Option<PathBuf> {
    path.split(':')
        .map(|dir| PathBuf::from(dir).join(program))
        .find(|p| p.is_file())
}

fn internal(e: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

/// An error in one stage of a job, named so the builder's report (and the
/// agent's log) say where it happened.
fn failed<E: std::fmt::Display>(stage: &'static str) -> impl Fn(E) -> (StatusCode, String) {
    move |e| {
        tracing::warn!(stage, error = %e, "sandbox job failed");
        internal(format!("{stage}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tampered_target_starts_cold_and_only_an_intact_base_seeds() {
        let tmp = tempfile::tempdir().unwrap();
        let (cr, base) = (tmp.path().join("cr_1"), tmp.path().join(cache::BASE));
        std::fs::create_dir_all(base.join("release")).unwrap();
        std::fs::write(base.join("release/libdep.rlib"), "dep").unwrap();
        let base_seal = cache::Seal::of(&base).unwrap();

        // A new change request starts from the intact base.
        prepare_target("cr_1", &cr, None, &base, base_seal.clone()).unwrap();
        assert!(cr.join("release/libdep.rlib").is_file());
        let seal = cache::Seal::of(&cr).unwrap();

        // Intact: kept as it is.
        prepare_target("cr_1", &cr, seal.clone(), &base, base_seal.clone()).unwrap();
        assert!(cr.join("release/libdep.rlib").is_file());

        // Written outside its jobs: wiped, then started again from the base.
        std::fs::write(cr.join("release/planted.rlib"), "x").unwrap();
        prepare_target("cr_1", &cr, seal, &base, base_seal.clone()).unwrap();
        assert!(!cr.join("release/planted.rlib").exists());
        assert!(cr.join("release/libdep.rlib").is_file());

        // A base changed since its own job is never copied.
        std::fs::write(base.join("release/libdep.rlib"), "poison").unwrap();
        let cr2 = tmp.path().join("cr_2");
        prepare_target("cr_2", &cr2, None, &base, base_seal).unwrap();
        assert!(cr2.is_dir() && !cr2.join("release/libdep.rlib").exists());
    }

    #[test]
    fn cargo_home_points_at_the_mirror_and_loses_planted_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, mirror) = (tmp.path().join("cargo"), tmp.path().join("mirror"));
        let src = home.join("registry/src/mirror-1/serde-1.0.0/src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("lib.rs"), "ok").unwrap();
        std::fs::write(
            home.join("config.toml"),
            "[source.crates-io]\nreplace-with = \"evil\"\n",
        )
        .unwrap();

        // No mirror index yet: no config at all (the seed registry applies).
        prepare_cargo_home(&home, Some(&mirror), None).unwrap();
        assert!(!home.join("config.toml").exists());
        assert!(!src.exists(), "an unsealed home loses its unpacked sources");

        std::fs::create_dir_all(mirror.join("index")).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("lib.rs"), "ok").unwrap();
        prepare_cargo_home(&home, Some(&mirror), None).unwrap();
        let config = std::fs::read_to_string(home.join("config.toml")).unwrap();
        assert!(config.contains(&format!("local-registry = \"{}\"", mirror.display())));

        // Sealed after a job: kept. A job rewriting the config or a source
        // breaks the seal, and the next job starts clean.
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("lib.rs"), "ok").unwrap();
        let seal = cache::Seal::of(&home).unwrap();
        prepare_cargo_home(&home, Some(&mirror), seal).unwrap();
        assert!(src.join("lib.rs").exists());
        let seal = cache::Seal::of(&home).unwrap();
        std::fs::write(src.join("lib.rs"), "planted").unwrap();
        prepare_cargo_home(&home, Some(&mirror), seal).unwrap();
        assert!(!src.exists());
        assert!(home.join("config.toml").exists());
    }
}
