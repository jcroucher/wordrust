//! The crate mirror (E11-09): the only crates sandbox jobs can build with.
//!
//! A Cargo *local registry* under `data/cache/crates/`, mounted read-only into
//! the sandbox, where `crates-io` is replaced by it and jobs stay offline. The
//! builder fills it ([`sync`]) from upstream (crates.io by default), holding
//! every version to three rules:
//!
//! - **Allow-list.** Only crates named on the allow-list: the SDK's own
//!   dependency closure ([`DEFAULT_ALLOWED`]) plus crates a human approved
//!   (`crate_allowlist`, E12-14).
//! - **Cooldown.** Only versions published at least 7 days ago. A version
//!   without a known publish time is held back.
//! - **No advisories, no yanks.** A version with a RustSec advisory (from
//!   OSV) or yanked upstream is left out. Informational advisories
//!   (unmaintained, unsound notices) are recorded but don't block.
//!
//! Every `.crate` is checked against the index's SHA-256 before it's kept,
//! and Cargo checks it again when it unpacks it. `mirror.json` records every
//! upstream version and why it is or isn't available; the checks gate's
//! `crates` step reads it with the change request's `Cargo.lock`
//! ([`check_lockfile`]), so a missing crate fails with a reason rather than a
//! resolver error. Nothing here runs crate code: indexes and archives are data.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::checks::Diagnostic;

/// How long a version must have been published before the mirror serves it.
pub const COOLDOWN: Duration = Duration::from_secs(7 * 24 * 3600);

/// The SDK's dependency closure (every registry crate in `examples/Cargo.lock`,
/// which a test keeps in step): what any site module can build with.
pub const DEFAULT_ALLOWED: &[&str] = &[
    "anyhow",
    "bitflags",
    "equivalent",
    "foldhash",
    "hashbrown",
    "heck",
    "id-arena",
    "indexmap",
    "itoa",
    "leb128fmt",
    "log",
    "macro-string",
    "memchr",
    "minicbor",
    "minicbor-serde",
    "prettyplease",
    "proc-macro2",
    "quote",
    "semver",
    "serde",
    "serde_core",
    "serde_derive",
    "serde_json",
    "syn",
    "unicode-ident",
    "wasm-encoder",
    "wasm-metadata",
    "wasmparser",
    "wit-bindgen",
    "wit-bindgen-core",
    "wit-bindgen-rust",
    "wit-bindgen-rust-macro",
    "wit-component",
    "wit-parser",
    "zmij",
];

/// The `source` of crates.io packages in a `Cargo.lock`.
pub const CRATES_IO_SOURCE: &str = "registry+https://github.com/rust-lang/crates.io-index";

/// Compatible lines (`1.x`, `0.4.x`, …) kept per crate, newest first.
pub const KEPT_LINES: usize = 5;

/// The newest version of each of the newest `lines` compatible lines
/// (semver caret: same major, or same minor under 1.0, or same patch under
/// 0.1). Pre-releases aren't anyone's newest.
pub fn newest_per_line<'a>(versions: &[&'a str], lines: usize) -> Vec<&'a str> {
    let parse = |v: &str| -> Option<(u64, u64, u64)> {
        if v.contains('-') {
            return None;
        }
        let core = v.split('+').next()?;
        let mut it = core.split('.').map(|n| n.parse::<u64>().ok());
        Some((it.next()??, it.next()??, it.next()??))
    };
    type Semver = (u64, u64, u64);
    let mut best: BTreeMap<Semver, (Semver, &'a str)> = BTreeMap::new();
    for v in versions {
        let Some(n) = parse(v) else { continue };
        let line = match n {
            (0, 0, p) => (0, 0, p),
            (0, m, _) => (0, m, 0),
            (major, _, _) => (major, 0, 0),
        };
        match best.get(&line) {
            Some((have, _)) if *have >= n => {}
            _ => {
                best.insert(line, (n, v));
            }
        }
    }
    best.values().rev().take(lines).map(|(_, v)| *v).collect()
}

