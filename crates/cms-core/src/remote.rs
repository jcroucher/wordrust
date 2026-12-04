//! Remote Git push/pull (E09c-03), as `cms` sees it.
//!
//! The builder owns the site repo, so it does the pushing and pulling; `cms`
//! keeps the configuration and the credential and asks for runs:
//!
//! - `git.remote` (setting): the URL, the branch and whether to push after
//!   each release.
//! - `git.remote.credential` (setting): an HTTPS token or an SSH deploy key,
//!   sealed with the master key like any write-only secret. The API only says
//!   whether one is set and of which kind.
//!
//! The builder never sees `data/secrets/`, so it can't open the master-key
//! seal. For each run `cms` opens the credential and seals it again with the
//! **handoff key**, `<site>/.git/wordrust/handoff.key`: a key that lives with
//! the site repo (readable by both services, never committed, pushed or
//! exported), so the job row in the database holds nothing usable on its own.
//!
//! A pull fetches into the builder's own ref and, when there's something new,
//! opens an **external change request** (E09c-04). It never touches `main`
//! and never deploys: the commits go through the checks gate and a step-up
//! approval like the agent's.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::{AuthUser, Role, step_up::require_step_up};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::{audit, jobs, secrets, settings};

pub const SETTING: &str = "git.remote";
pub const CREDENTIAL: &str = "git.remote.credential";

pub const JOB_PUSH: &str = "builder.remote.push";
pub const JOB_PULL: &str = "builder.remote.pull";
/// Checks and review of an external change request (E09c-04).
pub const JOB_REVIEW: &str = "builder.external.review";

const CREDENTIAL_CONTEXT: &str = "git.remote.credential";
const HANDOFF_CONTEXT: &str = "git.remote.handoff";

/// A directory under which local (path or `file://`) remotes are allowed, for
/// a remote on a mounted disk and for tests. Unset: local remotes are refused,
/// since a local path could point into the data root.
pub const LOCAL_REMOTES_ENV: &str = "CMS_GIT_LOCAL_REMOTES";

/// The `git.remote` setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteConfig {
    pub url: String,
    /// The remote branch `main` is pushed to and pulled from.
    pub branch: String,
    /// Push `main` after each release goes live.
    #[serde(default)]
    pub push_on_release: bool,
}

/// How the builder authenticates to the remote.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Credential {
    /// HTTPS with a token as the password (GitHub, GitLab, Gitea).
    Token {
        #[serde(default = "token_user")]
        username: String,
        token: String,
    },
    /// SSH with a deploy key (OpenSSH private key text).
    SshKey {
        #[serde(default = "ssh_user")]
        username: String,
        private_key: String,
        #[serde(default)]
        passphrase: Option<String>,
    },
}

fn token_user() -> String {
    "x-access-token".into()
}

fn ssh_user() -> String {
    "git".into()
}

impl Credential {
    pub fn kind(&self) -> &'static str {
        match self {
            Credential::Token { .. } => "token",
            Credential::SshKey { .. } => "ssh_key",
        }
    }
}

/// Never prints the secret.
impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Credential({}, [redacted])", self.kind())
    }
}

/// What a push or pull job carries: the remote, and the credential sealed
/// with the handoff key.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSpec {
    pub url: String,
    pub branch: String,
    #[serde(default)]
    pub credential: Option<String>,
}

impl fmt::Debug for RemoteSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteSpec")
            .field("url", &self.url)
            .field("branch", &self.branch)
            .field("credential", &self.credential.as_ref().map(|_| "[sealed]"))
            .finish()
    }
}

/// The handoff key's path inside the site repo's `.git` (never committed,
/// pushed or in a ref mirror).
pub fn handoff_key_path(site: &Path) -> PathBuf {
    site.join(".git").join("wordrust").join("handoff.key")
}

/// The handoff key, created on first use by whichever service needs it first
/// (the builder creates it at startup; `cms` mounts the repo read-only).
pub fn handoff_key(site: &Path) -> std::io::Result<[u8; 32]> {
    secrets::key(&handoff_key_path(site))
}

pub fn seal_for_builder(site: &Path, credential: &Credential) -> std::io::Result<String> {
    let key = handoff_key(site)?;
    let json = serde_json::to_vec(credential).map_err(std::io::Error::other)?;
    Ok(secrets::seal(&key, HANDOFF_CONTEXT, &json))
}

