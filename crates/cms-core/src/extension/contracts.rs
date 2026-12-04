//! Contract versioning and `cms contracts diff` (E08-10, extension-api §7).
//!
//! Contracts are `name@major`. Within a major, a release may only add
//! optional fields, and each addition bumps the contract's `minor`. A
//! contract is removed only after a deprecation that has shipped for at least
//! [`DEPRECATION_MINORS`] core minor releases, and only with a major version
//! of the module that owns it.
//!
//! [`diff`] compares two registries (`registry.json`, [`super::Registry::to_json`])
//! and reports every change, each marked breaking or not. The builder's
//! checks gate runs it between `main` and the change request; a breaking
//! finding fails the gate. What it can see is what the registry holds: the
//! contract set, kinds, owners, `minor`, deprecations, the declared input and
//! output type names, and a command's input fields (`[commands."…".fields]`).
//! [I] Payload structs beyond those fields aren't in the registry yet, so a
//! change inside a named `input`/`output` struct isn't caught here.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::Manifest;
use super::registry::{CoreContracts, Registry};
use crate::types::TypeRegistry;

/// Core minor releases a deprecation ships for before removal is allowed.
pub const DEPRECATION_MINORS: u64 = 2;

/// A contract's deprecation, as declared in `module.toml`
/// (`deprecated = { since = "0.6", replacement = "events.rsvp@2" }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deprecation {
    /// The core version (`MAJOR.MINOR[.PATCH]`) the deprecation first ships in.
    pub since: String,
    #[serde(default)]
    pub replacement: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

impl Deprecation {
    /// The earliest core version the contract may be removed in.
    pub fn removal(&self) -> Option<String> {
        let (major, minor) = core_minor(&self.since)?;
        Some(format!("{major}.{}", minor + DEPRECATION_MINORS))
    }

    /// As the registry shows it: with the earliest removal version.
    pub fn to_json(&self) -> Value {
        let mut v = serde_json::json!({ "since": self.since });
        if let Some(r) = &self.replacement {
            v["replacement"] = Value::from(r.as_str());
        }
        if let Some(n) = &self.note {
            v["note"] = Value::from(n.as_str());
        }
        if let Some(r) = self.removal() {
            v["removal"] = Value::from(r);
        }
        v
    }
}

/// `MAJOR.MINOR` of a version (`0.6`, `0.6.2`, `1.2.0-beta`).
pub fn core_minor(version: &str) -> Option<(u64, u64)> {
    let mut parts = version.trim().split(['.', '-', '+']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

fn module_major(version: &str) -> Option<u64> {
    version.trim().split('.').next()?.parse().ok()
}

/// One difference between two registries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub contract: String,
    /// A breaking change: the checks gate fails on it.
    pub breaking: bool,
    pub message: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mark = if self.breaking { "BREAKING" } else { "ok" };
        write!(f, "{mark:<8}  {}: {}", self.contract, self.message)
    }
}

