//! Running one process with a scrubbed environment and a wall-clock cap, and
//! mirroring a worktree into a scratch directory. Shared by the local backend
//! and the sandbox agent.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::AsyncReadExt;

use super::{SandboxOutput, trim_output};

/// Output kept per stream.
const MAX_OUTPUT: usize = 64 * 1024;

/// Runs `program args…` in `cwd` with exactly `env` (nothing inherited). On
/// timeout the whole process group is killed, so build scripts and test
/// binaries spawned by cargo die too.
pub async fn run(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
    timeout: Duration,
) -> std::io::Result<SandboxOutput> {
    let started = Instant::now();
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let read_out = async {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf).await;
        buf
    };
    let read_err = async {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    };
    let waited = tokio::time::timeout(timeout, async {
        let (status, out, err) = tokio::join!(child.wait(), read_out, read_err);
        (status, out, err)
    })
    .await;
    match waited {
        Ok((status, out, err)) => {
            // Anything the job left running in its process group (a daemonised
            // build script, say) goes too.
            kill_group(pid);
            let status = status?;
            Ok(SandboxOutput {
                success: status.success(),
                exit_code: status.code(),
                timed_out: false,
                stdout: trim_output(&String::from_utf8_lossy(&out), MAX_OUTPUT),
                stderr: trim_output(&String::from_utf8_lossy(&err), MAX_OUTPUT),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        Err(_) => {
            kill_group(pid);
            let _ = child.kill().await;
            Ok(SandboxOutput {
                success: false,
                exit_code: None,
                timed_out: true,
                stdout: String::new(),
                stderr: format!(
                    "the job was stopped after {}s (time cap)",
                    timeout.as_secs()
                ),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
    }
}

#[cfg(unix)]
fn kill_group(pid: Option<u32>) {
    if let Some(pid) = pid {
        // SAFETY: killpg only sends a signal; the group id is our child's pid,
        // which is the group leader because of `process_group(0)`.
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
fn kill_group(_pid: Option<u32>) {}

/// Copies changed files from `src` to `dst`, keeping modification times so cargo
/// fingerprints stay warm, and deletes files no longer in `src`. Skips `.git`
/// and `target`, and never follows or copies symlinks.
pub fn mirror(src: &Path, dst: &Path) -> std::io::Result<()> {
    let skip = |rel: &Path| {
        rel.components()
            .any(|c| matches!(c.as_os_str().to_str(), Some("target" | ".git")))
    };
    // `dst` is writable by earlier jobs, so any directory in it may have been
    // swapped for a symlink. The walk is top-down: each directory is replaced
    // with a real one before anything is written below it.
    if let Some(parent) = dst.parent() {
        // The scratch area above `dst` belongs to the runner, not to jobs.
        std::fs::create_dir_all(parent)?;
    }
    replace_unless_dir(dst)?;
    for entry in walkdir::WalkDir::new(src).follow_links(false) {
        let entry = entry.map_err(std::io::Error::other)?;
        let rel = entry
            .path()
            .strip_prefix(src)
            .map_err(std::io::Error::other)?;
        if rel.as_os_str().is_empty() || skip(rel) || entry.file_type().is_symlink() {
            continue;
        }
        let to = dst.join(rel);
        if entry.file_type().is_dir() {
            replace_unless_dir(&to)?;
            continue;
        }
        let meta = entry.metadata().map_err(std::io::Error::other)?;
        let same = std::fs::symlink_metadata(&to).is_ok_and(|t| {
            t.is_file() && t.len() == meta.len() && t.modified().ok() == meta.modified().ok()
        });
        if !same {
            if std::fs::symlink_metadata(&to).is_ok() {
                // Could be a symlink planted by an earlier job; never write through it.
                std::fs::remove_file(&to).or_else(|_| std::fs::remove_dir_all(&to))?;
            }
            std::fs::copy(entry.path(), &to)?;
            std::fs::File::options()
                .write(true)
                .open(&to)?
                .set_modified(meta.modified()?)?;
        }
    }
    let mut stale = Vec::new();
    for entry in walkdir::WalkDir::new(dst)
        .follow_links(false)
        .contents_first(true)
    {
        let entry = entry.map_err(std::io::Error::other)?;
        let rel = entry
            .path()
            .strip_prefix(dst)
            .map_err(std::io::Error::other)?;
        if rel.as_os_str().is_empty() || skip(rel) {
            continue;
        }
        let in_src = std::fs::symlink_metadata(src.join(rel));
        let keep = match in_src {
            Ok(m) => !m.file_type().is_symlink() && m.is_dir() == entry.file_type().is_dir(),
            Err(_) => false,
        };
        if !keep {
            stale.push((entry.path().to_path_buf(), entry.file_type().is_dir()));
        }
    }
    for (path, dir) in stale {
        if dir {
            let _ = std::fs::remove_dir_all(&path);
        } else {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(())
}

/// Makes `path` a real directory: anything else there (a symlink, a file) is
/// removed first. Its parent must already be a real directory.
fn replace_unless_dir(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => return Ok(()),
        Ok(_) => std::fs::remove_file(path)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    std::fs::create_dir(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_environment_is_scrubbed() {
        // SAFETY: test-only; nothing else in this test binary reads this variable.
        unsafe { std::env::set_var("WR_TEST_SECRET", "hunter2") };
        let out = run(
            Path::new("/usr/bin/env"),
            &[],
            Path::new("/"),
            &[("ONLY".into(), "this".into())],
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(out.success);
        assert!(out.stdout.contains("ONLY=this"));
        assert!(!out.stdout.contains("hunter2"), "{}", out.stdout);
    }

    #[tokio::test]
    async fn the_time_cap_kills_the_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survived");
        // The child shell spawns a grandchild that would write the marker later.
        let script = format!("(sleep 3; touch {}) & sleep 30", marker.display());
        let out = run(
            Path::new("/bin/sh"),
            &["-c".into(), script],
            dir.path(),
            &[],
            Duration::from_millis(500),
        )
        .await
        .unwrap();
        assert!(out.timed_out && !out.success);
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!marker.exists(), "a grandchild outlived the time cap");
    }

    #[cfg(unix)]
    #[test]
    fn mirror_skips_symlinks_and_removes_stale_files() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("a")).unwrap();
        std::fs::write(src.path().join("a/x.rs"), "x").unwrap();
        std::os::unix::fs::symlink("/etc", src.path().join("a/link")).unwrap();
        std::fs::write(dst.path().join("stale.rs"), "old").unwrap();
        mirror(src.path(), dst.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dst.path().join("a/x.rs")).unwrap(),
            "x"
        );
        assert!(std::fs::symlink_metadata(dst.path().join("a/link")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn mirror_never_writes_through_a_planted_directory_symlink() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("modules/m")).unwrap();
        std::fs::write(src.path().join("modules/m/lib.rs"), "x").unwrap();
        // An earlier job replaced /work/modules with a link elsewhere.
        std::os::unix::fs::symlink(outside.path(), dst.path().join("modules")).unwrap();
        super::mirror(src.path(), dst.path()).unwrap();
        assert!(!outside.path().join("m").exists());
        assert!(
            !std::fs::symlink_metadata(dst.path().join("modules"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(dst.path().join("modules/m/lib.rs")).unwrap(),
            "x"
        );
        assert!(!dst.path().join("stale.rs").exists());
    }
}