/// The builder's side of the handoff.
pub fn open_handoff(site: &Path, sealed: &str) -> Result<Credential, String> {
    let key = handoff_key(site).map_err(|e| format!("reading the handoff key: {e}"))?;
    let plain = secrets::open(&key, HANDOFF_CONTEXT, sealed)
        .map_err(|e| format!("the remote credential can't be opened: {e}"))?;
    serde_json::from_slice(&plain).map_err(|_| "the remote credential is malformed".into())
}

/// What kind of remote a URL is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlKind {
    Https,
    Ssh,
    /// A local repository, allowed under [`LOCAL_REMOTES_ENV`] only.
    Local(PathBuf),
}

pub fn local_root_from_env() -> Option<PathBuf> {
    std::env::var_os(LOCAL_REMOTES_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Checks a remote URL: `https://host/…`, `ssh://[user@]host/…`,
/// `user@host:path`, or a local path inside `local_root`. Credentials in the
/// URL are refused (they belong in the credential store), as are other
/// schemes and transport helpers.
pub fn check_url(url: &str, local_root: Option<&Path>) -> Result<UrlKind, String> {
    let url = url.trim();
    if url.is_empty() || url.len() > 500 || url.chars().any(|c| c.is_control() || c == ' ') {
        return Err("Enter the remote's URL (no spaces, up to 500 characters).".into());
    }
    if url.contains("::") || url.starts_with('-') {
        return Err("That kind of Git URL isn't supported.".into());
    }
    let local = |path: &Path| -> Result<UrlKind, String> {
        let Some(root) = local_root else {
            return Err(format!(
                "Local remotes are off. Set {LOCAL_REMOTES_ENV} to the directory that may hold them."
            ));
        };
        let root = root
            .canonicalize()
            .map_err(|e| format!("{LOCAL_REMOTES_ENV}: {e}"))?;
        let path = path
            .canonicalize()
            .map_err(|_| "That local repository doesn't exist.".to_string())?;
        if !path.starts_with(&root) || path == root {
            return Err(format!("A local remote must be inside {}.", root.display()));
        }
        Ok(UrlKind::Local(path))
    };
    if let Some(rest) = url.strip_prefix("file://") {
        return local(Path::new(rest));
    }
    if url.starts_with('/') {
        return local(Path::new(url));
    }
    if url.contains("://") {
        let parsed = url::Url::parse(url).map_err(|_| "That isn't a valid URL.".to_string())?;
        if parsed.host_str().is_none_or(str::is_empty) {
            return Err("The URL needs a host.".into());
        }
        if parsed.password().is_some()
            || (parsed.scheme() == "https" && !parsed.username().is_empty())
        {
            return Err(
                "Don't put credentials in the URL; add a token or deploy key instead.".into(),
            );
        }
        return match parsed.scheme() {
            "https" => Ok(UrlKind::Https),
            "ssh" => Ok(UrlKind::Ssh),
            other => Err(format!(
                "{other}:// remotes aren't supported; use https:// or SSH."
            )),
        };
    }
    // scp-like: user@host:path
    if let Some((user_host, path)) = url.split_once(':')
        && let Some((user, host)) = user_host.split_once('@')
        && !user.is_empty()
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        && !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
        && !path.is_empty()
    {
        return Ok(UrlKind::Ssh);
    }
    Err("Use an https:// URL, an SSH URL (git@host:owner/repo.git) or a local path.".into())
}

/// A branch name we're willing to push to or pull from.
pub fn check_branch(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 100
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c))
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//");
    if ok {
        Ok(())
    } else {
        Err("Use a plain branch name such as main.".into())
    }
}

pub async fn config(pool: &PgPool) -> ApiResult<Option<RemoteConfig>> {
    Ok(settings::get(pool, SETTING)
        .await?
        .and_then(|v| serde_json::from_value(v).ok()))
}

fn require_admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "Only admins can manage the Git remote.",
        ))
    }
}

