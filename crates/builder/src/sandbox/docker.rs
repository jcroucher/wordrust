//! One throwaway, locked-down container per job.
//!
//! For hosts where the builder runs outside compose and may call Docker itself
//! (Linux dev boxes, CI). Inside compose nothing mounts the Docker socket (TB3);
//! the builder uses [`super::remote::RemoteSandbox`] instead.
//!
//! Every job gets: no network (or only the sandbox network, for jobs that need
//! the preview database), a read-only root filesystem, the worktree mounted
//! read-only at the fixed path `/work` (S3: cargo fingerprints include absolute
//! paths), the change request's own target directory at `/cache/target`, the crate mirror
//! read-only at `/mirror` (with a Cargo config that makes it the only registry,
//! E11-09), no capabilities, no new privileges, pids/memory/CPU limits, a
//! fixed non-root user, and only the fixed environment below.

use std::path::{Path, PathBuf};

use uuid::Uuid;

use super::{Isolation, JobPaths, SandboxBackend, SandboxFuture, SandboxJob, cache, exec};

#[derive(Debug, Clone)]
pub struct DockerSandbox {
    pub image: String,
    /// Host path of the target caches; each change request mounts `<cache>/<cr>`.
    pub target_cache: PathBuf,
    /// Host path of the crate mirror, mounted read-only at `/mirror`.
    pub mirror: Option<PathBuf>,
    /// Network for jobs that need the preview database.
    pub database_network: String,
    pub memory: String,
    pub cpus: String,
    pub pids: u32,
}

impl DockerSandbox {
    pub fn new(image: &str, target_cache: &Path, mirror: Option<&Path>, network: &str) -> Self {
        Self {
            image: image.to_string(),
            target_cache: target_cache.to_path_buf(),
            mirror: mirror.map(Path::to_path_buf),
            database_network: network.to_string(),
            memory: "3g".into(),
            cpus: "2".into(),
            pids: 512,
        }
    }

    /// The full `docker run` argv for `job` on `worktree`.
    pub fn argv(&self, job: &SandboxJob, worktree: &Path, name: &str) -> Vec<String> {
        let network = if job.needs_database {
            self.database_network.as_str()
        } else {
            "none"
        };
        let mut v: Vec<String> = [
            "run",
            "--rm",
            "--name",
            name,
            "--network",
            network,
            "--read-only",
            "--tmpfs",
            "/tmp:rw,noexec,nosuid,size=512m",
            "--tmpfs",
            "/cargo:rw,nosuid,size=1g",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--pids-limit",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        v.push(self.pids.to_string());
        v.extend([
            "--memory".into(),
            self.memory.clone(),
            "--cpus".into(),
            self.cpus.clone(),
            "--user".into(),
            "10003:10003".into(),
            "-v".into(),
            format!("{}:/work:ro", worktree.display()),
            "-v".into(),
            format!(
                "{}:/cache/target:rw",
                self.target_cache.join(&job.change_request).display()
            ),
        ]);
        if let Some(mirror) = &self.mirror {
            v.extend([
                "-v".into(),
                format!("{}:/mirror:ro", mirror.display()),
                "-v".into(),
                format!("{}:/cargo/config.toml:ro", self.cargo_config().display()),
            ]);
        }
        v.extend([
            "-e".into(),
            "CARGO_TARGET_DIR=/cache/target".into(),
            "-e".into(),
            "CARGO_HOME=/cargo".into(),
            "-e".into(),
            "CARGO_NET_OFFLINE=true".into(),
            "-e".into(),
            "CARGO_TERM_COLOR=never".into(),
        ]);
        for (k, val) in &job.env {
            v.push("-e".into());
            v.push(format!("{k}={val}"));
        }
        v.extend(["-w".into(), "/work".into(), self.image.clone()]);
        v.push(job.program.command().to_string());
        v.extend(job.args.iter().cloned());
        v
    }
}

impl DockerSandbox {
    /// The Cargo config mounted at `/cargo/config.toml` (next to the target caches).
    fn cargo_config(&self) -> PathBuf {
        self.target_cache
            .parent()
            .unwrap_or(&self.target_cache)
            .join("sandbox-cargo.toml")
    }
}

impl SandboxBackend for DockerSandbox {
    fn name(&self) -> &'static str {
        "docker"
    }

    fn isolation(&self) -> Isolation {
        Isolation::Container
    }

    fn job_paths(&self, _change_request: &str) -> JobPaths {
        JobPaths {
            work: "/work".into(),
            target: "/cache/target".into(),
        }
    }

