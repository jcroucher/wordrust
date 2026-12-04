//! Sandbox jobs (E11-03): where untrusted repo code runs.
//!
//! The builder never executes repo code (ADR-008). Builds, tests, lints and
//! `test-host` scenarios run as [`SandboxJob`]s, which are an allow-listed
//! program plus arguments — never a shell string — with a scrubbed environment
//! and a wall-clock cap.
//!
//! Backends:
//!
//! - [`remote::RemoteSandbox`]: the production path. The builder sends jobs to
//!   the `sandbox` container's agent ([`agent`]) over the internal sandbox
//!   network. Nothing mounts a Docker socket (TB3); the container's hardening
//!   (read-only rootfs, no capabilities, limits, sandbox-only network, no
//!   secrets) is set in `deploy/compose.yml`.
//! - [`docker::DockerSandbox`]: one throwaway container per job, for hosts
//!   where the builder runs outside compose and may use Docker directly (dev
//!   boxes, CI). Never used inside compose.
//! - [`local::LocalUnsafeDev`]: **not a sandbox.** Runs jobs on this machine
//!   with a scrubbed environment, in a disposable copy of the worktree. Opt-in
//!   only, for development where Docker isn't available.

pub mod agent;
pub mod cache;
pub mod docker;
pub mod exec;
pub mod local;
pub mod remote;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The only programs a sandbox job may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Program {
    Cargo,
    TestHost,
    Gitleaks,
}

impl Program {
    /// The executable name inside the sandbox image.
    pub fn command(self) -> &'static str {
        match self {
            Program::Cargo => "cargo",
            Program::TestHost => "test-host",
            Program::Gitleaks => "gitleaks",
        }
    }
}

/// Environment variables a job may set. Everything else is scrubbed; secrets
/// never reach the sandbox.
pub const ALLOWED_ENV: &[&str] = &["CMS_TEST_DATABASE_URL"];

/// One sandboxed command.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxJob {
    /// Whose worktree the job runs in.
    pub change_request: String,
    pub program: Program,
    pub args: Vec<String>,
    /// Extra variables, limited to [`ALLOWED_ENV`].
    #[serde(default)]
    pub env: Vec<(String, String)>,
    #[serde(with = "millis")]
    pub timeout: Duration,
    /// Whether the job needs the preview database (`test-host`). Jobs that
    /// don't get no network at all where the backend can enforce it.
    #[serde(default)]
    pub needs_database: bool,
}

impl SandboxJob {
    pub fn cargo(change_request: &str, args: &[&str], timeout: Duration) -> Self {
        Self {
            change_request: change_request.to_string(),
            program: Program::Cargo,
            args: args.iter().map(|s| s.to_string()).collect(),
            env: Vec::new(),
            timeout,
            needs_database: false,
        }
    }

    /// Refuses jobs with environment variables outside the allow-list.
    pub fn validate(&self) -> Result<(), String> {
        if !cms_core::preview::valid_change_request_id(&self.change_request) {
            return Err(format!(
                "“{}” isn't a valid change request id",
                self.change_request
            ));
        }
        if let Some((k, _)) = self
            .env
            .iter()
            .find(|(k, _)| !ALLOWED_ENV.contains(&k.as_str()))
        {
            return Err(format!("the sandbox doesn't accept the variable {k}"));
        }
        Ok(())
    }
}

/// What a job did. Output is trimmed to keep reports small.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SandboxOutput {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
    pub elapsed_ms: u64,
}

/// How strongly a backend isolates jobs, recorded in every checks report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Isolation {
    /// A hardened container: no network but the sandbox network, read-only
    /// root, no capabilities, resource limits, no secrets.
    Container,
    /// None: jobs run as the builder's user (development only).
    None,
}

/// Paths as a job sees them.
#[derive(Debug, Clone)]
pub struct JobPaths {
    /// Where the worktree appears (always `/work` in a container, per S3: cargo
    /// fingerprints include absolute paths).
    pub work: PathBuf,
    /// `CARGO_TARGET_DIR`, one per change request.
    pub target: PathBuf,
}

pub type SandboxFuture<'a> =
    Pin<Box<dyn Future<Output = std::io::Result<SandboxOutput>> + Send + 'a>>;

pub trait SandboxBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn isolation(&self) -> Isolation;
    /// Paths as jobs for `change_request` see them.
    fn job_paths(&self, change_request: &str) -> JobPaths;
    /// The change request's target directory as the builder sees it, for
    /// picking up build artifacts (`.wasm`). Each change request has its own:
    /// a build script of one change request can't poison another's outputs.
    fn host_target_dir(&self, change_request: &str) -> PathBuf;
    /// Runs `job` against the worktree at `worktree` (the builder's path).
    fn run<'a>(&'a self, job: &'a SandboxJob, worktree: &'a Path) -> SandboxFuture<'a>;
}

/// Keeps the start and end of long output; compiler errors usually lead.
pub fn trim_output(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let head = max * 2 / 3;
    let tail = max - head;
    let cut = |i: usize| (0..=i).rev().find(|&j| s.is_char_boundary(j)).unwrap_or(0);
    let h = cut(head);
    let t = cut(s.len() - tail);
    format!("{}\n… [{} bytes omitted] …\n{}", &s[..h], t - h, &s[t..])
}

mod millis {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(d.as_millis() as u64)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        Ok(Duration::from_millis(u64::deserialize(d)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_outside_the_allow_list_is_refused() {
        let mut job = SandboxJob::cargo("cr_1", &["check"], Duration::from_secs(1));
        assert!(job.validate().is_ok());
        job.env.push(("ANTHROPIC_API_KEY".into(), "x".into()));
        assert!(job.validate().is_err());
        job.env = vec![("CMS_TEST_DATABASE_URL".into(), "postgres://".into())];
        assert!(job.validate().is_ok());
        job.change_request = "../x".into();
        assert!(job.validate().is_err());
    }

    #[test]
    fn trim_keeps_head_and_tail() {
        let s = "e".repeat(100) + &"x".repeat(1000) + &"t".repeat(100);
        let t = trim_output(&s, 300);
        assert!(t.starts_with("eeee") && t.ends_with("tttt") && t.contains("omitted"));
    }
}
