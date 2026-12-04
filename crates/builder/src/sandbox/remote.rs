//! The production backend: sends jobs to the `sandbox` container's agent
//! ([`super::agent`]) over the internal sandbox network. The builder never
//! touches a container runtime (no Docker socket anywhere, TB3).

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{Isolation, JobPaths, SandboxBackend, SandboxFuture, SandboxJob, SandboxOutput};

#[derive(Debug, Clone)]
pub struct RemoteSandbox {
    /// e.g. `http://sandbox:7070`.
    pub base_url: String,
    /// The target caches as the builder sees them (`data/cache/target`); the
    /// agent builds each change request in `<cache>/<cr>`.
    pub host_target: PathBuf,
    client: reqwest::Client,
}

impl RemoteSandbox {
    pub fn new(base_url: &str, host_target: &Path) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            host_target: host_target.to_path_buf(),
            // No proxies: the agent is on the internal sandbox network.
            client: reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap_or_default(),
        }
    }
}

impl SandboxBackend for RemoteSandbox {
    fn name(&self) -> &'static str {
        "remote"
    }

    fn isolation(&self) -> Isolation {
        Isolation::Container
    }

    fn job_paths(&self, change_request: &str) -> JobPaths {
        JobPaths {
            work: "/work".into(),
            target: PathBuf::from("/cache/target").join(change_request),
        }
    }

    fn host_target_dir(&self, change_request: &str) -> PathBuf {
        self.host_target.join(change_request)
    }

    fn run<'a>(&'a self, job: &'a SandboxJob, _worktree: &'a Path) -> SandboxFuture<'a> {
        Box::pin(async move {
            job.validate().map_err(std::io::Error::other)?;
            let body = serde_json::to_vec(job).map_err(std::io::Error::other)?;
            let res = self
                .client
                .post(format!("{}/v1/jobs", self.base_url))
                .header("content-type", "application/json")
                .body(body)
                // The agent enforces the job's cap; allow for queueing and mirroring.
                .timeout(job.timeout + Duration::from_secs(300))
                .send()
                .await
                .map_err(|e| std::io::Error::other(format!("sandbox unreachable: {e}")))?;
            let status = res.status();
            let bytes = res.bytes().await.map_err(std::io::Error::other)?;
            if !status.is_success() {
                return Err(std::io::Error::other(format!(
                    "sandbox refused the job ({status}): {}",
                    String::from_utf8_lossy(&bytes)
                )));
            }
            serde_json::from_slice::<SandboxOutput>(&bytes).map_err(std::io::Error::other)
        })
    }
}
