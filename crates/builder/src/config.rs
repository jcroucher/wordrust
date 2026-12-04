//! Builder configuration, from environment variables (the builder has no
//! config file; compose sets these).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use cms_core::data_root::DataRoot;

use crate::checks::{ChecksConfig, MigrationDryRun, TestHostSetup};
use crate::sandbox::SandboxBackend;
use crate::sandbox::docker::DockerSandbox;
use crate::sandbox::local::{LocalUnsafeDev, OPT_IN_VAR};
use crate::sandbox::remote::RemoteSandbox;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxKind {
    /// The `sandbox` container's agent (compose).
    Remote,
    /// `docker run` per job (the builder outside compose).
    Docker,
    /// No sandbox at all (development, opt-in).
    LocalUnsafeDev,
}

#[derive(Debug, Clone)]
pub struct BuilderConfig {
    /// The production database: the job queue and builder state.
    pub database_url: String,
    pub data_dir: PathBuf,
    /// Core `schemas/`.
    pub core_schemas: PathBuf,
    /// The preview database (a separate database; never production data).
    pub preview_database_url: String,
    pub sandbox: SandboxKind,
    /// `BUILDER_SANDBOX_URL`, for [`SandboxKind::Remote`].
    pub sandbox_url: String,
    /// `BUILDER_SANDBOX_IMAGE`, for [`SandboxKind::Docker`].
    pub sandbox_image: String,
    /// `BUILDER_SANDBOX_NETWORK`: the network docker jobs that need the
    /// preview database join.
    pub sandbox_network: String,
    /// The preview database as the sandbox reaches it (`test-host`).
    pub sandbox_database_url: Option<String>,
    /// Core `schemas/` as the sandbox sees it.
    pub sandbox_core_schemas: PathBuf,
    /// Core `themes/` (`CMS_THEMES_DIR`), and as the sandbox sees it
    /// (`BUILDER_SANDBOX_THEMES`): sites without a theme of their own use these.
    pub core_themes: PathBuf,
    pub sandbox_core_themes: PathBuf,
    /// `BUILDER_PERF_BUDGET` (default on): time the change request's pages
    /// against main's in the gate (E11-11).
    pub perf_budget: bool,
    pub allow_unsafe_local: bool,
    /// `test-host` for the local backend.
    pub test_host: Option<PathBuf>,
    pub step_timeout: Duration,
    pub gitleaks: bool,
    pub cargo_deny: bool,
    /// `BUILDER_CLONE_DRY_RUN` (default on): try backfills on a production
    /// clone (E11-12).
    pub clone_dry_run: bool,
    /// `BUILDER_CLONE_DATABASE_URL`: where the clone's scratch schema is made
    /// (default: the production database). Refused when it's the preview
    /// database or the sandbox's, which the sandbox can reach.
    pub clone_database_url: String,
    /// `BUILDER_CLONE_MAX_BYTES`: larger databases aren't cloned.
    pub clone_max_bytes: i64,
    /// `BUILDER_CRATE_MIRROR` (default off; compose turns it on): sync the
    /// crate mirror in `data/cache/crates`, which sandbox builds then take
    /// crates from, and check lockfiles against it in the gate (E11-09).
    pub crate_mirror: bool,
    /// Where the mirror syncs from (`BUILDER_CRATES_INDEX_URL`,
    /// `BUILDER_CRATES_DOWNLOAD_URL`, `BUILDER_CRATES_API_URL`,
    /// `BUILDER_OSV_URL`; crates.io and OSV by default).
    pub crate_upstream: crate::mirror::Upstream,
    /// `BUILDER_PREVIEW_MASKED_ROWS`: copy this many of the newest production
    /// rows per type, PII masked, into previews (E11-10). Unset: off.
    pub masked_preview_rows: Option<i64>,
}