    fn host_target_dir(&self, change_request: &str) -> PathBuf {
        self.target_cache.join(change_request)
    }

    fn run<'a>(&'a self, job: &'a SandboxJob, worktree: &'a Path) -> SandboxFuture<'a> {
        Box::pin(async move {
            job.validate().map_err(std::io::Error::other)?;
            // Created here, as the builder's user; docker would create it as root.
            // A container mounts only its own change request's directory, so a
            // first job can start from main's warm build ([`cache`]).
            let (target, base) = (
                self.target_cache.join(&job.change_request),
                self.target_cache.join(cache::BASE),
            );
            let id = job.change_request.clone();
            tokio::task::spawn_blocking(move || {
                cache::seed(&id, &target, &base)?;
                std::fs::create_dir_all(&target)
            })
            .await
            .map_err(std::io::Error::other)??;
            if self.mirror.is_some() {
                std::fs::write(
                    self.cargo_config(),
                    crate::mirror::cargo_config(Path::new("/mirror")),
                )?;
            }
            let name = format!("wr-sbx-{}", Uuid::now_v7().simple());
            let argv = self.argv(job, worktree, &name);
            let path = vec![(
                "PATH".to_string(),
                "/usr/local/bin:/usr/bin:/bin".to_string(),
            )];
            let out = exec::run(
                Path::new("docker"),
                &argv,
                Path::new("/"),
                &path,
                job.timeout,
            )
            .await;
            if out.as_ref().is_ok_and(|o| o.timed_out) {
                // Killing the client doesn't stop the container.
                let kill = vec!["kill".to_string(), name];
                let _ = exec::run(
                    Path::new("docker"),
                    &kill,
                    Path::new("/"),
                    &path,
                    std::time::Duration::from_secs(20),
                )
                .await;
            }
            out
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::sandbox::Program;

    fn sandbox() -> DockerSandbox {
        DockerSandbox::new(
            "ghcr.io/jcroucher/wordrust/sandbox:dev",
            Path::new("/data/cache/target"),
            Some(Path::new("/data/cache/crates")),
            "wordrust_sandbox",
        )
    }

    #[test]
    fn the_container_is_locked_down() {
        let job = SandboxJob::cargo(
            "cr_1",
            &[
                "build",
                "--offline",
                "-p",
                "events",
                "--target",
                "wasm32-wasip2",
                "--release",
            ],
            Duration::from_secs(600),
        );
        let argv = sandbox().argv(&job, Path::new("/data/site/.worktrees/cr_1"), "wr-sbx-x");
        let s = argv.join(" ");
        for flag in [
            "run --rm --name wr-sbx-x",
            "--network none",
            "--read-only",
            "--cap-drop ALL",
            "--security-opt no-new-privileges",
            "--pids-limit 512",
            "--memory 3g",
            "--cpus 2",
            "--user 10003:10003",
            "-v /data/site/.worktrees/cr_1:/work:ro",
            "-v /data/cache/target/cr_1:/cache/target:rw",
            "-v /data/cache/crates:/mirror:ro",
            "-v /data/cache/sandbox-cargo.toml:/cargo/config.toml:ro",
            "-w /work",
        ] {
            assert!(s.contains(flag), "missing `{flag}` in: {s}");
        }
        assert!(s.ends_with(
            "ghcr.io/jcroucher/wordrust/sandbox:dev cargo build --offline -p events --target wasm32-wasip2 --release"
        ));
        let env: Vec<&str> = argv
            .windows(2)
            .filter(|w| w[0] == "-e")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(
            env,
            [
                "CARGO_TARGET_DIR=/cache/target",
                "CARGO_HOME=/cargo",
                "CARGO_NET_OFFLINE=true",
                "CARGO_TERM_COLOR=never"
            ],
            "only fixed variables reach the container"
        );
        assert!(!s.contains("docker.sock"));
    }

    #[test]
    fn only_database_jobs_get_a_network() {
        let mut job = SandboxJob::cargo("cr_1", &["--version"], Duration::from_secs(1));
        job.program = Program::TestHost;
        job.needs_database = true;
        job.env = vec![(
            "CMS_TEST_DATABASE_URL".into(),
            "postgres://sandbox@pg-preview/t".into(),
        )];
        let s = sandbox().argv(&job, Path::new("/w"), "n").join(" ");
        assert!(s.contains("--network wordrust_sandbox"), "{s}");
        assert!(s.contains("-e CMS_TEST_DATABASE_URL=postgres://sandbox@pg-preview/t"));
        assert!(s.contains("ghcr.io/jcroucher/wordrust/sandbox:dev test-host --version"));
    }
}