/// `PUT /site/remote`: `{url, branch?, push_on_release?, credential?}`.
/// `credential` is `{kind: "token", token, username?}`,
/// `{kind: "ssh_key", private_key, username?, passphrase?}`, `null` to remove
/// it, or absent to keep it. Admins with a fresh step-up.
pub async fn configure(state: &AppState, user: &AuthUser, body: &Value) -> ApiResult<Value> {
    require_admin(user)?;
    require_step_up(user)?;
    let url = body
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::field("url", "Enter the remote's URL."))?
        .trim()
        .to_string();
    check_url(&url, local_root_from_env().as_deref()).map_err(|m| ApiError::field("url", m))?;
    let branch = match body.get("branch") {
        None | Some(Value::Null) => "main".to_string(),
        Some(Value::String(b)) => b.trim().to_string(),
        Some(_) => {
            return Err(ApiError::field(
                "branch",
                "Use a plain branch name such as main.",
            ));
        }
    };
    check_branch(&branch).map_err(|m| ApiError::field("branch", m))?;
    let push_on_release = match body.get("push_on_release") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(ApiError::field("push_on_release", "Use true or false.")),
    };
    let credential = match body.get("credential") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => {
            let c: Credential = serde_json::from_value(v.clone()).map_err(|_| {
                ApiError::field(
                    "credential",
                    "Give a token ({kind: \"token\", token}) or a deploy key ({kind: \"ssh_key\", private_key}).",
                )
            })?;
            let secret_len = match &c {
                Credential::Token { token, .. } => token.len(),
                Credential::SshKey { private_key, .. } => private_key.len(),
            };
            if secret_len == 0 || secret_len > 16 * 1024 {
                return Err(ApiError::field(
                    "credential",
                    "The secret is empty or too long.",
                ));
            }
            Some(Some(c))
        }
    };
    let config = RemoteConfig {
        url,
        branch,
        push_on_release,
    };
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES ($1, $2)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
    )
    .bind(SETTING)
    .bind(serde_json::to_value(&config).map_err(ApiError::internal)?)
    .execute(&mut *tx)
    .await?;
    match &credential {
        Some(Some(c)) => {
            let master =
                secrets::master_key(&state.config.data_root()).map_err(ApiError::internal)?;
            let plain = serde_json::to_vec(c).map_err(ApiError::internal)?;
            let sealed = secrets::seal(&master, CREDENTIAL_CONTEXT, &plain);
            sqlx::query(
                "INSERT INTO settings (key, value) VALUES ($1, $2)
                 ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
            )
            .bind(CREDENTIAL)
            .bind(json!({ "kind": c.kind(), "sealed": sealed }))
            .execute(&mut *tx)
            .await?;
        }
        Some(None) => {
            sqlx::query("DELETE FROM settings WHERE key = $1")
                .bind(CREDENTIAL)
                .execute(&mut *tx)
                .await?;
        }
        None => {}
    }
    audit::record(
        &mut *tx,
        Some(user.id),
        "git.remote.configure",
        None,
        json!({
            "url": config.url, "branch": config.branch, "push_on_release": config.push_on_release,
            "credential": match &credential { None => "kept", Some(None) => "removed", Some(Some(c)) => c.kind() },
        }),
    )
    .await?;
    tx.commit().await?;
    status(state).await
}

/// `DELETE /site/remote`: forgets the remote and its credential.
pub async fn remove(state: &AppState, user: &AuthUser) -> ApiResult<()> {
    require_admin(user)?;
    require_step_up(user)?;
    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM settings WHERE key = ANY($1)")
        .bind([SETTING, CREDENTIAL])
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "git.remote.remove",
        None,
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// The remote, whether a credential is set (never the credential), and the
/// latest runs.
pub async fn status(state: &AppState) -> ApiResult<Value> {
    let config = config(&state.pool).await?;
    let credential = settings::get(&state.pool, CREDENTIAL).await?;
    let runs: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id', id, 'kind', kind, 'status', status, 'branch', branch,
                  'commit_sha', commit_sha, 'change_request', change_request, 'detail', detail,
                  'created_at', created_at, 'finished_at', finished_at)
           FROM builder_remote_runs ORDER BY created_at DESC, id DESC LIMIT 20",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(json!({
        "remote": config,
        "credential": { "set": credential.is_some(), "kind": credential.as_ref().and_then(|c| c.get("kind").cloned()) },
        "runs": runs,
    }))
}

