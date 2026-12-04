//! Where untrusted repo code (build scripts, proc macros, tests) runs. The agent
//! process never executes repo code itself (ADR-008); it hands a [`Job`] to a
//! [`Sandbox`]. Jobs are allow-listed argv, never a shell string.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub enum JobKind {
    /// `cargo build --release --target wasm32-wasip2 -p <module>`
    Build { module: String },
    /// `cargo clippy ... -D warnings` then `cargo test -p <module>`
    Checks { module: String },
    /// `cargo test -p <module>` (used for hidden tests)
    Test { module: String },
}

impl JobKind {
    /// The cargo invocations for this job. Always `--offline`: crates come from
    /// the pre-populated mirror/cache, never the network.
    pub fn argvs(&self) -> Vec<Vec<String>> {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match self {
            JobKind::Build { module } => vec![s(&[
                "cargo",
                "build",
                "--offline",
                "--release",
                "--target",
                "wasm32-wasip2",
                "-p",
                module,
            ])],
            JobKind::Checks { module } => vec![
                s(&[
                    "cargo",
                    "clippy",
                    "--offline",
                    "-p",
                    module,
                    "--all-targets",
                    "--",
                    "-D",
                    "warnings",
                ]),
                s(&["cargo", "test", "--offline", "-p", module]),
            ],
            JobKind::Test { module } => vec![s(&["cargo", "test", "--offline", "-p", module])],
        }
    }
}

#[derive(Debug, Clone)]
pub struct Job {
    pub worktree: PathBuf,
    pub kind: JobKind,
    pub timeout: Duration,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobOutput {
    pub success: bool,
    pub output: String,
    pub elapsed_ms: u128,
}

pub trait Sandbox: Send + Sync {
    fn name(&self) -> &'static str;
    /// Directory where build output lands (for picking up `.wasm` artifacts).
    fn target_dir(&self) -> &Path;
    fn run(
        &self,
        job: &Job,
    ) -> impl std::future::Future<Output = std::io::Result<JobOutput>> + Send;
}

/// Keeps the first and last parts of long compiler output; errors usually lead.
pub fn trim_output(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let head = max * 2 / 3;
    let tail = max - head;
    let cut = |i: usize| (0..=i).rev().find(|&j| s.is_char_boundary(j)).unwrap_or(0);
    let h = cut(head);
    let t = cut(s.len() - tail);
    format!(
        "{}\n... [{} bytes omitted] ...\n{}",
        &s[..h],
        t - h,
        &s[t..]
    )
}

/// Production shape: one throwaway container per job.
pub struct Docker {
    pub image: String,
    /// Host path of the shared `target/` cache (warm incremental builds).
    pub target_cache: PathBuf,
    /// Host path of the allow-listed crate mirror / cargo registry (read-only).
    pub cargo_registry: PathBuf,
}

impl Docker {
    /// The `docker run` argv for one cargo command. No host environment is forwarded:
    /// only the fixed `-e` values below exist inside the container.
    pub fn docker_argv(&self, worktree: &Path, cargo: &[String]) -> Vec<String> {
        let absolute = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        let mut v: Vec<String> = [
            "docker",
            "run",
            "--rm",
            "--network",
            "none",
            "--read-only",
            "--tmpfs",
            "/tmp:rw,noexec,size=512m",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--pids-limit",
            "512",
            "--memory",
            "4g",
            "--cpus",
            "2",
            "--user",
            "10001:10001",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        v.extend([
            "-v".into(),
            // Docker reads a relative host path as a named volume and refuses it.
            format!("{}:/work:rw", absolute(worktree).display()),
            "-v".into(),
            format!("{}:/target:rw", self.target_cache.display()),
            "-v".into(),
            format!("{}:/cargo/registry:ro", self.cargo_registry.display()),
            "-e".into(),
            "CARGO_TARGET_DIR=/target".into(),
            "-e".into(),
            "CARGO_HOME=/cargo".into(),
            "-e".into(),
            "CARGO_NET_OFFLINE=true".into(),
            "-w".into(),
            "/work".into(),
            self.image.clone(),
        ]);
        v.extend(cargo.iter().cloned());
        v
    }

    /// Environment for the `docker` CLI process itself (not the container): `PATH`
    /// to find the binary (with a cleared env, macOS falls back to `/usr/bin:/bin`
    /// and misses `/usr/local/bin/docker`) and what the CLI needs to reach the
    /// daemon. API keys and everything else stay behind.
    pub fn cli_env(host: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
        const KEEP: [&str; 5] = [
            "PATH",
            "HOME",
            "DOCKER_HOST",
            "DOCKER_CONTEXT",
            "DOCKER_CONFIG",
        ];
        host.into_iter()
            .filter(|(k, _)| KEEP.contains(&k.as_str()))
            .collect()
    }
}

impl Sandbox for Docker {
    fn name(&self) -> &'static str {
        "docker"
    }
    fn target_dir(&self) -> &Path {
        &self.target_cache
    }
    async fn run(&self, job: &Job) -> std::io::Result<JobOutput> {
        let started = Instant::now();
        let mut out = String::new();
        let mut success = true;
        for argv in job.kind.argvs() {
            let a = self.docker_argv(&job.worktree, &argv);
            let r = run_with_timeout(
                tokio::process::Command::new(&a[0])
                    .args(&a[1..])
                    .env_clear()
                    .envs(Docker::cli_env(std::env::vars())),
                job.timeout,
            )
            .await?;
            // 125: `docker run` itself failed (daemon, mount, image), not the job.
            if r.1 == Some(DOCKER_RUN_FAILED) {
                return Err(std::io::Error::other(format!(
                    "docker could not start the job: {}",
                    r.2.trim()
                )));
            }
            out.push_str(&r.2);
            if !r.0 {
                success = false;
                break;
            }
        }
        Ok(JobOutput {
            success,
            output: trim_output(&out, 12_000),
            elapsed_ms: started.elapsed().as_millis(),
        })
    }
}

const DOCKER_RUN_FAILED: i32 = 125;

/// **DEV ONLY. NOT A SANDBOX.** Runs cargo on this machine, in a mirrored copy of
/// the worktree, with a scrubbed environment and `--offline`. Build scripts and
/// proc macros still run with your user's privileges. Refuses to start unless
/// `S3_ALLOW_UNSAFE_LOCAL=1`. Exists only because the spike machine has no Docker.
pub struct LocalUnsafeDev {
    pub work_root: PathBuf,
    pub target_cache: PathBuf,
}

impl LocalUnsafeDev {
    pub fn new(cache: &Path) -> Result<Self, String> {
        if std::env::var("S3_ALLOW_UNSAFE_LOCAL").as_deref() != Ok("1") {
            return Err("local-unsafe-dev runs untrusted code on this machine; set S3_ALLOW_UNSAFE_LOCAL=1 to accept that".into());
        }
        Ok(Self {
            work_root: cache.join("work"),
            target_cache: cache.join("target"),
        })
    }

