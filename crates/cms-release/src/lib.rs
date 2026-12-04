//! Release artifacts (E10-01, `docs/ops/releases.md` §2).
//!
//! A release is an immutable directory, `data/releases/<commit>/`:
//!
//! ```text
//! modules/<id>/module.toml        manifest, copied from the module source
//! modules/<id>/<id>.wasm          component built in the sandbox (never .cwasm)
//! modules/<id>/schemas/*.toml     the module's object types
//! schemas/*.toml                  site-level object types (optional)
//! theme/…                         the theme, copied file by file (optional)
//! registry.json                   the registry the builder computed (optional)
//! migrations.lock                 the object types this release expects
//! manifest.json                   every file above with its SHA-256 and size
//! manifest.sig                    HMAC-SHA256 of manifest.json with the deployer key
//! ```
//!
//! Three steps, three owners:
//!
//! 1. [`assemble`] (the builder): build outputs → an unsigned artifact. The
//!    output is reproducible: the same inputs give a byte-identical
//!    `manifest.json`, so the same [`Manifest::artifact_hash`].
//! 2. [`install`] / [`seal`] (the deployer, inside `cms`): re-hash every file
//!    and sign `manifest.json` with a key only `cms` holds. The builder never
//!    sees the key, so it can't produce a sealed artifact.
//! 3. [`verify`] (the deployer, before every load): hashes and signature.
//!
//! The approval token binds the change request, the commit and the
//! artifact hash; the signature makes later tampering on disk detectable.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

/// The artifact format this crate writes and reads.
pub const FORMAT: u32 = 1;
pub const MANIFEST_FILE: &str = "manifest.json";
pub const SIGNATURE_FILE: &str = "manifest.sig";
pub const LOCK_FILE: &str = "migrations.lock";
pub const REGISTRY_FILE: &str = "registry.json";

#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    #[error("{path}: {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("invalid input: {0}")]
    Input(String),
    #[error("{0} already exists")]
    Exists(String),
    #[error("{0} is a symbolic link; artifacts hold regular files only")]
    Symlink(String),
    #[error("the manifest is unreadable: {0}")]
    Manifest(String),
    #[error(
        "the signature doesn't match: the artifact wasn't sealed by this deployer, or manifest.json changed"
    )]
    Signature,
    #[error("{0} doesn't match its hash in the manifest")]
    Tampered(String),
    #[error("{0} is in the artifact but not in the manifest")]
    Unlisted(String),
    #[error("{0} is in the manifest but missing")]
    Missing(String),
    #[error("{dest} holds a different artifact for commit {commit}")]
    Conflict { commit: String, dest: String },
}

pub type Result<T, E = ReleaseError> = std::result::Result<T, E>;

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> ReleaseError + '_ {
    move |source| ReleaseError::Io {
        path: path.display().to_string(),
        source,
    }
}

/// What the builder hands to [`assemble`].
#[derive(Debug, Clone, Default)]
pub struct ArtifactInputs {
    /// The commit the artifact was built from (hex, 7–64 chars). Names the
    /// directory under `data/releases/`.
    pub commit: String,
    pub modules: Vec<ModuleInput>,
    /// Site-level object types (`schemas/*.toml` in the site repo).
    pub schemas_dir: Option<PathBuf>,
    /// The theme directory to ship (`themes/<id>/`).
    pub theme_dir: Option<PathBuf>,
    /// The builder's `.cms/registry.json`, included as-is for the record.
    pub registry_json: Option<Vec<u8>>,
}

/// One module: its source directory and its built component.
#[derive(Debug, Clone)]
pub struct ModuleInput {
    /// Holds `module.toml` and optionally `schemas/`.
    pub dir: PathBuf,
    /// The `wasm32-wasip2` component built from it.
    pub wasm: PathBuf,
}

/// `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: u32,
    pub commit: String,
    pub modules: Vec<ModuleEntry>,
    /// Relative path (`/`-separated) → hash and size. Every file of the artifact
    /// except `manifest.json` and `manifest.sig`.
    pub files: BTreeMap<String, FileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleEntry {
    pub id: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    pub sha256: String,
    pub bytes: u64,
}

/// `migrations.lock`: the object types the release expects, so the deployer can
/// check that what it loads is what was built.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationsLock {
    pub format: u32,
    pub types: Vec<LockedType>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedType {
    pub id: String,
    pub version: u32,
    /// The schema file, relative to the artifact root.
    pub file: String,
    /// SHA-256 of the schema file.
    pub sha256: String,
}

