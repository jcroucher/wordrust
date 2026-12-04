//! The compiled-module cache (E09-11): `data/cache/cwasm/`.
//!
//! Compiling a component with Cranelift takes hundreds of milliseconds (S1), so
//! the compiled form is cached. Loading compiled code is `unsafe`: Wasmtime runs
//! it as native code, and a crafted file can "trivially be used to execute
//! arbitrary code" (C14). So this host never loads a `.cwasm` it didn't write:
//!
//! - every file carries an HMAC-SHA256 of its contents under a key in
//!   `data/secrets/cwasm.key` (0600, created on first use);
//! - a file whose HMAC doesn't verify, or that Wasmtime rejects, is ignored and
//!   the `.wasm` is compiled again;
//! - the deployer accepts only `.wasm` from outside, never `.cwasm`.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use wasmtime::Engine;
use wasmtime::component::Component;

type HmacSha256 = Hmac<Sha256>;

const TAG_LEN: usize = 32;

/// How a component was obtained, for logs and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Compiled,
    Cached,
    /// A cached file failed verification; it was replaced.
    Recompiled,
}

pub struct CwasmCache {
    dir: PathBuf,
    key: [u8; 32],
}

impl CwasmCache {
    /// Opens the cache in `dir`, with its key at `key_path` (created if missing).
    pub fn open(dir: impl Into<PathBuf>, key_path: &Path) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            key: load_or_create_key(key_path)?,
        })
    }

    /// The cache under a data root: `cache/cwasm/` with the key in `secrets/`.
    pub fn in_data_root(data: &cms_core::data_root::DataRoot) -> io::Result<Self> {
        Self::open(data.cwasm_cache(), &data.secrets().join("cwasm.key"))
    }

    fn path_for(&self, engine: &Engine, wasm: &[u8]) -> PathBuf {
        let mut h = DefaultHasher::new();
        engine.precompile_compatibility_hash().hash(&mut h);
        let mut digest = Sha256::new();
        digest.update(wasm);
        digest.update(h.finish().to_le_bytes());
        self.dir
            .join(format!("{}.cwasm", hex::encode(digest.finalize())))
    }

    fn mac(&self) -> HmacSha256 {
        HmacSha256::new_from_slice(&self.key).expect("HMAC takes any key length")
    }

    /// The compiled component for `wasm`, from the cache when a verified copy exists.
    pub fn component(&self, engine: &Engine, wasm: &[u8]) -> wasmtime::Result<(Component, Source)> {
        let path = self.path_for(engine, wasm);
        let mut source = Source::Compiled;
        if let Ok(bytes) = fs::read(&path) {
            match self.verified(&bytes) {
                Some(code) => {
                    // SAFETY: `code` is exactly what this host serialized: its
                    // HMAC under the host's secret key verified above, so it
                    // can't have been written or altered by anyone else.
                    match unsafe { Component::deserialize(engine, code) } {
                        Ok(component) => return Ok((component, Source::Cached)),
                        Err(e) => {
                            tracing::warn!(path = %path.display(), error = %e, "cached module rejected; recompiling");
                        }
                    }
                }
                None => {
                    tracing::warn!(path = %path.display(), "cached module failed verification; recompiling");
                }
            }
            source = Source::Recompiled;
        }
        let component = Component::new(engine, wasm)?;
        if let Err(e) = self.store(&path, &component.serialize()?) {
            tracing::warn!(path = %path.display(), error = %e, "couldn't write the module cache");
        }
        Ok((component, source))
    }

    /// The code part of a cache file if its tag verifies.
    fn verified<'a>(&self, bytes: &'a [u8]) -> Option<&'a [u8]> {
        if bytes.len() < TAG_LEN {
            return None;
        }
        let (tag, code) = bytes.split_at(TAG_LEN);
        let mut mac = self.mac();
        mac.update(code);
        mac.verify_slice(tag).ok().map(|()| code)
    }

    /// Writes tag + code atomically (temp file, fsync, rename).
    fn store(&self, path: &Path, code: &[u8]) -> io::Result<()> {
        let mut mac = self.mac();
        mac.update(code);
        let tag = mac.finalize().into_bytes();
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&tag)?;
            f.write_all(code)?;
            f.sync_all()?;
        }
        fs::rename(&tmp, path)
    }
}

fn load_or_create_key(path: &Path) -> io::Result<[u8; 32]> {
    match fs::read(path) {
        Ok(bytes) if bytes.len() == 32 => {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} isn't a 32-byte key", path.display()),
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let key: [u8; 32] = rand::random();
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(path) {
        Ok(mut f) => {
            f.write_all(&key)?;
            f.sync_all()?;
            Ok(key)
        }
        // Another process created it first; use theirs.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => load_or_create_key(path),
        Err(e) => Err(e),
    }
}