/// Every difference from `old` to `new` (two `registry.json` values),
/// ordered by contract name.
pub fn diff(old: &Value, new: &Value) -> Vec<Finding> {
    let empty = Map::new();
    let contracts = |r: &Value| r.get("contracts").and_then(Value::as_object).cloned();
    let old_c = contracts(old).unwrap_or_else(|| empty.clone());
    let new_c = contracts(new).unwrap_or_else(|| empty.clone());
    let core_version = |r: &Value| {
        r.pointer("/core/version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let (old_core, new_core) = (core_version(old), core_version(new));
    let module_version = |r: &Value, id: &str| {
        r.pointer(&format!("/modules/{id}/version"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };

    let mut out = Vec::new();
    let mut f = |contract: &str, breaking: bool, message: String| {
        out.push(Finding {
            contract: contract.to_string(),
            breaking,
            message,
        })
    };
    for (name, o) in &old_c {
        // Interceptor and filter entries are subscriptions to core's
        // contracts, not contracts a module provides.
        if is_subscription(o) {
            continue;
        }
        let owner = str_at(o, "owner");
        let Some(n) = new_c.get(name) else {
            let module_gone = owner != "core" && module_version(new, &owner).is_none();
            if module_gone {
                f(
                    name,
                    false,
                    format!("removed with module {owner} (an uninstall; its own approval)"),
                );
                continue;
            }
            match deprecation(o) {
                None => f(
                    name,
                    true,
                    "removed without a deprecation: deprecate it first, and remove it no \
                     earlier than two core minor releases later"
                        .into(),
                ),
                Some(d) => {
                    let ready =
                        d.removal()
                            .zip(core_minor(&new_core))
                            .is_some_and(|(removal, now)| {
                                core_minor(&removal).is_some_and(|r| now.cmp(&r) != Ordering::Less)
                            });
                    let major_bump = module_version(old, &owner)
                        .zip(module_version(new, &owner))
                        .and_then(|(a, b)| Some((module_major(&a)?, module_major(&b)?)))
                        .is_some_and(|(a, b)| b > a);
                    if !ready {
                        f(
                            name,
                            true,
                            format!(
                                "deprecated since core {}; it can be removed from core {} \
                                 (this is core {new_core})",
                                d.since,
                                d.removal().unwrap_or_else(|| "?".into())
                            ),
                        );
                    } else if !major_bump {
                        f(
                            name,
                            true,
                            format!("removing a contract needs a new major version of {owner}"),
                        );
                    } else {
                        f(name, false, "removed after its deprecation".into());
                    }
                }
            }
            continue;
        };
        compare(name, o, n, &old_core, &mut f);
    }
    for (name, n) in &new_c {
        if !old_c.contains_key(name) && !is_subscription(n) {
            f(name, false, format!("added ({})", str_at(n, "kind")));
        }
    }
    out.sort_by(|a, b| a.contract.cmp(&b.contract));
    out
}

/// The registry JSON of `manifests` over `types` (core's events for the
/// types included), or the registry's build errors.
pub fn registry_json(types: &TypeRegistry, manifests: &[Manifest]) -> Result<Value, String> {
    Registry::build(&CoreContracts::for_types(types), manifests)
        .map(|r| r.to_json())
        .map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        })
}

/// A registry to diff: a `registry.json` file, or a directory laid out like
/// a site checkout or a release artifact (`modules/<id>/module.toml`, with
/// `schemas/` and `modules/<id>/schemas/` on top of `core_schemas`).
/// A symlink anywhere in it is refused (it may be an agent-written checkout).
pub fn load_registry(core_schemas: &Path, path: &Path) -> anyhow::Result<Value> {
    if path.is_file() {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        return serde_json::from_str(&text)
            .with_context(|| format!("{} isn't a registry.json", path.display()));
    }
    // The directory may be a change request's checkout, written by the agent:
    // nothing under it may be a link (out of it, or to a file elsewhere).
    let real = |p: &Path| -> anyhow::Result<Option<std::fs::Metadata>> {
        match std::fs::symlink_metadata(p) {
            Ok(m) if m.file_type().is_symlink() => {
                anyhow::bail!(
                    "{} is a symlink; a registry is read only from regular files",
                    p.display()
                )
            }
            Ok(m) => Ok(Some(m)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    };
    let mut dirs = vec![core_schemas.to_path_buf()];
    if real(&path.join("schemas"))?.is_some_and(|m| m.is_dir()) {
        dirs.push(path.join("schemas"));
    }
    let mut manifests = Vec::new();
    let mut module_dirs = Vec::new();
    if real(&path.join("modules"))?.is_some_and(|m| m.is_dir()) {
        for e in std::fs::read_dir(path.join("modules"))? {
            let dir = e?.path();
            if real(&dir)?.is_some_and(|m| m.is_dir()) {
                module_dirs.push(dir);
            }
        }
    }
    module_dirs.sort();
    for dir in module_dirs {
        let file = dir.join("module.toml");
        match real(&file)? {
            Some(m) if m.is_file() && m.len() <= 1024 * 1024 => {}
            Some(_) => anyhow::bail!("{} isn't a regular file of at most 1 MiB", file.display()),
            None => continue,
        }
        let text = std::fs::read_to_string(&file)?;
        manifests
            .push(Manifest::parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?);
        if real(&dir.join("schemas"))?.is_some_and(|m| m.is_dir()) {
            dirs.push(dir.join("schemas"));
        }
    }
    let refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
    let types = TypeRegistry::load_dirs(&refs)?;
    registry_json(&types, &manifests)
        .map_err(|e| anyhow::anyhow!("the registry of {} is invalid: {e}", path.display()))
}

/// Whether any finding is breaking.
pub fn is_breaking(findings: &[Finding]) -> bool {
    findings.iter().any(|f| f.breaking)
}

fn is_subscription(c: &Value) -> bool {
    matches!(str_at(c, "kind").as_str(), "interceptor" | "filter")
}

fn str_at(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn minor_of(c: &Value) -> u64 {
    c.get("minor").and_then(Value::as_u64).unwrap_or(0)
}

fn deprecation(c: &Value) -> Option<Deprecation> {
    let d = c.get("deprecated")?;
    if d.is_null() {
        return None;
    }
    Some(Deprecation {
        since: d.get("since")?.as_str()?.to_string(),
        replacement: d
            .get("replacement")
            .and_then(Value::as_str)
            .map(str::to_string),
        note: None,
    })
}

/// The same contract in both registries.
fn compare(
    name: &str,
    o: &Value,
    n: &Value,
    old_core: &str,
    f: &mut impl FnMut(&str, bool, String),
) {
    let (ok, nk) = (str_at(o, "kind"), str_at(n, "kind"));
    if ok != nk {
        f(name, true, format!("changed from a {ok} to a {nk}"));
        return;
    }
    let (om, nm) = (minor_of(o), minor_of(n));
    if nm < om {
        f(name, true, format!("minor went back from {om} to {nm}"));
    } else if nm > om {
        f(name, false, format!("minor {om} → {nm}"));
    }
    for key in ["input", "output"] {
        let (a, b) = (o.get(key), n.get(key));
        if a.unwrap_or(&Value::Null) != b.unwrap_or(&Value::Null) {
            f(
                name,
                true,
                format!(
                    "{key} type changed from {} to {} (a new major is needed)",
                    a.unwrap_or(&Value::Null),
                    b.unwrap_or(&Value::Null)
                ),
            );
        }
    }
    let (oo, no) = (str_at(o, "owner"), str_at(n, "owner"));
    if oo != no {
        f(name, false, format!("moved from {oo} to {no}"));
    }
    let (op, np) = (str_at(o, "permission"), str_at(n, "permission"));
    if op != np {
        f(name, false, format!("permission {op} → {np}"));
    }
    fields(name, o, n, om, nm, f);
    match (deprecation(o), deprecation(n)) {
        (None, Some(d)) => {
            let backdated = core_minor(&d.since)
                .zip(core_minor(old_core))
                .is_some_and(|(since, prev)| since < prev);
            if core_minor(&d.since).is_none() {
                f(
                    name,
                    true,
                    format!("deprecated since `{}`, which isn't a core version", d.since),
                );
            } else if backdated {
                f(
                    name,
                    true,
                    format!(
                        "deprecated since core {}, earlier than the previous release's core {old_core}: \
                         a deprecation can't be backdated",
                        d.since
                    ),
                );
            } else {
                f(
                    name,
                    false,
                    format!(
                        "deprecated since core {}{}; removable from core {}",
                        d.since,
                        d.replacement
                            .as_ref()
                            .map(|r| format!(", use {r}"))
                            .unwrap_or_default(),
                        d.removal().unwrap_or_default()
                    ),
                );
            }
        }
        (Some(a), Some(b)) if a.since != b.since => f(
            name,
            true,
            format!(
                "the deprecation's `since` changed from {} to {}",
                a.since, b.since
            ),
        ),
        (Some(_), None) => f(name, false, "no longer deprecated".into()),
        _ => {}
    }
}

/// A command's input fields: what a minor may and may not do.
fn fields(
    name: &str,
    o: &Value,
    n: &Value,
    old_minor: u64,
    new_minor: u64,
    f: &mut impl FnMut(&str, bool, String),
) {
    let empty = Map::new();
    let of = o
        .get("input_fields")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let nf = n
        .get("input_fields")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let required = |v: &Value| v.get("required").and_then(Value::as_bool).unwrap_or(false);
    for (field, a) in of {
        let Some(b) = nf.get(field) else {
            f(
                name,
                true,
                format!("field `{field}` was removed or renamed (a new major is needed)"),
            );
            continue;
        };
        for key in ["type", "to"] {
            if a.get(key) != b.get(key) {
                f(
                    name,
                    true,
                    format!(
                        "field `{field}`: {key} changed from {} to {}",
                        a.get(key).unwrap_or(&Value::Null),
                        b.get(key).unwrap_or(&Value::Null)
                    ),
                );
            }
        }
        if !required(a) && required(b) {
            f(
                name,
                true,
                format!("field `{field}` became required (a new major is needed)"),
            );
        }
        let options = |v: &Value| -> Vec<String> {
            v.get("options")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let (ao, bo) = (options(a), options(b));
        let dropped: Vec<&String> = ao.iter().filter(|x| !bo.contains(x)).collect();
        if !dropped.is_empty() {
            f(
                name,
                true,
                format!(
                    "field `{field}`: options {} were removed (narrowing an enum needs a new major)",
                    dropped
                        .iter()
                        .map(|s| format!("`{s}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        }
        let bound = |v: &Value, k: &str| v.get(k).and_then(Value::as_i64);
        let narrowed_min = match (bound(a, "min"), bound(b, "min")) {
            (None, Some(_)) => true,
            (Some(x), Some(y)) => y > x,
            _ => false,
        };
        let narrowed_max = match (bound(a, "max"), bound(b, "max")) {
            (None, Some(_)) => true,
            (Some(x), Some(y)) => y < x,
            _ => false,
        };
        if narrowed_min || narrowed_max {
            f(
                name,
                true,
                format!("field `{field}`: its allowed range narrowed (a new major is needed)"),
            );
        }
    }
    for (field, b) in nf {
        if of.contains_key(field) {
            continue;
        }
        if required(b) {
            f(
                name,
                true,
                format!(
                    "required field `{field}` added: a minor may only add optional fields \
                     (make it optional, or add it in {}@{})",
                    base_name(name),
                    next_major(name)
                ),
            );
        } else if new_minor <= old_minor {
            f(
                name,
                true,
                format!(
                    "optional field `{field}` added without a minor bump (set minor = {})",
                    old_minor + 1
                ),
            );
        } else {
            f(name, false, format!("optional field `{field}` added"));
        }
    }
}

fn base_name(contract: &str) -> &str {
    contract.rsplit_once('@').map_or(contract, |(n, _)| n)
}

fn next_major(contract: &str) -> u64 {
    contract
        .rsplit_once('@')
        .and_then(|(_, m)| m.parse::<u64>().ok())
        .map_or(2, |m| m + 1)
}