impl Manifest {
    /// The exact bytes written to `manifest.json` (pretty JSON, sorted maps,
    /// trailing newline). Deterministic for equal manifests.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = serde_json::to_vec_pretty(self).expect("manifest serialises");
        bytes.push(b'\n');
        bytes
    }

    /// SHA-256 (hex) of [`Manifest::to_bytes`]: the artifact hash the approval
    /// token binds.
    pub fn artifact_hash(&self) -> String {
        hex::encode(Sha256::digest(self.to_bytes()))
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        let m: Manifest =
            serde_json::from_slice(bytes).map_err(|e| ReleaseError::Manifest(e.to_string()))?;
        if m.format != FORMAT {
            return Err(ReleaseError::Manifest(format!(
                "format {} isn't supported (expected {FORMAT})",
                m.format
            )));
        }
        check_commit(&m.commit).map_err(ReleaseError::Manifest)?;
        // Re-serialising must reproduce the file: no extra whitespace, no
        // reordering, so the artifact hash has one meaning.
        if m.to_bytes() != bytes {
            return Err(ReleaseError::Manifest(
                "manifest.json isn't in canonical form".into(),
            ));
        }
        Ok(m)
    }
}

/// Commits name directories, so they must be plain lowercase hex.
fn check_commit(commit: &str) -> std::result::Result<(), String> {
    let ok = (7..=64).contains(&commit.len())
        && commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "commit `{commit}` must be 7–64 lowercase hex characters"
        ))
    }
}

/// `[a-z][a-z0-9_]*` (extension-api §5.2).
fn is_module_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Builds an unsigned artifact in `out_dir`, which must not exist. The
/// directory appears atomically (built next to it, then renamed).
pub fn assemble(src: &ArtifactInputs, out_dir: &Path) -> Result<Manifest> {
    check_commit(&src.commit).map_err(ReleaseError::Input)?;
    if out_dir.exists() {
        return Err(ReleaseError::Exists(out_dir.display().to_string()));
    }
    let staging = sibling(out_dir, "assembling");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(io_err(&staging))?;
    let result = fill(src, &staging);
    match result {
        Ok(manifest) => {
            fs::rename(&staging, out_dir).map_err(io_err(out_dir))?;
            Ok(manifest)
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&staging);
            Err(e)
        }
    }
}

fn fill(src: &ArtifactInputs, out: &Path) -> Result<Manifest> {
    let mut modules = Vec::new();
    let mut seen = BTreeSet::new();
    for m in &src.modules {
        let (id, version) = read_module_header(&m.dir.join("module.toml"))?;
        if !seen.insert(id.clone()) {
            return Err(ReleaseError::Input(format!(
                "two modules have the id `{id}`"
            )));
        }
        let dest = out.join("modules").join(&id);
        fs::create_dir_all(&dest).map_err(io_err(&dest))?;
        copy_file(&m.dir.join("module.toml"), &dest.join("module.toml"))?;
        copy_file(&m.wasm, &dest.join(format!("{id}.wasm")))?;
        let schemas = m.dir.join("schemas");
        if schemas.is_dir() {
            copy_tree(&schemas, &dest.join("schemas"), &|p| has_ext(p, "toml"))?;
        }
        modules.push(ModuleEntry { id, version });
    }
    modules.sort_by(|a, b| a.id.cmp(&b.id));
    if let Some(dir) = &src.schemas_dir {
        copy_tree(dir, &out.join("schemas"), &|p| has_ext(p, "toml"))?;
    }
    if let Some(dir) = &src.theme_dir {
        copy_tree(dir, &out.join("theme"), &|_| true)?;
    }
    if let Some(bytes) = &src.registry_json {
        write(&out.join(REGISTRY_FILE), bytes)?;
    }
    let lock = lock_for(out)?;
    let mut lock_bytes = serde_json::to_vec_pretty(&lock).expect("lock serialises");
    lock_bytes.push(b'\n');
    write(&out.join(LOCK_FILE), &lock_bytes)?;
    let manifest = Manifest {
        format: FORMAT,
        commit: src.commit.clone(),
        modules,
        files: hash_files(out)?,
    };
    write(&out.join(MANIFEST_FILE), &manifest.to_bytes())?;
    Ok(manifest)
}