/// `major.minor.patch` of a release version (`None` for a pre-release).
fn release_parts(v: &str) -> Option<(u64, u64, u64)> {
    if v.contains('-') {
        return None;
    }
    let mut it = v
        .split('+')
        .next()?
        .split('.')
        .map(|n| n.parse::<u64>().ok());
    Some((it.next()??, it.next()??, it.next()??))
}

/// The newest release among `versions`.
pub fn newest<'a>(versions: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    versions
        .into_iter()
        .filter_map(|v| release_parts(v).map(|p| (p, v)))
        .max()
        .map(|(_, v)| v)
}

/// Whether `version` satisfies the requirement `req` as Cargo reads a bare
/// requirement (caret: `1.2` is `>=1.2.0, <2.0.0`; `0.4` is `>=0.4.0,
/// <0.5.0`) or an exact one (`=1.2.3`). Pre-releases only match exactly.
pub fn satisfies(req: &str, version: &str) -> bool {
    let parse = |v: &str| -> Option<Vec<u64>> {
        v.split('+')
            .next()?
            .split('.')
            .map(|n| n.parse::<u64>().ok())
            .collect()
    };
    let req = req.trim().trim_start_matches('^');
    if let Some(exact) = req.strip_prefix('=') {
        return exact.trim() == version;
    }
    if version.contains('-') {
        return false;
    }
    let (Some(r), Some(v)) = (parse(req), parse(version)) else {
        return false;
    };
    if r.is_empty() || r.len() > 3 || v.len() != 3 {
        return false;
    }
    let r3 = [r[0], *r.get(1).unwrap_or(&0), *r.get(2).unwrap_or(&0)];
    if v < r3.to_vec() {
        return false;
    }
    // The first non-zero part the requirement names must stay the same.
    match (r3[0], r.get(1).copied(), r.get(2).copied()) {
        (0, Some(0), Some(_)) => v[0] == 0 && v[1] == 0 && v[2] == r3[2],
        (0, Some(0), None) => v[0] == 0 && v[1] == 0,
        (0, Some(m), _) => v[0] == 0 && v[1] == m,
        (0, None, _) => v[0] == 0,
        (major, _, _) => v[0] == major,
    }
}

/// The mirror's state file, next to `index/`.
const STATE_FILE: &str = "mirror.json";

#[derive(Debug, Clone)]
pub struct Upstream {
    /// Sparse index base, e.g. `https://index.crates.io/`.
    pub index_url: String,
    /// Download URL with `{crate}` and `{version}`, e.g.
    /// `https://static.crates.io/crates/{crate}/{crate}-{version}.crate`.
    pub download_url: String,
    /// crates.io API base for publish times when the index has none
    /// (`https://crates.io/api/v1`).
    pub api_url: Option<String>,
    /// OSV API base for advisories (`https://api.osv.dev`). `None` checks none.
    pub osv_url: Option<String>,
}

impl Default for Upstream {
    fn default() -> Self {
        Self {
            index_url: "https://index.crates.io/".into(),
            download_url: "https://static.crates.io/crates/{crate}/{crate}-{version}.crate".into(),
            api_url: Some("https://crates.io/api/v1".into()),
            osv_url: Some("https://api.osv.dev".into()),
        }
    }
}

/// Where the mirror is and what it syncs from.
#[derive(Debug, Clone)]
pub struct MirrorConfig {
    /// The local registry, as the builder sees it (`data/cache/crates`).
    pub dir: PathBuf,
    pub upstream: Upstream,
}

