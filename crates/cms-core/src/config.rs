//! Layered configuration: defaults, then an optional `cms.toml`, then `CMS_*` env vars.

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Postgres connection URL.
    pub database_url: String,
    /// The data root: all on-disk state lives under it ([`crate::data_root`]).
    pub data_dir: PathBuf,
    /// Refuse to start unless the data root is a mount point. Set in containers
    /// (`CMS_REQUIRE_MOUNT=1`), where an unmounted root is lost on recreate.
    pub require_mount: bool,
    /// Template copied into `<data_dir>/site` by `cms init`.
    pub site_template_dir: PathBuf,
    /// Address the HTTP server binds to.
    pub bind: String,
    /// Public base URL, used for absolute links and the cookie `Secure` flag.
    pub base_url: String,
    /// Directory of object-type schema files (`*.toml`).
    pub schemas_dir: PathBuf,
    /// Built admin SPA, served at `/admin` when the directory exists.
    pub admin_dir: PathBuf,
    /// Directory of themes; the renderer picks `themes_dir/<theme>`.
    pub themes_dir: PathBuf,
    /// Active theme id.
    pub theme: String,
    /// Compiled site modules to load at start: one subdirectory per module with
    /// `module.toml`, `<id>.wasm` and `schemas/`. Unset means no modules. (Until
    /// releases land (E10), this stands in for the active release's modules.)
    pub modules_dir: Option<PathBuf>,
    /// The preview database, where the builder provisions each change
    /// request's preview schema (E11-05). Unset means the main database.
    pub preview_database_url: Option<String>,
    /// Outgoing email: transport, From address, SMTP server (E09b-01).
    pub email: crate::email::EmailConfig,
    /// Whether admins are told about newer core releases (E07-11). Off means
    /// no request to the feed is ever made (`CMS_UPDATE_CHECK=off`).
    pub update_check: bool,
    /// The release feed checked for updates (`CMS_UPDATE_FEED`).
    pub update_feed: String,
    /// Days after a module purge before backups taken earlier are rewritten
    /// without its data (`CMS_PURGE_GRACE_DAYS`, default 7). Until then the
    /// purge can be cancelled and a backup restored to undo it.
    pub purge_grace_days: u32,
    /// Module HTTP egress (E11-10): which hosts may resolve to private
    /// addresses, and an optional forward proxy.
    pub egress: crate::egress::EgressConfig,
    /// OAuth client registration and the client allow/deny lists (E13-11).
    pub oauth: crate::oauth::policy::OAuthConfig,
    /// Stripe's API (`CMS_STRIPE_API`): `https://api.stripe.com` unless a
    /// test points it at a stand-in.
    pub stripe_api: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            database_url: "postgres:///wordrust?host=/tmp".into(),
            data_dir: "./data".into(),
            require_mount: false,
            site_template_dir: "./templates/site".into(),
            bind: "127.0.0.1:8080".into(),
            base_url: "http://127.0.0.1:8080".into(),
            schemas_dir: "./schemas".into(),
            admin_dir: "./admin/dist".into(),
            themes_dir: "./themes".into(),
            theme: "default".into(),
            modules_dir: None,
            preview_database_url: None,
            email: crate::email::EmailConfig::default(),
            update_check: true,
            update_feed: crate::updates::DEFAULT_FEED.into(),
            purge_grace_days: 7,
            egress: crate::egress::EgressConfig::default(),
            oauth: crate::oauth::policy::OAuthConfig::default(),
            stripe_api: crate::commerce::payments::STRIPE_API.into(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("reading {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("parsing {path}: {source}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
}

impl Config {
    /// Loads `file` if given (an explicit file must exist), else `./cms.toml` if present,
    /// then applies env overrides from the process environment.
    pub fn load(file: Option<&Path>) -> Result<Self, ConfigError> {
        let mut cfg = match file {
            Some(path) => Self::from_file(path)?,
            None if Path::new("cms.toml").exists() => Self::from_file(Path::new("cms.toml"))?,
            None => Self::default(),
        };
        cfg.apply_env(|k| std::env::var(k).ok());
        Ok(cfg)
    }

    fn from_file(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.into(),
            source,
        })?;
        toml::from_str(&text).map_err(|source| ConfigError::Parse {
            path: path.into(),
            source: Box::new(source),
        })
    }

    /// Applies `CMS_*` overrides. `get` is injected so tests don't touch the process env.
    pub fn apply_env(&mut self, get: impl Fn(&str) -> Option<String>) {
        if let Some(v) = get("CMS_DATABASE_URL") {
            self.database_url = v;
        }
        if let Some(v) = get("CMS_DATA_DIR") {
            self.data_dir = v.into();
        }
        if let Some(v) = get("CMS_REQUIRE_MOUNT") {
            self.require_mount = matches!(v.trim(), "1" | "true" | "yes");
        }
        if let Some(v) = get("CMS_SITE_TEMPLATE_DIR") {
            self.site_template_dir = v.into();
        }
        if let Some(v) = get("CMS_BIND") {
            self.bind = v;
        }
        if let Some(v) = get("CMS_BASE_URL") {
            self.base_url = v;
        }
        if let Some(v) = get("CMS_SCHEMAS_DIR") {
            self.schemas_dir = v.into();
        }
        if let Some(v) = get("CMS_ADMIN_DIR") {
            self.admin_dir = v.into();
        }
        if let Some(v) = get("CMS_THEMES_DIR") {
            self.themes_dir = v.into();
        }
        if let Some(v) = get("CMS_THEME") {
            self.theme = v;
        }
        if let Some(v) = get("CMS_MODULES_DIR") {
            self.modules_dir = (!v.trim().is_empty()).then(|| v.into());
        }
        if let Some(v) = get("CMS_STRIPE_API") {
            self.stripe_api = v.trim_end_matches('/').to_string();
        }
        if let Some(v) = get("CMS_PREVIEW_DATABASE_URL") {
            self.preview_database_url = (!v.trim().is_empty()).then_some(v);
        }
        self.email.apply_env(&get);
        if let Some(v) = get("CMS_UPDATE_CHECK") {
            self.update_check = !matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "off" | "0" | "false" | "no" | "disabled"
            );
        }
        if let Some(v) = get("CMS_UPDATE_FEED") {
            self.update_feed = v;
        }
        if let Some(v) = get("CMS_PURGE_GRACE_DAYS").and_then(|v| v.trim().parse().ok()) {
            self.purge_grace_days = v;
        }
        if let Some(v) = get("CMS_EGRESS_PRIVATE_HOSTS") {
            self.egress.private_hosts = v
                .split(',')
                .map(|h| h.trim().to_ascii_lowercase())
                .filter(|h| !h.is_empty())
                .collect();
        }
        if let Some(v) = get("CMS_EGRESS_RESOLVE") {
            self.egress.resolve = v
                .split(',')
                .filter_map(|pair| {
                    let (host, ip) = pair.split_once('=')?;
                    Some((host.trim().to_ascii_lowercase(), ip.trim().parse().ok()?))
                })
                .collect();
        }
        if let Some(v) = get("CMS_EGRESS_PROXY") {
            self.egress.proxy = (!v.trim().is_empty()).then_some(v);
        }
        let on = |v: String| !matches!(v.trim(), "0" | "false" | "no" | "off");
        let list = |v: String| -> Vec<String> {
            v.split(',')
                .map(|e| e.trim().to_string())
                .filter(|e| !e.is_empty())
                .collect()
        };
        if let Some(v) = get("CMS_OAUTH_CIMD") {
            self.oauth.cimd = on(v);
        }
        if let Some(v) = get("CMS_OAUTH_DCR") {
            self.oauth.dcr = on(v);
        }
        if let Some(v) = get("CMS_OAUTH_ALLOW") {
            self.oauth.allow = list(v);
        }
        if let Some(v) = get("CMS_OAUTH_DENY") {
            self.oauth.deny = list(v);
        }
    }

    pub fn uploads_dir(&self) -> PathBuf {
        self.data_root().uploads()
    }

    pub fn data_root(&self) -> crate::data_root::DataRoot {
        crate::data_root::DataRoot::new(&self.data_dir)
    }

    /// Whether cookies should carry the `Secure` flag.
    pub fn secure_cookies(&self) -> bool {
        self.base_url.starts_with("https://")
    }

    /// `base_url` without a trailing slash.
    pub fn base(&self) -> &str {
        self.base_url.trim_end_matches('/')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_checks_can_be_turned_off() {
        let mut cfg = Config::default();
        assert!(cfg.update_check);
        cfg.apply_env(|k| (k == "CMS_UPDATE_CHECK").then(|| "off".to_string()));
        assert!(!cfg.update_check);
    }

    #[test]
    fn env_overrides_file_values() {
        let mut cfg: Config = toml::from_str("bind = \"0.0.0.0:9000\"\ntheme = \"x\"").unwrap();
        cfg.apply_env(|k| (k == "CMS_BIND").then(|| "127.0.0.1:1".to_string()));
        assert_eq!(cfg.bind, "127.0.0.1:1");
        assert_eq!(cfg.theme, "x");
        assert_eq!(cfg.data_dir, PathBuf::from("./data"));
    }

    #[test]
    fn require_mount_from_env() {
        let mut cfg = Config::default();
        assert!(!cfg.require_mount);
        cfg.apply_env(|k| (k == "CMS_REQUIRE_MOUNT").then(|| "1".to_string()));
        assert!(cfg.require_mount);
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(toml::from_str::<Config>("databse_url = \"x\"").is_err());
    }

    #[test]
    fn secure_cookies_follow_base_url() {
        let cfg = Config {
            base_url: "https://example.com/".into(),
            ..Config::default()
        };
        assert!(cfg.secure_cookies());
        assert_eq!(cfg.base(), "https://example.com");
    }
}
