//! Pushing `main` to the site's Git remote and fetching from it (E09c-03).
//!
//! `cms` keeps the remote's configuration and credential; a job brings the URL,
//! the branch and the credential sealed with the handoff key
//! ([`cms_core::remote`]). The builder opens it only to answer libgit2's
//! credential callback; it is never logged or written anywhere.
//!
//! - **Push** sends `main` to `refs/heads/<branch>` without force: if the remote
//!   has commits the site doesn't, the push is refused (pull first).
//! - **Fetch** brings the remote branch into `refs/wordrust/remote/<branch>`,
//!   never into `main` or a remote-tracking ref anything else reads.
//!
//! Transports: this build of libgit2 has the local transport only (no HTTPS
//! or SSH yet: enabling them needs a TLS/SSH backend, an owner decision
//! recorded on E09c-03). Local remotes need [`cms_core::remote::LOCAL_REMOTES_ENV`].

use std::cell::{Cell, RefCell};
use std::path::Path;

use anyhow::Context;
use cms_core::remote::{self, Credential, RemoteSpec, UrlKind};
use git2::{Cred, CredentialType, FetchOptions, PushOptions, RemoteCallbacks};

use crate::worktree::SiteRepo;

/// Where a fetched remote branch lands.
pub fn fetched_ref(branch: &str) -> String {
    format!("refs/wordrust/remote/{branch}")
}

/// The URL libgit2 gets, after the same checks `cms` made when it was saved.
fn resolve(spec: &RemoteSpec) -> anyhow::Result<String> {
    remote::check_branch(&spec.branch).map_err(anyhow::Error::msg)?;
    match remote::check_url(&spec.url, remote::local_root_from_env().as_deref())
        .map_err(anyhow::Error::msg)?
    {
        UrlKind::Local(path) => Ok(path.display().to_string()),
        UrlKind::Https | UrlKind::Ssh => Ok(spec.url.trim().to_string()),
    }
}

fn credential(site: &Path, spec: &RemoteSpec) -> anyhow::Result<Option<Credential>> {
    spec.credential
        .as_deref()
        .map(|sealed| remote::open_handoff(site, sealed).map_err(anyhow::Error::msg))
        .transpose()
}

/// Callbacks answering one credential request from `credential` (a second
/// request means it was refused: stop instead of looping).
fn callbacks<'a>(credential: Option<&'a Credential>, asked: &'a Cell<u32>) -> RemoteCallbacks<'a> {
    let mut cb = RemoteCallbacks::new();
    cb.credentials(move |_url, username_from_url, allowed| {
        asked.set(asked.get() + 1);
        if asked.get() > 1 {
            return Err(git2::Error::from_str("the remote refused the credential"));
        }
        match credential {
            Some(Credential::Token { username, token })
                if allowed.contains(CredentialType::USER_PASS_PLAINTEXT) =>
            {
                Cred::userpass_plaintext(username, token)
            }
            Some(Credential::SshKey {
                username,
                private_key,
                passphrase,
            }) if allowed.contains(CredentialType::SSH_KEY) => Cred::ssh_key_from_memory(
                username_from_url.unwrap_or(username),
                None,
                private_key,
                passphrase.as_deref(),
            ),
            Some(_) => Err(git2::Error::from_str(
                "the remote wants a different kind of credential than the one stored",
            )),
            None => Err(git2::Error::from_str(
                "the remote needs a credential; add a token or deploy key",
            )),
        }
    });
    cb
}

/// libgit2's errors, in words an admin can act on.
fn explain(e: git2::Error) -> anyhow::Error {
    let msg = e.message().to_string();
    // SSH without libssh2 (unsupported protocol), HTTPS without a TLS backend.
    if msg.contains("unsupported URL protocol") || msg.contains("no TLS stream available") {
        anyhow::anyhow!(
            "this build of wordrust has no HTTPS or SSH Git transport yet, only local remotes (E09c-03)"
        )
    } else {
        anyhow::anyhow!("{msg}")
    }
}

/// Pushes `main` to the remote branch. Returns the commit pushed.
pub fn push(site: &SiteRepo, spec: &RemoteSpec) -> anyhow::Result<String> {
    let url = resolve(spec)?;
    let cred = credential(site.path(), spec)?;
    let head = site.main_head()?;
    let repo = site.repo();
    let mut remote = repo.remote_anonymous(&url).map_err(explain)?;
    let asked = Cell::new(0);
    let rejected = RefCell::new(None::<String>);
    let mut cb = callbacks(cred.as_ref(), &asked);
    cb.push_update_reference(|refname, status| {
        if let Some(status) = status {
            *rejected.borrow_mut() = Some(format!("{refname}: {status}"));
        }
        Ok(())
    });
    let mut opts = PushOptions::new();
    opts.remote_callbacks(cb);
    let refspec = format!("refs/heads/main:refs/heads/{}", spec.branch);
    remote
        .push(&[refspec.as_str()], Some(&mut opts))
        .map_err(|e| {
            if e.code() == git2::ErrorCode::NotFastForward || e.message().contains("fast-forward") {
                anyhow::anyhow!(
                    "the remote's {} has commits the site doesn't have; pull them first",
                    spec.branch
                )
            } else {
                explain(e)
            }
        })?;
    drop(opts);
    if let Some(why) = rejected.into_inner() {
        anyhow::bail!("the remote refused the push ({why}); pull its commits first");
    }
    Ok(head)
}

/// Fetches the remote branch into [`fetched_ref`]. Returns the fetched commit.
pub fn fetch(site: &SiteRepo, spec: &RemoteSpec) -> anyhow::Result<String> {
    let url = resolve(spec)?;
    let cred = credential(site.path(), spec)?;
    let repo = site.repo();
    let mut remote = repo.remote_anonymous(&url).map_err(explain)?;
    let asked = Cell::new(0);
    let mut opts = FetchOptions::new();
    opts.remote_callbacks(callbacks(cred.as_ref(), &asked));
    opts.download_tags(git2::AutotagOption::None);
    let target = fetched_ref(&spec.branch);
    // A branch deleted on the remote mustn't leave an old fetch looking new.
    if let Ok(mut old) = repo.find_reference(&target) {
        old.delete()?;
    }
    let refspec = format!("+refs/heads/{}:{target}", spec.branch);
    remote
        .fetch(&[refspec.as_str()], Some(&mut opts), Some("builder: fetch"))
        .map_err(explain)?;
    let fetched = repo
        .find_reference(&target)
        .with_context(|| format!("the remote has no branch {}", spec.branch))?
        .peel_to_commit()?;
    Ok(fetched.id().to_string())
}