/// Reads `id` and `version` from a `module.toml` (full validation is the
/// registry's job).
fn read_module_header(path: &Path) -> Result<(String, String)> {
    let text = fs::read_to_string(path).map_err(io_err(path))?;
    let value: toml::Table = text
        .parse()
        .map_err(|e| ReleaseError::Input(format!("{}: {e}", path.display())))?;
    let field = |k: &str| {
        value
            .get(k)
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| ReleaseError::Input(format!("{}: `{k}` is missing", path.display())))
    };
    let id = field("id")?;
    if !is_module_id(&id) {
        return Err(ReleaseError::Input(format!(
            "{}: the module id `{id}` must match [a-z][a-z0-9_]*",
            path.display()
        )));
    }
    Ok((id, field("version")?))
}

/// The object types in `schemas/` and `modules/*/schemas/` of an artifact.
fn lock_for(root: &Path) -> Result<MigrationsLock> {
    let mut files = Vec::new();
    for (rel, _) in list_files(root)? {
        let is_schema = has_ext(Path::new(&rel), "toml")
            && (rel.starts_with("schemas/")
                || (rel.starts_with("modules/") && rel.split('/').nth(2) == Some("schemas")));
        if is_schema {
            files.push(rel);
        }
    }
    let mut types = Vec::new();
    for rel in files {
        let path = root.join(&rel);
        let text = fs::read_to_string(&path).map_err(io_err(&path))?;
        let ty = cms_schema::load::parse(&rel, &text).map_err(|errors| {
            let lines: Vec<String> = errors.iter().map(ToString::to_string).collect();
            ReleaseError::Input(lines.join("\n"))
        })?;
        types.push(LockedType {
            id: ty.id.clone(),
            version: ty.version,
            file: rel,
            sha256: hex::encode(Sha256::digest(text.as_bytes())),
        });
    }
    types.sort_by(|a, b| a.id.cmp(&b.id));
    if let Some(w) = types.windows(2).find(|w| w[0].id == w[1].id) {
        return Err(ReleaseError::Input(format!(
            "object type `{}` is defined twice ({} and {})",
            w[0].id, w[0].file, w[1].file
        )));
    }
    Ok(MigrationsLock {
        format: FORMAT,
        types,
    })
}

/// Reads `migrations.lock` from an artifact.
pub fn read_lock(dir: &Path) -> Result<MigrationsLock> {
    let path = dir.join(LOCK_FILE);
    let bytes = fs::read(&path).map_err(io_err(&path))?;
    serde_json::from_slice(&bytes).map_err(|e| ReleaseError::Manifest(format!("{LOCK_FILE}: {e}")))
}

/// Checks every file of an artifact against `manifest.json`, without the
/// signature. For the deployer before it seals, and for the builder's own checks.
pub fn verify_unsigned(dir: &Path) -> Result<Manifest> {
    let path = dir.join(MANIFEST_FILE);
    let bytes = fs::read(&path).map_err(io_err(&path))?;
    let manifest = Manifest::parse(&bytes)?;
    let actual = hash_files(dir)?;
    for (rel, entry) in &manifest.files {
        match actual.get(rel) {
            None => return Err(ReleaseError::Missing(rel.clone())),
            Some(found) if found != entry => return Err(ReleaseError::Tampered(rel.clone())),
            Some(_) => {}
        }
    }
    if let Some(extra) = actual.keys().find(|k| !manifest.files.contains_key(*k)) {
        return Err(ReleaseError::Unlisted(extra.clone()));
    }
    Ok(manifest)
}

/// Checks the signature, then every file. Call before loading anything from an
/// artifact.
pub fn verify(dir: &Path, key: &[u8]) -> Result<Manifest> {
    let manifest_path = dir.join(MANIFEST_FILE);
    let bytes = fs::read(&manifest_path).map_err(io_err(&manifest_path))?;
    let sig_path = dir.join(SIGNATURE_FILE);
    let sig = fs::read_to_string(&sig_path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => ReleaseError::Signature,
        _ => io_err(&sig_path)(e),
    })?;
    let sig = hex::decode(sig.trim()).map_err(|_| ReleaseError::Signature)?;
    mac(key, &bytes)
        .verify_slice(&sig)
        .map_err(|_| ReleaseError::Signature)?;
    verify_unsigned(dir)
}

/// Re-checks an artifact's hashes and signs `manifest.json` with `key`.
pub fn seal(dir: &Path, key: &[u8]) -> Result<Manifest> {
    let manifest = verify_unsigned(dir)?;
    let sig = hex::encode(mac(key, &manifest.to_bytes()).finalize().into_bytes());
    write(&dir.join(SIGNATURE_FILE), format!("{sig}\n").as_bytes())?;
    Ok(manifest)
}