    /// Stable mirror path per worktree, so cargo fingerprints (paths + mtimes) stay warm.
    fn mirror_of(&self, worktree: &Path) -> PathBuf {
        let mut h: u64 = 1469598103934665603;
        for b in worktree.to_string_lossy().bytes() {
            h = (h ^ b as u64).wrapping_mul(1099511628211);
        }
        self.work_root.join(format!("{h:016x}"))
    }
}

/// Copies changed files from `src` to `dst` (preserving mtimes) and deletes files
/// that no longer exist in `src`. Skips `target/` and `.git/`.
pub fn mirror(src: &Path, dst: &Path) -> std::io::Result<()> {
    let skip = |p: &Path| {
        p.components()
            .any(|c| matches!(c.as_os_str().to_str(), Some("target" | ".git")))
    };
    std::fs::create_dir_all(dst)?;
    for e in walkdir::WalkDir::new(src).follow_links(false) {
        let e = e.map_err(std::io::Error::other)?;
        let rel = e.path().strip_prefix(src).unwrap();
        if skip(rel) || e.file_type().is_symlink() {
            continue;
        }
        let to = dst.join(rel);
        if e.file_type().is_dir() {
            std::fs::create_dir_all(&to)?;
            continue;
        }
        let m = e.metadata().map_err(std::io::Error::other)?;
        let same = std::fs::metadata(&to)
            .is_ok_and(|t| t.len() == m.len() && t.modified().ok() == m.modified().ok());
        if !same {
            std::fs::copy(e.path(), &to)?;
            std::fs::File::options()
                .write(true)
                .open(&to)?
                .set_modified(m.modified()?)?;
        }
    }
    let mut stale = Vec::new();
    for e in walkdir::WalkDir::new(dst).contents_first(true) {
        let e = e.map_err(std::io::Error::other)?;
        let rel = e.path().strip_prefix(dst).unwrap();
        if rel.as_os_str().is_empty() || skip(rel) {
            continue;
        }
        if !src.join(rel).exists() {
            stale.push((e.path().to_path_buf(), e.file_type().is_dir()));
        }
    }
    for (p, dir) in stale {
        if dir {
            std::fs::remove_dir_all(&p).ok()
        } else {
            std::fs::remove_file(&p).ok()
        };
    }
    Ok(())
}

impl Sandbox for LocalUnsafeDev {
    fn name(&self) -> &'static str {
        "local-unsafe-dev"
    }
    fn target_dir(&self) -> &Path {
        &self.target_cache
    }
    async fn run(&self, job: &Job) -> std::io::Result<JobOutput> {
        let started = Instant::now();
        let work = self.mirror_of(&job.worktree);
        mirror(&job.worktree, &work)?;
        let home = std::env::var("HOME").unwrap_or_default();
        let path = format!("{home}/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin");
        let mut out = String::new();
        let mut success = true;
        for argv in job.kind.argvs() {
            let mut cmd = tokio::process::Command::new(&argv[0]);
            cmd.args(&argv[1..])
                .current_dir(&work)
                .env_clear() // no API keys or other secrets reach build scripts
                .env("PATH", &path)
                .env("HOME", &home)
                .env("CARGO_TARGET_DIR", &self.target_cache)
                .env("CARGO_NET_OFFLINE", "true");
            for keep in ["CARGO_HOME", "RUSTUP_HOME"] {
                if let Ok(v) = std::env::var(keep) {
                    cmd.env(keep, v);
                }
            }
            let r = run_with_timeout(&mut cmd, job.timeout).await?;
            out.push_str(&r.2);
            if !r.0 {
                success = false;
                break;
            }
        }
        Ok(JobOutput {
            success,
            output: trim_output(&out, 12_000),
            elapsed_ms: started.elapsed().as_millis(),
        })
    }
}

