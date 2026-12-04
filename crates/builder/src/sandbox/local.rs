//! **DEV ONLY. NOT A SANDBOX.** Runs jobs on this machine as the builder's user.
//!
//! What it does give:
//! - a scrubbed environment (no API keys or other secrets reach build scripts);
//! - a disposable copy of the worktree, so a build script can't rewrite the
//!   sources a human reviews (writes land in the copy, which is re-mirrored
//!   before every job);
//! - the wall-clock cap, enforced on the whole process group.
//!
//! What only a container gives (see [`super::docker`] and `deploy/compose.yml`):
//! no network, a read-only root filesystem, no access to the rest of the
//! filesystem, dropped capabilities and memory/pids limits. Refuses to start
//! unless explicitly allowed (`BUILDER_ALLOW_UNSAFE_LOCAL=1`).

use std::path::{Path, PathBuf};

use super::{Isolation, JobPaths, Program, SandboxBackend, SandboxFuture, SandboxJob, exec};

pub const OPT_IN_VAR: &str = "BUILDER_ALLOW_UNSAFE_LOCAL";

#[derive(Debug, Clone)]
pub struct LocalUnsafeDev {
    /// Per-change-request copies of worktrees.
    work_root: PathBuf,
    /// `CARGO_TARGET_DIR` root; each change request builds in its own subdirectory.
    target: PathBuf,
    /// The `test-host` binary.
    test_host: Option<PathBuf>,
    /// The crate mirror (E11-09). Once it has an index, jobs get their own
    /// `CARGO_HOME` whose config makes it the only registry.
    mirror: Option<PathBuf>,
    cargo_home: PathBuf,
}

impl LocalUnsafeDev {
    /// `allow` must come from an explicit opt-in (`BUILDER_ALLOW_UNSAFE_LOCAL=1`).
    pub fn new(allow: bool, cache: &Path, test_host: Option<PathBuf>) -> Result<Self, String> {
        if !allow {
            return Err(format!(
                "the local-unsafe-dev backend runs untrusted code as your user; set {OPT_IN_VAR}=1 to accept that"
            ));
        }
        Ok(Self {
            work_root: cache.join("work"),
            target: cache.join("target"),
            test_host,
            mirror: None,
            cargo_home: cache.join("cargo-home"),
        })
    }

    pub fn with_mirror(mut self, mirror: Option<PathBuf>) -> Self {
        self.mirror = mirror;
        self
    }

    fn mirror_ready(&self) -> Option<&Path> {
        self.mirror.as_deref().filter(|m| m.join("index").is_dir())
    }

    fn work_dir(&self, change_request: &str) -> PathBuf {
        self.work_root.join(change_request)
    }

    fn program_path(&self, program: Program) -> Result<PathBuf, String> {
        match program {
            Program::TestHost => self
                .test_host
                .clone()
                .ok_or_else(|| "no test-host binary configured (BUILDER_TEST_HOST)".to_string()),
            other => Ok(PathBuf::from(other.command())),
        }
    }

    /// The fixed environment: a minimal PATH and the toolchain locations, and
    /// nothing else from the builder's environment.
    fn env(&self, job: &SandboxJob) -> Vec<(String, String)> {
        let home = std::env::var("HOME").unwrap_or_default();
        let mut env = vec![
            (
                "PATH".to_string(),
                // Homebrew's rustup is keg-only, and its `rust` formula
                // puts an unpinned cargo in /opt/homebrew/bin: the rustup
                // proxies come first so rust-toolchain.toml applies.
                format!(
                    "{home}/.cargo/bin:/opt/homebrew/opt/rustup/bin:/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin"
                ),
            ),
            ("HOME".into(), home),
            (
                "CARGO_TARGET_DIR".into(),
                self.target.join(&job.change_request).display().to_string(),
            ),
            ("CARGO_NET_OFFLINE".into(), "true".into()),
            ("CARGO_TERM_COLOR".into(), "never".into()),
        ];
        if self.mirror_ready().is_some() {
            env.push(("CARGO_HOME".into(), self.cargo_home.display().to_string()));
            // rustup still finds the toolchains where they are.
            let rustup = std::env::var("RUSTUP_HOME").unwrap_or_else(|_| {
                format!("{}/.rustup", std::env::var("HOME").unwrap_or_default())
            });
            env.push(("RUSTUP_HOME".into(), rustup));
        }
        for keep in ["CARGO_HOME", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN"] {
            if env.iter().any(|(k, _)| k == keep) {
                continue;
            }
            if let Ok(v) = std::env::var(keep) {
                env.push((keep.into(), v));
            }
        }
        env.extend(job.env.iter().cloned());
        env
    }
}

impl SandboxBackend for LocalUnsafeDev {
    fn name(&self) -> &'static str {
        "local-unsafe-dev"
    }

    fn isolation(&self) -> Isolation {
        Isolation::None
    }

    fn job_paths(&self, change_request: &str) -> JobPaths {
        JobPaths {
            work: self.work_dir(change_request),
            target: self.target.join(change_request),
        }
    }

    fn host_target_dir(&self, change_request: &str) -> PathBuf {
        self.target.join(change_request)
    }

    fn run<'a>(&'a self, job: &'a SandboxJob, worktree: &'a Path) -> SandboxFuture<'a> {
        Box::pin(async move {
            job.validate().map_err(std::io::Error::other)?;
            let program = self
                .program_path(job.program)
                .map_err(std::io::Error::other)?;
            let work = self.work_dir(&job.change_request);
            let (src, dst) = (worktree.to_path_buf(), work.clone());
            tokio::task::spawn_blocking(move || exec::mirror(&src, &dst))
                .await
                .map_err(std::io::Error::other)??;
            // A first job starts from main's warm build ([`super::cache`]).
            let (target, base) = (
                self.target.join(&job.change_request),
                self.target.join(super::cache::BASE),
            );
            let id = job.change_request.clone();
            tokio::task::spawn_blocking(move || {
                super::cache::seed(&id, &target, &base)?;
                std::fs::create_dir_all(&target)
            })
            .await
            .map_err(std::io::Error::other)??;
            if let Some(mirror) = self.mirror_ready() {
                std::fs::create_dir_all(&self.cargo_home)?;
                std::fs::write(
                    self.cargo_home.join("config.toml"),
                    crate::mirror::cargo_config(mirror),
                )?;
            }
            exec::run(&program, &job.args, &work, &self.env(job), job.timeout).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_change_request_builds_in_its_own_target_dir() {
        let b = LocalUnsafeDev::new(true, Path::new("/c"), None).unwrap();
        assert_eq!(b.job_paths("cr_a").target, Path::new("/c/target/cr_a"));
        assert_eq!(b.host_target_dir("cr_b"), Path::new("/c/target/cr_b"));
    }

    #[test]
    fn requires_explicit_opt_in() {
        assert!(LocalUnsafeDev::new(false, Path::new("/tmp/x"), None).is_err());
        assert!(LocalUnsafeDev::new(true, Path::new("/tmp/x"), None).is_ok());
    }
}