/// Whether a version is in the mirror, and if not, why not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Availability {
    Available,
    /// Published less than the cooldown ago; available from `until`.
    Cooling {
        until: DateTime<Utc>,
    },
    /// No publish time upstream, so it's held back.
    Unknown,
    Yanked,
    Advisory {
        ids: Vec<String>,
    },
    /// The archive didn't match the index checksum.
    ChecksumMismatch,
    /// New since the last sync that could reach the advisory database.
    Unchecked,
    /// Allowed, but neither the newest of its compatible line nor locked by
    /// the site, so not downloaded.
    NotKept,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionState {
    #[serde(flatten)]
    pub availability: Availability,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published: Option<DateTime<Utc>>,
    /// Informational advisories (unmaintained, unsound, notice): shown, not blocking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
}

/// `mirror.json`: what the last sync saw, per crate and version.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MirrorState {
    pub synced_at: Option<DateTime<Utc>>,
    /// The allow-list the sync used.
    pub allowed: BTreeSet<String>,
    pub crates: BTreeMap<String, BTreeMap<String, VersionState>>,
}

impl MirrorState {
    pub fn load(dir: &Path) -> anyhow::Result<Option<Self>> {
        let path = dir.join(STATE_FILE);
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Some(
                serde_json::from_slice(&bytes)
                    .with_context(|| format!("reading {}", path.display()))?,
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn version(&self, name: &str, version: &str) -> Option<&VersionState> {
        self.crates.get(&name.to_lowercase())?.get(version)
    }
}

/// The allow-list: [`DEFAULT_ALLOWED`] plus approved crates.
pub async fn allow_list(pool: &sqlx::PgPool) -> anyhow::Result<BTreeSet<String>> {
    let approved: Vec<String> = sqlx::query_scalar("SELECT name FROM crate_allowlist")
        .fetch_all(pool)
        .await?;
    Ok(DEFAULT_ALLOWED
        .iter()
        .map(|s| s.to_string())
        .chain(approved.into_iter().map(|n| n.to_lowercase()))
        .collect())
}

/// A crate name Cargo would accept, which is also safe as a path component.
pub fn valid_crate_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A version string safe as part of a file name (semver characters only).
fn valid_version(v: &str) -> bool {
    (1..=64).contains(&v.len())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// The index path of a crate (the layout of crates.io's index, shared by the
/// sparse protocol and local registries): `1/a`, `2/ab`, `3/a/abc`, `ab/cd/abcd…`.
pub fn index_path(name: &str) -> String {
    let n = name.to_lowercase();
    match n.len() {
        1 => format!("1/{n}"),
        2 => format!("2/{n}"),
        3 => format!("3/{}/{n}", &n[..1]),
        _ => format!("{}/{}/{n}", &n[..2], &n[2..4]),
    }
}

/// One upstream version during a sync: its index entry and line, version,
/// what the rules say before advisories, and its publish time.
type Upstreamed = (Value, String, String, Availability, Option<DateTime<Utc>>);

/// What one sync did.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncReport {
    pub crates: usize,
    pub available: usize,
    pub held_back: usize,
    pub downloaded: usize,
    /// Allow-listed crates the sync couldn't read upstream.
    pub errors: Vec<String>,
}

struct Client {
    http: reqwest::Client,
    upstream: Upstream,
}

impl Client {
    async fn get(&self, url: &str) -> anyhow::Result<Option<Vec<u8>>> {
        let res = self
            .http
            .get(url)
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        if res.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        anyhow::ensure!(res.status().is_success(), "GET {url}: {}", res.status());
        Ok(Some(res.bytes().await?.to_vec()))
    }

    async fn post_json(&self, url: &str, body: &Value) -> anyhow::Result<Value> {
        let res = self
            .http
            .post(url)
            .header("content-type", "application/json")
            .body(serde_json::to_vec(body)?)
            .send()
            .await
            .with_context(|| format!("POST {url}"))?;
        anyhow::ensure!(res.status().is_success(), "POST {url}: {}", res.status());
        Ok(serde_json::from_slice(&res.bytes().await?)?)
    }

    /// Publish times from the crates.io API, by version.
    async fn published(&self, name: &str) -> anyhow::Result<BTreeMap<String, DateTime<Utc>>> {
        let Some(api) = &self.upstream.api_url else {
            return Ok(BTreeMap::new());
        };
        let url = format!("{}/crates/{name}/versions", api.trim_end_matches('/'));
        let Some(bytes) = self.get(&url).await? else {
            return Ok(BTreeMap::new());
        };
        let v: Value = serde_json::from_slice(&bytes)?;
        Ok(v["versions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|ver| {
                let num = ver["num"].as_str()?.to_string();
                let at = ver["created_at"].as_str()?.parse().ok()?;
                Some((num, at))
            })
            .collect())
    }

    /// Blocking and informational advisory ids per `(name, version)`.
    async fn advisories(
        &self,
        versions: &[(String, String)],
    ) -> anyhow::Result<BTreeMap<(String, String), (Vec<String>, Vec<String>)>> {
        let mut out = BTreeMap::new();
        let Some(osv) = &self.upstream.osv_url else {
            return Ok(out);
        };
        let osv = osv.trim_end_matches('/');
        let mut informational: BTreeMap<String, bool> = BTreeMap::new();
        for chunk in versions.chunks(500) {
            let queries: Vec<Value> = chunk
                .iter()
                .map(|(name, version)| {
                    serde_json::json!({
                        "package": { "name": name, "ecosystem": "crates.io" },
                        "version": version,
                    })
                })
                .collect();
            let res = self
                .post_json(
                    &format!("{osv}/v1/querybatch"),
                    &serde_json::json!({ "queries": queries }),
                )
                .await?;
            let results = res["results"].as_array().cloned().unwrap_or_default();
            for (key, result) in chunk.iter().zip(results) {
                let ids: Vec<String> = result["vulns"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v["id"].as_str().map(str::to_string))
                    .collect();
                if ids.is_empty() {
                    continue;
                }
                let (mut blocking, mut notices) = (Vec::new(), Vec::new());
                for id in ids {
                    let info = match informational.get(&id) {
                        Some(i) => *i,
                        None => {
                            let i = self.informational(osv, &id).await?;
                            informational.insert(id.clone(), i);
                            i
                        }
                    };
                    if info {
                        notices.push(id);
                    } else {
                        blocking.push(id);
                    }
                }
                out.insert(key.clone(), (blocking, notices));
            }
        }
        Ok(out)
    }

    /// Whether an advisory is informational (RustSec's `informational` field:
    /// unmaintained, unsound, notice). An unreadable one counts as blocking.
    async fn informational(&self, osv: &str, id: &str) -> anyhow::Result<bool> {
        let Some(bytes) = self.get(&format!("{osv}/v1/vulns/{id}")).await? else {
            return Ok(false);
        };
        let v: Value = serde_json::from_slice(&bytes)?;
        let kind = v["database_specific"]["informational"]
            .as_str()
            .or_else(|| {
                v["affected"]
                    .as_array()?
                    .iter()
                    .find_map(|a| a["database_specific"]["informational"].as_str())
            });
        Ok(kind.is_some())
    }
}

/// Brings the mirror at `dir` up to date with `upstream` for the crates on
/// `allowed`, as of `now`. Of the versions the rules allow it keeps the newest
/// of each of the [`KEPT_LINES`] latest compatible lines (what any caret
/// requirement resolves to) and the `pinned` `(name, version)`s (the site's
/// `Cargo.lock`), so a sync downloads a handful of archives per crate, not its
/// history. Writes only under `dir`; each index file and
/// `mirror.json` is replaced atomically, and archives are added before the
/// index lines that name them, so a sandbox job reading the mirror mid-sync
/// sees either the old or the new state of each crate.
pub async fn sync(
    dir: &Path,
    upstream: &Upstream,
    allowed: &BTreeSet<String>,
    pinned: &BTreeSet<(String, String)>,
    now: DateTime<Utc>,
) -> anyhow::Result<SyncReport> {
    let client = Client {
        http: reqwest::Client::builder()
            .user_agent(concat!(
                "wordrust-builder/",
                env!("CARGO_PKG_VERSION"),
                " (crate mirror)"
            ))
            .timeout(Duration::from_secs(60))
            .build()?,
        upstream: upstream.clone(),
    };
    std::fs::create_dir_all(dir.join("index"))?;
    let cooldown = chrono::Duration::from_std(COOLDOWN)?;
    let mut state = MirrorState::load(dir)?.unwrap_or_default();
    let mut report = SyncReport::default();

    // Index lines per crate, with publish times.
    let mut fetched: BTreeMap<String, Vec<(Value, String)>> = BTreeMap::new();
    for name in allowed {
        if !valid_crate_name(name) {
            report.errors.push(format!("{name}: not a crate name"));
            continue;
        }
        let url = format!(
            "{}/{}",
            upstream.index_url.trim_end_matches('/'),
            index_path(name)
        );
        let lines = match client.get(&url).await {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                report
                    .errors
                    .push(format!("{name}: not in the upstream index"));
                continue;
            }
            Err(e) => {
                report.errors.push(format!("{name}: {e:#}"));
                continue;
            }
        };
        let mut entries = Vec::new();
        for line in String::from_utf8_lossy(&lines).lines() {
            let Ok(entry) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if entry["name"].as_str().map(str::to_lowercase).as_deref() != Some(name.as_str()) {
                continue;
            }
            entries.push((entry, line.to_string()));
        }
        // The index's own `pubtime`, else the API.
        let needs_api = entries.iter().any(|(e, _)| e["pubtime"].as_str().is_none());
        let api = if needs_api {
            client.published(name).await.unwrap_or_else(|e| {
                report.errors.push(format!("{name}: publish times: {e:#}"));
                BTreeMap::new()
            })
        } else {
            BTreeMap::new()
        };
        for (entry, _) in &mut entries {
            if entry["pubtime"].as_str().is_none()
                && let Some(at) = entry["vers"].as_str().and_then(|v| api.get(v))
            {
                // crates.io's own format; cargo reads `pubtime` too.
                entry["pubtime"] =
                    Value::String(at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
            }
        }
        fetched.insert(name.clone(), entries);
    }

    // What upstream offers that the rules allow, before advisories; then the
    // versions worth keeping: the newest of each compatible line, plus what
    // the site's lockfile pins.
    let mut statuses: BTreeMap<String, Vec<Upstreamed>> = BTreeMap::new();
    let mut kept: BTreeSet<(String, String)> = BTreeSet::new();
    for (name, entries) in &fetched {
        let mut rows = Vec::new();
        for (entry, line) in entries {
            let Some(version) = entry["vers"].as_str().filter(|v| valid_version(v)) else {
                continue;
            };
            let published: Option<DateTime<Utc>> =
                entry["pubtime"].as_str().and_then(|t| t.parse().ok());
            let availability = if entry["yanked"].as_bool() == Some(true) {
                Availability::Yanked
            } else {
                match published {
                    None => Availability::Unknown,
                    Some(at) if at + cooldown > now => Availability::Cooling {
                        until: at + cooldown,
                    },
                    Some(_) => Availability::Available,
                }
            };
            rows.push((
                entry.clone(),
                line.clone(),
                version.to_string(),
                availability,
                published,
            ));
        }
        let eligible: Vec<&str> = rows
            .iter()
            .filter(|r| r.3 == Availability::Available)
            .map(|r| r.2.as_str())
            .collect();
        for v in newest_per_line(&eligible, KEPT_LINES) {
            kept.insert((name.clone(), v.to_string()));
        }
        for r in &rows {
            if r.3 == Availability::Available && pinned.contains(&(name.clone(), r.2.clone())) {
                kept.insert((name.clone(), r.2.clone()));
            }
        }
        statuses.insert(name.clone(), rows);
    }
    let candidates: Vec<(String, String)> = kept.iter().cloned().collect();
    let advisories = match client.advisories(&candidates).await {
        Ok(a) => Some(a),
        Err(e) => {
            // Versions already checked stay as they were; new ones wait.
            report.errors.push(format!("advisories: {e:#}"));
            None
        }
    };

    for (name, rows) in statuses {
        let mut versions = BTreeMap::new();
        let mut kept_lines = Vec::new();
        for (entry, line, version, eligible, published) in rows {
            let previous = state.version(&name, &version);
            let mut notices = Vec::new();
            let mut availability = if eligible != Availability::Available {
                eligible
            } else if !kept.contains(&(name.clone(), version.clone())) {
                Availability::NotKept
            } else {
                let (blocking, found) = match &advisories {
                    Some(a) => a
                        .get(&(name.clone(), version.clone()))
                        .cloned()
                        .unwrap_or_default(),
                    None => (
                        Vec::new(),
                        previous.map(|p| p.notices.clone()).unwrap_or_default(),
                    ),
                };
                notices = found;
                let checked = advisories.is_some()
                    || previous.is_some_and(|p| p.availability == Availability::Available);
                if !checked {
                    Availability::Unchecked
                } else if !blocking.is_empty() {
                    Availability::Advisory { ids: blocking }
                } else {
                    Availability::Available
                }
            };
            if availability == Availability::Available {
                match fetch_archive(&client, dir, &name, &version, &entry).await {
                    Ok(downloaded) => report.downloaded += usize::from(downloaded),
                    Err(e) => {
                        tracing::warn!(name, version, error = %format!("{e:#}"), "crate archive refused");
                        availability = if e.downcast_ref::<ChecksumMismatch>().is_some() {
                            Availability::ChecksumMismatch
                        } else {
                            report.errors.push(format!("{name} {version}: {e:#}"));
                            // Couldn't fetch now: keep what the mirror had.
                            match previous {
                                Some(p) if p.availability == Availability::Available => {
                                    Availability::Available
                                }
                                _ => Availability::Unknown,
                            }
                        };
                    }
                }
            }
            if availability == Availability::Available {
                report.available += 1;
                kept_lines.push(line);
            } else if availability != Availability::NotKept {
                report.held_back += 1;
            }
            versions.insert(
                version,
                VersionState {
                    availability,
                    published,
                    notices,
                },
            );
        }
        write_atomic(
            &dir.join("index").join(index_path(&name)),
            kept_lines.join("\n").as_bytes(),
        )?;
        state.crates.insert(name.clone(), versions);
        report.crates += 1;
    }
    // Crates taken off the allow-list leave the index (their archives stay
    // until the directory is cleared; nothing can resolve them).
    let dropped: Vec<String> = state
        .crates
        .keys()
        .filter(|n| !allowed.contains(*n))
        .cloned()
        .collect();
    for name in dropped {
        let _ = std::fs::remove_file(dir.join("index").join(index_path(&name)));
        state.crates.remove(&name);
    }
    state.allowed = allowed.clone();
    state.synced_at = Some(now);
    write_atomic(&dir.join(STATE_FILE), &serde_json::to_vec_pretty(&state)?)?;
    Ok(report)
}

#[derive(Debug, thiserror::Error)]
#[error("{0}: the archive doesn't match the index checksum")]
struct ChecksumMismatch(String);

/// Downloads `<name>-<version>.crate` into the mirror unless it's there
/// already, checked against the index entry's `cksum`. Returns whether it
/// downloaded.
async fn fetch_archive(
    client: &Client,
    dir: &Path,
    name: &str,
    version: &str,
    entry: &Value,
) -> anyhow::Result<bool> {
    let cksum = entry["cksum"]
        .as_str()
        .filter(|c| c.len() == 64 && c.chars().all(|ch| ch.is_ascii_hexdigit()))
        .ok_or_else(|| anyhow::anyhow!("{name} {version}: no checksum in the index"))?;
    let path = dir.join(format!("{name}-{version}.crate"));
    if std::fs::read(&path).is_ok_and(|b| hex::encode(Sha256::digest(&b)) == cksum) {
        return Ok(false);
    }
    let url = client
        .upstream
        .download_url
        .replace("{crate}", name)
        .replace("{version}", version);
    let bytes = client
        .get(&url)
        .await?
        .ok_or_else(|| anyhow::anyhow!("{url}: not found"))?;
    if hex::encode(Sha256::digest(&bytes)) != cksum {
        return Err(ChecksumMismatch(format!("{name} {version}")).into());
    }
    write_atomic(&path, &bytes)?;
    Ok(true)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.{}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        uuid::Uuid::now_v7().simple()
    ));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// The Cargo configuration that makes a build use only the mirror at