async fn run_with_timeout(
    cmd: &mut tokio::process::Command,
    timeout: Duration,
) -> std::io::Result<(bool, Option<i32>, String)> {
    cmd.kill_on_drop(true)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = cmd.spawn()?;
    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(out) => {
            let out = out?;
            let mut text = String::from_utf8_lossy(&out.stderr).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stdout));
            Ok((out.status.success(), out.status.code(), text))
        }
        Err(_) => Ok((
            false,
            None,
            format!("job timed out after {}s", timeout.as_secs()),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_cli_gets_path_and_daemon_env_only() {
        let host = [
            ("PATH", "/usr/local/bin:/usr/bin"),
            ("HOME", "/Users/x"),
            ("DOCKER_CONTEXT", "desktop-linux"),
            ("OPENAI_API_KEY", "sk-secret"),
            ("ANTHROPIC_API_KEY", "sk-ant"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()));
        let keys: Vec<_> = Docker::cli_env(host).into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["PATH", "HOME", "DOCKER_CONTEXT"]);
    }

    #[test]
    fn docker_argv_is_locked_down() {
        let d = Docker {
            image: "wordrust/sandbox:dev".into(),
            target_cache: "/c/target".into(),
            cargo_registry: "/c/registry".into(),
        };
        let argv = d.docker_argv(
            Path::new("/w/cr-1"),
            &JobKind::Build {
                module: "events".into(),
            }
            .argvs()[0],
        );
        let s = argv.join(" ");
        for flag in [
            "--network none",
            "--read-only",
            "--cap-drop ALL",
            "--security-opt no-new-privileges",
            "--user 10001:10001",
        ] {
            assert!(s.contains(flag), "missing {flag}: {s}");
        }
        assert!(s.contains("/c/registry:/cargo/registry:ro"));
        let rel = d.docker_argv(Path::new("eval/runs/r/worktree"), &[]);
        let mount = &rel[rel.iter().position(|a| a == "-v").unwrap() + 1];
        assert!(
            mount.starts_with('/') && mount.ends_with("eval/runs/r/worktree:/work:rw"),
            "{mount}"
        );
        assert!(s.ends_with(
            "wordrust/sandbox:dev cargo build --offline --release --target wasm32-wasip2 -p events"
        ));
        // Only fixed env values; nothing like an API key is forwarded.
        let envs: Vec<_> = argv
            .windows(2)
            .filter(|w| w[0] == "-e")
            .map(|w| w[1].clone())
            .collect();
        assert_eq!(
            envs,
            vec![
                "CARGO_TARGET_DIR=/target",
                "CARGO_HOME=/cargo",
                "CARGO_NET_OFFLINE=true"
            ]
        );
    }

    #[test]
    fn local_unsafe_requires_explicit_opt_in() {
        // SAFETY: test-only env mutation; this test doesn't run in parallel with others reading it.
        unsafe { std::env::remove_var("S3_ALLOW_UNSAFE_LOCAL") };
        assert!(LocalUnsafeDev::new(Path::new("/tmp/x")).is_err());
    }

    #[test]
    fn trim_keeps_head_and_tail() {
        let s = "e".repeat(100) + &"x".repeat(1000) + &"t".repeat(100);
        let t = trim_output(&s, 300);
        assert!(t.starts_with("eeee") && t.ends_with("tttt") && t.contains("omitted"));
    }
}