/// Copies an unsigned artifact from `src` into `releases_root/<commit>/` and
/// seals it there. Re-installing the same artifact is a no-op; a different
/// artifact for the same commit is refused (artifacts are immutable).
pub fn install(src: &Path, releases_root: &Path, key: &[u8]) -> Result<(Manifest, PathBuf)> {
    let manifest = verify_unsigned(src)?;
    let dest = releases_root.join(&manifest.commit);
    if dest.exists() {
        let existing = verify(&dest, key)?;
        if existing.artifact_hash() != manifest.artifact_hash() {
            return Err(ReleaseError::Conflict {
                commit: manifest.commit.clone(),
                dest: dest.display().to_string(),
            });
        }
        return Ok((existing, dest));
    }
    fs::create_dir_all(releases_root).map_err(io_err(releases_root))?;
    let staging = sibling(&dest, "installing");
    let _ = fs::remove_dir_all(&staging);
    let copied = (|| {
        copy_tree(src, &staging, &|p| {
            p.file_name().is_none_or(|n| n != SIGNATURE_FILE)
        })?;
        // Hash what landed, not what we read, then sign.
        seal(&staging, key)
    })();
    match copied {
        Ok(sealed) if sealed == manifest => {
            fs::rename(&staging, &dest).map_err(io_err(&dest))?;
            Ok((manifest, dest))
        }
        Ok(_) => {
            let _ = fs::remove_dir_all(&staging);
            Err(ReleaseError::Tampered(MANIFEST_FILE.into()))
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&staging);
            Err(e)
        }
    }
}

fn mac(key: &[u8], bytes: &[u8]) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(bytes);
    mac
}

fn sibling(path: &Path, what: &str) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.{what}-{}", std::process::id()))
}

fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension().is_some_and(|e| e == ext)
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    fs::write(path, bytes).map_err(io_err(path))
}

fn copy_file(from: &Path, to: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(from).map_err(io_err(from))?;
    if meta.file_type().is_symlink() {
        return Err(ReleaseError::Symlink(from.display().to_string()));
    }
    let bytes = fs::read(from).map_err(io_err(from))?;
    write(to, &bytes)
}

/// Copies the regular files below `from` that `keep` accepts. Hidden entries
/// (`.git`, `.DS_Store`) are skipped; symbolic links are refused.
fn copy_tree(from: &Path, to: &Path, keep: &dyn Fn(&Path) -> bool) -> Result<()> {
    for (rel, path) in list_files(from)? {
        if keep(&path) {
            copy_file(&path, &to.join(&rel))?;
        }
    }
    Ok(())
}

/// Every regular file below `root` as (`/`-separated relative path, full path),
/// sorted. Skips hidden entries; refuses symbolic links.
fn list_files(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    // `read_dir` follows a symlinked root, so check the root itself too.
    if fs::symlink_metadata(root)
        .map_err(io_err(root))?
        .file_type()
        .is_symlink()
    {
        return Err(ReleaseError::Symlink(root.display().to_string()));
    }
    let mut out = Vec::new();
    walk(root, "", &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    for entry in fs::read_dir(dir).map_err(io_err(dir))? {
        let entry = entry.map_err(io_err(dir))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let ty = entry.file_type().map_err(io_err(&path))?;
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if ty.is_symlink() {
            return Err(ReleaseError::Symlink(path.display().to_string()));
        } else if ty.is_dir() {
            walk(&path, &rel, out)?;
        } else if ty.is_file() {
            out.push((rel, path));
        }
    }
    Ok(())
}

/// Hashes every file of an artifact except the manifest and its signature.
fn hash_files(root: &Path) -> Result<BTreeMap<String, FileEntry>> {
    let mut files = BTreeMap::new();
    for (rel, path) in list_files(root)? {
        if rel == MANIFEST_FILE || rel == SIGNATURE_FILE {
            continue;
        }
        let bytes = fs::read(&path).map_err(io_err(&path))?;
        files.insert(
            rel,
            FileEntry {
                sha256: hex::encode(Sha256::digest(&bytes)),
                bytes: bytes.len() as u64,
            },
        );
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commits_must_be_hex() {
        assert!(check_commit("abc1234").is_ok());
        assert!(check_commit(&"a".repeat(40)).is_ok());
        for bad in ["", "abc12", "ABC1234", "../../etc", "abc123g"] {
            assert!(check_commit(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn module_ids() {
        assert!(is_module_id("events"));
        assert!(!is_module_id("../x"));
        assert!(!is_module_id("Events"));
    }
}