/// The configured remote with its credential sealed for the builder.
async fn spec(state: &AppState) -> ApiResult<(RemoteConfig, RemoteSpec)> {
    let config = config(&state.pool)
        .await?
        .ok_or_else(|| ApiError::conflict("no_remote", "No Git remote is configured."))?;
    let credential = match settings::get(&state.pool, CREDENTIAL).await? {
        None => None,
        Some(v) => {
            let sealed = v
                .get("sealed")
                .and_then(Value::as_str)
                .ok_or_else(|| ApiError::internal("the remote credential isn't sealed"))?;
            let master =
                secrets::master_key(&state.config.data_root()).map_err(ApiError::internal)?;
            let plain =
                secrets::open(&master, CREDENTIAL_CONTEXT, sealed).map_err(ApiError::internal)?;
            let c: Credential = serde_json::from_slice(&plain).map_err(ApiError::internal)?;
            let site = state.config.data_root().site();
            Some(seal_for_builder(&site, &c).map_err(|e| {
                ApiError::conflict(
                    "builder_not_ready",
                    format!("The builder hasn't set up the site repo's handoff key yet ({e}). Start the builder and try again."),
                )
            })?)
        }
    };
    let spec = RemoteSpec {
        url: config.url.clone(),
        branch: config.branch.clone(),
        credential,
    };
    Ok((config, spec))
}

async fn record_run(
    conn: &mut sqlx::PgConnection,
    kind: &str,
    config: &RemoteConfig,
    change_request: Option<&str>,
    requested_by: Option<Uuid>,
) -> sqlx::Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO builder_remote_runs (id, kind, url, branch, change_request, requested_by)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(kind)
    .bind(&config.url)
    .bind(&config.branch)
    .bind(change_request)
    .bind(requested_by)
    .execute(&mut *conn)
    .await?;
    Ok(id)
}

async fn enqueue(conn: &mut sqlx::PgConnection, name: &str, payload: Value) -> sqlx::Result<()> {
    let mut job = jobs::NewJob::new(
        name,
        serde_json::to_vec(&payload).expect("a JSON value serialises"),
    );
    job.max_attempts = 1;
    jobs::enqueue(&mut *conn, job).await?;
    Ok(())
}

/// Asks the builder to push `main`. Returns the run id.
pub async fn request_push(state: &AppState, user: Option<&AuthUser>) -> ApiResult<Uuid> {
    if let Some(u) = user {
        require_admin(u)?;
    }
    let (config, spec) = spec(state).await?;
    let actor = user.map(|u| u.id);
    let mut tx = state.pool.begin().await?;
    let run = record_run(&mut tx, "push", &config, None, actor).await?;
    enqueue(
        &mut tx,
        JOB_PUSH,
        json!({ "job": "push", "run": run, "remote": spec }),
    )
    .await?;
    audit::record(
        &mut *tx,
        actor,
        "git.remote.push",
        None,
        json!({ "run": run, "branch": config.branch }),
    )
    .await?;
    tx.commit().await?;
    Ok(run)
}

/// Asks the builder to pull. When the remote has commits `main` doesn't, the
/// builder opens the external change request `change_request` for them.
pub async fn request_pull(state: &AppState, user: &AuthUser) -> ApiResult<Value> {
    require_admin(user)?;
    let (config, spec) = spec(state).await?;
    let cr = crate::releases::change_requests::new_id();
    let mut tx = state.pool.begin().await?;
    let run = record_run(&mut tx, "pull", &config, None, Some(user.id)).await?;
    enqueue(
        &mut tx,
        JOB_PULL,
        json!({ "job": "pull", "run": run, "change_request": cr, "requested_by": user.id, "remote": spec }),
    )
    .await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "git.remote.pull",
        None,
        json!({ "run": run, "branch": config.branch }),
    )
    .await?;
    tx.commit().await?;
    Ok(json!({ "run": run }))
}

/// The last `main` the builder made or accepted (E09c-04), from the
/// database: writing to the site repo can't grant trust.
pub async fn trusted_main<'e>(db: impl sqlx::PgExecutor<'e>) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT sha FROM builder_trusted_main WHERE id")
        .fetch_optional(db)
        .await
}

/// Records `sha` as the trusted `main`, with an audit row (`actor` is the
/// admin who re-trusted it, or `None` for the builder).
pub async fn set_trusted_main(
    conn: &mut sqlx::PgConnection,
    sha: &str,
    actor: Option<Uuid>,
    reason: &str,
) -> sqlx::Result<()> {
    let previous = trusted_main(&mut *conn).await?;
    sqlx::query(
        "INSERT INTO builder_trusted_main (id, sha, reason, updated_by) VALUES (true, $1, $2, $3)
         ON CONFLICT (id) DO UPDATE
           SET sha = EXCLUDED.sha, reason = EXCLUDED.reason, updated_by = EXCLUDED.updated_by,
               updated_at = now()",
    )
    .bind(sha)
    .bind(reason)
    .bind(actor)
    .execute(&mut *conn)
    .await?;
    audit::record(
        &mut *conn,
        actor,
        "builder.trusted_main",
        None,
        json!({ "sha": sha, "previous": previous, "reason": reason }),
    )
    .await
}