/// `mirror` (as the job sees it).
pub fn cargo_config(mirror: &Path) -> String {
    format!(
        "# Written by the sandbox before every job (E11-09). Crates come only\n\
         # from the allow-listed mirror.\n\
         [source.crates-io]\n\
         replace-with = \"wordrust-mirror\"\n\n\
         [source.wordrust-mirror]\n\
         local-registry = \"{}\"\n\n\
         [net]\n\
         offline = true\n",
        mirror.display()
    )
}

/// The gate's `crates` step: every crates.io package in the change request's
/// `Cargo.lock` must be allow-listed and available in the mirror. Other
/// registries and git dependencies are refused; path dependencies are the
/// site's own crates.
pub fn check_lockfile(
    lock: &str,
    state: &MirrorState,
    allowed: &BTreeSet<String>,
) -> anyhow::Result<Vec<Diagnostic>> {
    #[derive(Deserialize)]
    struct Lock {
        #[serde(default)]
        package: Vec<Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        name: String,
        version: String,
        source: Option<String>,
    }
    let lock: Lock = toml::from_str(lock).context("Cargo.lock doesn't parse")?;
    let mut out = Vec::new();
    let error = |message: String| Diagnostic {
        level: "error".into(),
        message,
        file: Some("Cargo.lock".into()),
        ..Diagnostic::default()
    };
    for p in lock.package {
        let Some(source) = &p.source else {
            continue;
        };
        let (name, version) = (p.name.to_lowercase(), p.version.as_str());
        if source != CRATES_IO_SOURCE {
            out.push(error(format!(
                "{name} {version} comes from {source}; crates come only from crates.io, through the mirror"
            )));
            continue;
        }
        if !allowed.contains(&name) {
            out.push(error(format!(
                "{name} isn't on the crate allow-list; propose it with deps.add, which needs an owner's approval"
            )));
            continue;
        }
        let why = match state.version(&name, version).map(|v| &v.availability) {
            Some(Availability::Available) => {
                if let Some(v) = state.version(&name, version)
                    && !v.notices.is_empty()
                {
                    out.push(Diagnostic {
                        level: "warning".into(),
                        message: format!(
                            "{name} {version}: advisory notice {}",
                            v.notices.join(", ")
                        ),
                        file: Some("Cargo.lock".into()),
                        ..Diagnostic::default()
                    });
                }
                continue;
            }
            Some(Availability::Cooling { until }) => format!(
                "was published less than 7 days ago; the mirror serves it from {}",
                until.format("%Y-%m-%d %H:%M UTC")
            ),
            Some(Availability::Advisory { ids }) => {
                format!("has a security advisory ({})", ids.join(", "))
            }
            Some(Availability::Yanked) => "was yanked upstream".into(),
            Some(Availability::Unknown) => "has no known publish time, so it's held back".into(),
            Some(Availability::ChecksumMismatch) => {
                "didn't match its checksum upstream, so it was refused".into()
            }
            Some(Availability::NotKept) => "isn't kept in the mirror (only the newest version of each compatible line and the versions main's Cargo.lock pins are); update Cargo.lock to the newest compatible version".into(),
            Some(Availability::Unchecked) => {
                "hasn't been checked for advisories yet (the last sync couldn't reach them)".into()
            }
            None => "isn't in the mirror".into(),
        };
        out.push(error(format!("{name} {version} {why}")));
    }
    Ok(out)
}