impl BuilderConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let database_url =
            get("CMS_DATABASE_URL").unwrap_or_else(|| "postgres:///wordrust?host=/tmp".into());
        let sandbox = match get("BUILDER_SANDBOX").as_deref().unwrap_or("remote") {
            "remote" => SandboxKind::Remote,
            "docker" => SandboxKind::Docker,
            "local-unsafe-dev" => SandboxKind::LocalUnsafeDev,
            other => bail!("BUILDER_SANDBOX={other}: use remote, docker or local-unsafe-dev"),
        };
        let flag = |k: &str, default: bool| {
            get(k).map_or(default, |v| matches!(v.as_str(), "1" | "true" | "yes"))
        };
        let preview_database_url =
            get("CMS_PREVIEW_DATABASE_URL").unwrap_or_else(|| database_url.clone());
        Ok(Self {
            data_dir: get("CMS_DATA_DIR")
                .unwrap_or_else(|| "./data".into())
                .into(),
            core_schemas: get("CMS_SCHEMAS_DIR")
                .unwrap_or_else(|| "./schemas".into())
                .into(),
            sandbox_database_url: get("BUILDER_SANDBOX_DATABASE_URL")
                .or_else(|| (sandbox != SandboxKind::Remote).then(|| preview_database_url.clone())),
            preview_database_url,
            sandbox,
            sandbox_url: get("BUILDER_SANDBOX_URL").unwrap_or_else(|| "http://sandbox:7070".into()),
            sandbox_image: get("BUILDER_SANDBOX_IMAGE")
                .unwrap_or_else(|| "ghcr.io/jcroucher/wordrust/sandbox:dev".into()),
            sandbox_network: get("BUILDER_SANDBOX_NETWORK")
                .unwrap_or_else(|| "wordrust_sandbox".into()),
            sandbox_core_schemas: get("BUILDER_SANDBOX_SCHEMAS")
                .map(PathBuf::from)
                .unwrap_or_else(|| "/opt/wordrust/schemas".into()),
            core_themes: get("CMS_THEMES_DIR")
                .unwrap_or_else(|| "./themes".into())
                .into(),
            sandbox_core_themes: get("BUILDER_SANDBOX_THEMES")
                .map(PathBuf::from)
                .unwrap_or_else(|| "/opt/wordrust/themes".into()),
            perf_budget: flag("BUILDER_PERF_BUDGET", true),
            allow_unsafe_local: flag(OPT_IN_VAR, false),
            test_host: get("BUILDER_TEST_HOST").map(PathBuf::from),
            step_timeout: Duration::from_secs(
                get("BUILDER_STEP_TIMEOUT_SECS")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(900),
            ),
            gitleaks: flag("BUILDER_GITLEAKS", true),
            cargo_deny: flag("BUILDER_CARGO_DENY", true),
            clone_dry_run: flag("BUILDER_CLONE_DRY_RUN", true),
            clone_database_url: get("BUILDER_CLONE_DATABASE_URL")
                .unwrap_or_else(|| database_url.clone()),
            clone_max_bytes: get("BUILDER_CLONE_MAX_BYTES")
                .and_then(|v| v.parse().ok())
                .unwrap_or(cms_core::ops::clone::DEFAULT_MAX_BYTES),
            crate_mirror: flag("BUILDER_CRATE_MIRROR", false),
            masked_preview_rows: get("BUILDER_PREVIEW_MASKED_ROWS")
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|n| *n > 0)
                .map(|n| n.min(100)),
            crate_upstream: {
                let d = crate::mirror::Upstream::default();
                crate::mirror::Upstream {
                    index_url: get("BUILDER_CRATES_INDEX_URL").unwrap_or(d.index_url),
                    download_url: get("BUILDER_CRATES_DOWNLOAD_URL").unwrap_or(d.download_url),
                    api_url: get("BUILDER_CRATES_API_URL").or(d.api_url),
                    osv_url: get("BUILDER_OSV_URL").or(d.osv_url),
                }
            },
            database_url,
        })
    }

    /// The crate mirror, unless `BUILDER_CRATE_MIRROR` is off.
    pub fn mirror(&self) -> Option<crate::mirror::MirrorConfig> {
        self.crate_mirror.then(|| crate::mirror::MirrorConfig {
            dir: crate::mirror::default_dir(self.data_root().root()),
            upstream: self.crate_upstream.clone(),
        })
    }

    /// The production-clone dry run, unless it's off or its target is a
    /// database the sandbox can reach (then it's off, with a warning).
    pub fn clone_dry_run(&self) -> Option<crate::clone::CloneDryRun> {
        if !self.clone_dry_run {
            return None;
        }
        let reachable = self.clone_database_url == self.preview_database_url
            || self.sandbox_database_url.as_deref() == Some(self.clone_database_url.as_str());
        if reachable {
            tracing::warn!(
                "the production-clone dry run is off: its database is the preview database, which the sandbox can reach; set BUILDER_CLONE_DATABASE_URL to another one"
            );
            return None;
        }
        Some(crate::clone::CloneDryRun {
            source_url: self.database_url.clone(),
            target_url: self.clone_database_url.clone(),
            scratch_dir: crate::clone::scratch_dir(self.data_root().root()),
            max_bytes: self.clone_max_bytes,
        })
    }

    pub fn data_root(&self) -> DataRoot {
        DataRoot::new(&self.data_dir)
    }

    pub fn backend(&self) -> anyhow::Result<Arc<dyn SandboxBackend>> {
        let root = self.data_root();
        let cache = root.root().join("cache");
        Ok(match self.sandbox {
            SandboxKind::Remote => {
                Arc::new(RemoteSandbox::new(&self.sandbox_url, &cache.join("target")))
            }
            SandboxKind::Docker => Arc::new(DockerSandbox::new(
                &self.sandbox_image,
                &cache.join("target"),
                self.mirror().map(|m| m.dir).as_deref(),
                &self.sandbox_network,
            )),
            SandboxKind::LocalUnsafeDev => {
                let local = LocalUnsafeDev::new(
                    self.allow_unsafe_local,
                    &cache.join("sandbox-local"),
                    self.test_host.clone(),
                )
                .map_err(anyhow::Error::msg)?
                .with_mirror(self.mirror().map(|m| m.dir));
                tracing::warn!(
                    "sandbox: local-unsafe-dev — repo code runs as this user, without isolation"
                );
                Arc::new(local)
            }
        })
    }

    pub fn checks(&self) -> ChecksConfig {
        let (core_schemas_in_sandbox, core_themes_in_sandbox) = match self.sandbox {
            SandboxKind::LocalUnsafeDev => (self.core_schemas.clone(), self.core_themes.clone()),
            _ => (
                self.sandbox_core_schemas.clone(),
                self.sandbox_core_themes.clone(),
            ),
        };
        ChecksConfig {
            artifacts_dir: self.data_root().root().join("cache/artifacts"),
            step_timeout: self.step_timeout,
            test_host: self
                .sandbox_database_url
                .clone()
                .map(|database_url| TestHostSetup {
                    database_url,
                    core_schemas: core_schemas_in_sandbox,
                    core_themes: Some(core_themes_in_sandbox.clone()),
                }),
            migrations: Some(MigrationDryRun {
                database_url: self.preview_database_url.clone(),
                core_schemas: self.core_schemas.clone(),
                base_site: self.data_root().site(),
                clone: self.clone_dry_run(),
            }),
            cargo_deny: self.cargo_deny && self.tool_available("cargo-deny"),
            gitleaks: self.gitleaks && self.tool_available("gitleaks"),
            warm_base: true,
            mirror: self.mirror(),
            perf: (self.perf_budget && self.sandbox_database_url.is_some()).then(|| {
                crate::checks::PerfBudget::new(&self.data_root().site(), &core_themes_in_sandbox)
            }),
        }
    }

    /// Container images ship the tools; on the local backend they must be on PATH.
    fn tool_available(&self, tool: &str) -> bool {
        if self.sandbox != SandboxKind::LocalUnsafeDev {
            return true;
        }
        let home = std::env::var("HOME").unwrap_or_default();
        [
            format!("{home}/.cargo/bin"),
            "/opt/homebrew/opt/rustup/bin".into(),
            "/usr/local/bin".into(),
            "/opt/homebrew/bin".into(),
            "/usr/bin".into(),
        ]
        .iter()
        .any(|d| PathBuf::from(d).join(tool).is_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_the_remote_sandbox() {
        let c = BuilderConfig::from_lookup(|_| None).unwrap();
        assert_eq!(c.sandbox, SandboxKind::Remote);
        assert_eq!(c.sandbox_url, "http://sandbox:7070");
        assert!(
            c.sandbox_database_url.is_none(),
            "remote needs an explicit sandbox DB URL"
        );
    }

    #[test]
    fn local_needs_the_opt_in() {
        let c = BuilderConfig::from_lookup(|k| {
            (k == "BUILDER_SANDBOX").then(|| "local-unsafe-dev".into())
        })
        .unwrap();
        assert!(c.backend().is_err());
        assert!(BuilderConfig::from_lookup(|_| Some("bogus".into())).is_err());
    }
}