/// `POST /site/trusted-main`: an admin with a fresh step-up accepts the site
/// repo's current `main` as trusted, when the builder refuses to work
/// because it can't tell which commits it made. Audited.
pub async fn retrust_main(state: &AppState, user: &AuthUser) -> ApiResult<Value> {
    require_admin(user)?;
    require_step_up(user)?;
    let site = state.config.data_root().site();
    let sha = git2::Repository::open(&site)
        .and_then(|r| {
            r.find_branch("main", git2::BranchType::Local)?
                .get()
                .peel_to_commit()
                .map(|c| c.id().to_string())
        })
        .map_err(|e| {
            ApiError::conflict(
                "no_site_repo",
                format!("The site repo can't be read: {}", e.message()),
            )
        })?;
    let mut tx = state.pool.begin().await?;
    set_trusted_main(&mut tx, &sha, Some(user.id), "re-trusted by an admin").await?;
    tx.commit().await?;
    Ok(json!({ "sha": sha }))
}

/// After a release goes live: push `main` when the remote asks for it. Never
/// fails the release; problems are logged and show in the runs.
pub async fn after_release(state: &AppState) {
    match config(&state.pool).await {
        Ok(Some(c)) if c.push_on_release => {
            if let Err(e) = request_push(state, None).await {
                tracing::warn!(error = %e.message, "queueing the push after the release failed");
            }
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e.message, "reading the Git remote failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(
            check_url("https://github.com/o/r.git", None),
            Ok(UrlKind::Https)
        );
        assert_eq!(
            check_url("ssh://git@github.com/o/r.git", None),
            Ok(UrlKind::Ssh)
        );
        assert_eq!(check_url("git@github.com:o/r.git", None), Ok(UrlKind::Ssh));
        for bad in [
            "https://user:pw@github.com/o/r.git",
            "https://token@github.com/o/r.git",
            "http://github.com/o/r.git",
            "git://github.com/o/r.git",
            "ext::sh -c touch% /tmp/x",
            "-uhttps://x",
            "https://",
            "github.com/o/r",
            "",
        ] {
            assert!(check_url(bad, None).is_err(), "{bad}");
        }
        // Local paths: only under the allowed root.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("remotes");
        std::fs::create_dir_all(root.join("site.git")).unwrap();
        let inside = root.join("site.git");
        assert!(
            check_url(inside.to_str().unwrap(), None).is_err(),
            "off by default"
        );
        assert!(matches!(
            check_url(inside.to_str().unwrap(), Some(&root)),
            Ok(UrlKind::Local(_))
        ));
        assert!(matches!(
            check_url(&format!("file://{}", inside.display()), Some(&root)),
            Ok(UrlKind::Local(_))
        ));
        let escape = format!("{}/../..", inside.display());
        assert!(
            check_url(&escape, Some(&root)).is_err(),
            "no escaping the root"
        );
        assert!(check_url(root.to_str().unwrap(), Some(&root)).is_err());
    }

    #[test]
    fn branches() {
        for ok in ["main", "release/site", "v1.2"] {
            assert!(check_branch(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "-f",
            "a..b",
            "x.lock",
            "/x",
            "a//b",
            "a b",
            "refs/heads/x;y",
            ".x",
        ] {
            assert!(check_branch(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn credentials_never_print_and_round_trip_the_handoff() {
        let c = Credential::Token {
            username: "x-access-token".into(),
            token: "tok_supersecret".into(),
        };
        assert!(!format!("{c:?}").contains("supersecret"));
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".git")).unwrap();
        let sealed = seal_for_builder(tmp.path(), &c).unwrap();
        assert!(!sealed.contains("supersecret"));
        let spec = RemoteSpec {
            url: "https://x.example/r.git".into(),
            branch: "main".into(),
            credential: Some(sealed.clone()),
        };
        assert!(!format!("{spec:?}").contains(&sealed));
        assert_eq!(open_handoff(tmp.path(), &sealed).unwrap(), c);
        // Another site's handoff key can't open it.
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(other.path().join(".git")).unwrap();
        assert!(open_handoff(other.path(), &sealed).is_err());
    }
}