/// The crates.io `(name, version)`s a `Cargo.lock` pins.
/// The versions `lock` pins that are allow-listed but that the mirror never
/// fetched (not seen, or [`Availability::NotKept`] because nothing locked
/// them then). A sync with them pinned decides each by the usual rules.
pub fn unfetched_locks(
    lock: &str,
    state: Option<&MirrorState>,
    allowed: &BTreeSet<String>,
) -> BTreeSet<(String, String)> {
    locked_versions(lock)
        .into_iter()
        .filter(|(name, _)| allowed.contains(name))
        .filter(|(name, version)| {
            state
                .and_then(|s| s.version(name, version))
                .is_none_or(|v| v.availability == Availability::NotKept)
        })
        .collect()
}

pub fn locked_versions(lock: &str) -> BTreeSet<(String, String)> {
    let Ok(lock) = toml::from_str::<toml::Table>(lock) else {
        return BTreeSet::new();
    };
    lock.get("package")
        .and_then(|p| p.as_array())
        .into_iter()
        .flatten()
        .filter(|p| p.get("source").and_then(|s| s.as_str()) == Some(CRATES_IO_SOURCE))
        .filter_map(|p| {
            Some((
                p.get("name")?.as_str()?.to_lowercase(),
                p.get("version")?.as_str()?.to_string(),
            ))
        })
        .collect()
}

