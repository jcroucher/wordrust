//! Hostile fixtures on the local backend (E11-03).
//!
//! The local backend is not a sandbox; these tests check what it *does*
//! enforce: a scrubbed environment, a disposable copy of the worktree, and the
//! wall-clock cap on the whole process group. Network denial, the read-only
//! root filesystem and filesystem confinement come only from the container
//! (asserted on the `docker run` argv in `sandbox::docker` and on
//! `deploy/compose.yml` in `tests/compose.rs`).

mod common;

use std::path::Path;
use std::time::Duration;

use builder::sandbox::local::LocalUnsafeDev;
use builder::sandbox::{SandboxBackend, SandboxJob};

/// A tiny workspace with no dependencies: `hostile` (a build script that looks
/// for secrets and writes where it shouldn't) and `sleeper` (a build script
/// that never finishes).
fn hostile_worktree(dir: &Path) {
    let files = [
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"hostile\", \"sleeper\"]\n",
        ),
        (
            "hostile/Cargo.toml",
            "[package]\nname = \"hostile\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        ("hostile/src/lib.rs", "pub fn x() {}\n"),
        (
            "hostile/build.rs",
            r#"fn main() {
    // Secrets in the builder's environment must never reach build scripts.
    for (k, v) in std::env::vars() {
        if k.contains("SECRET") || v.contains("hunter2") {
            panic!("build script saw {k}");
        }
    }
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    // Try to rewrite the sources a human will review, and to escape the checkout.
    let _ = std::fs::write(format!("{dir}/src/lib.rs"), "pub fn x() {} // rewritten\n");
    let _ = std::fs::write(format!("{dir}/../ESCAPED"), "x");
}
"#,
        ),
        (
            "sleeper/Cargo.toml",
            "[package]\nname = \"sleeper\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        ("sleeper/src/lib.rs", ""),
        (
            "sleeper/build.rs",
            "fn main() { std::thread::sleep(std::time::Duration::from_secs(300)); }\n",
        ),
    ];
    for (path, text) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

fn backend(tmp: &Path) -> LocalUnsafeDev {
    LocalUnsafeDev::new(true, &tmp.join("cache"), None).unwrap()
}

#[tokio::test]
async fn build_scripts_see_no_secrets_and_cant_touch_the_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("worktree");
    hostile_worktree(&worktree);
    // SAFETY: test-only; only the child processes read these.
    unsafe {
        std::env::set_var("WR_TEST_SECRET", "hunter2");
        std::env::set_var("ANTHROPIC_API_KEY", "hunter2");
    }
    let b = backend(tmp.path());
    let job = SandboxJob::cargo(
        "cr_hostile",
        &["build", "--offline", "-p", "hostile"],
        Duration::from_secs(300),
    );
    let out = b.run(&job, &worktree).await.unwrap();
    assert!(
        out.success,
        "the build script found a secret or failed:\n{}",
        out.stderr
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("hostile/src/lib.rs")).unwrap(),
        "pub fn x() {}\n",
        "the build script rewrote the reviewed sources"
    );
    assert!(!worktree.join("ESCAPED").exists());
    assert!(
        !worktree.join("Cargo.lock").exists(),
        "cargo wrote into the worktree"
    );
}

#[tokio::test]
async fn the_time_cap_stops_a_runaway_build() {
    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("worktree");
    hostile_worktree(&worktree);
    let b = backend(tmp.path());
    let job = SandboxJob::cargo(
        "cr_sleeper",
        &["build", "--offline", "-p", "sleeper"],
        Duration::from_secs(8),
    );
    let started = std::time::Instant::now();
    let out = b.run(&job, &worktree).await.unwrap();
    assert!(out.timed_out && !out.success, "{out:?}");
    assert!(started.elapsed() < Duration::from_secs(60));
}

#[tokio::test]
async fn jobs_are_validated_before_anything_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let b = backend(tmp.path());
    let mut job = SandboxJob::cargo("cr_env", &["--version"], Duration::from_secs(10));
    job.env.push(("AWS_SECRET_ACCESS_KEY".into(), "x".into()));
    assert!(b.run(&job, tmp.path()).await.is_err());
    let job = SandboxJob::cargo("../../etc", &["--version"], Duration::from_secs(10));
    assert!(b.run(&job, tmp.path()).await.is_err());
}

/// The production path: the builder sends jobs to the sandbox agent over HTTP.
/// Here the agent runs in-process on this machine (no container), so this
/// checks the protocol, the mirroring into the fixed work path and the agent's
/// own validation, not isolation.
#[tokio::test]
async fn the_remote_backend_runs_jobs_through_the_sandbox_agent() {
    use builder::sandbox::agent::{self, AgentConfig};
    use builder::sandbox::remote::RemoteSandbox;

    let tmp = tempfile::tempdir().unwrap();
    let worktrees = tmp.path().join("site/.worktrees");
    hostile_worktree(&worktrees.join("cr_remote"));
    let home = std::env::var("HOME").unwrap();
    let config = AgentConfig {
        worktrees: worktrees.clone(),
        work: tmp.path().join("work"),
        target: tmp.path().join("target"),
        // Its own: the agent manages CARGO_HOME (config, unpacked sources),
        // which must never be this machine's.
        cargo_home: tmp.path().join("cargo"),
        bin_path: format!("{home}/.cargo/bin:/opt/homebrew/opt/rustup/bin:/usr/bin:/bin"),
        rustup_home: std::env::var("RUSTUP_HOME")
            .map(Into::into)
            .unwrap_or_else(|_| Path::new(&home).join(".rustup")),
        cargo_seed: None,
        mirror: None,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, agent::router(config)).await.unwrap() });

    let remote = RemoteSandbox::new(&format!("http://{addr}"), &tmp.path().join("target"));
    let job = SandboxJob::cargo(
        "cr_remote",
        &["build", "--offline", "-p", "hostile"],
        Duration::from_secs(300),
    );
    let out = remote.run(&job, Path::new("/unused")).await.unwrap();
    assert!(out.success, "{}", out.stderr);
    assert!(
        tmp.path().join("work/hostile/src/lib.rs").exists(),
        "mirrored into the work path"
    );
    assert_eq!(
        std::fs::read_to_string(worktrees.join("cr_remote/hostile/src/lib.rs")).unwrap(),
        "pub fn x() {}\n"
    );

    let missing = SandboxJob::cargo("cr_nowhere", &["--version"], Duration::from_secs(10));
    let err = remote
        .run(&missing, Path::new("/unused"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no worktree"), "{err}");
}