/// Where the mirror lives in the data root.
pub fn default_dir(data_root: &Path) -> PathBuf {
    data_root.join("cache/crates")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_paths_follow_the_crates_io_layout() {
        assert_eq!(index_path("a"), "1/a");
        assert_eq!(index_path("ab"), "2/ab");
        assert_eq!(index_path("abc"), "3/a/abc");
        assert_eq!(index_path("Serde"), "se/rd/serde");
    }

    #[test]
    fn the_newest_of_each_compatible_line() {
        let v = [
            "0.0.1",
            "0.0.2",
            "0.1.0",
            "0.1.9",
            "0.2.3",
            "1.0.0",
            "1.4.2",
            "1.10.0",
            "2.0.0-rc.1",
            "2.0.1",
            "3.0.0+build",
        ];
        assert_eq!(
            newest_per_line(&v, 10),
            [
                "3.0.0+build",
                "2.0.1",
                "1.10.0",
                "0.2.3",
                "0.1.9",
                "0.0.2",
                "0.0.1"
            ]
        );
        assert_eq!(newest_per_line(&v, 2), ["3.0.0+build", "2.0.1"]);
    }

    #[test]
    fn caret_and_exact_requirements() {
        for (req, yes, no) in [
            (
                "1.2",
                vec!["1.2.0", "1.9.3"],
                vec!["1.1.9", "2.0.0", "1.3.0-rc.1"],
            ),
            ("^1", vec!["1.0.0", "1.99.0"], vec!["0.9.0", "2.0.0"]),
            ("0.4", vec!["0.4.0", "0.4.20"], vec!["0.5.0", "0.3.9"]),
            ("0.0.3", vec!["0.0.3"], vec!["0.0.4"]),
            ("=1.2.3", vec!["1.2.3"], vec!["1.2.4"]),
        ] {
            for v in yes {
                assert!(satisfies(req, v), "{req} {v}");
            }
            for v in no {
                assert!(!satisfies(req, v), "{req} !{v}");
            }
        }
    }

    #[test]
    fn crate_names_and_versions_are_path_safe() {
        assert!(valid_crate_name("wit-bindgen") && valid_crate_name("serde_json"));
        for bad in ["", "../x", "a/b", "-x", "1x", &"x".repeat(65)] {
            assert!(!valid_crate_name(bad), "{bad}");
        }
        assert!(valid_version("1.0.0-rc.1+build.5"));
        assert!(!valid_version("1.0/../../x"));
    }
}
