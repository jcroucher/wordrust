//! Keys held only by `cms`, under `data/secrets/` (0700, files 0600).
//!
//! - `release.key` signs release artifacts (`manifest.sig`, E10-01).
//! - `approval.key` signs approval tokens (E10-02).
//! - `master.key` encrypts write-only settings (E07-08); backed up through
//!   the install wizard (E07-09).
//!
//! The builder and the sandbox never mount `data/secrets`, so neither can seal
//! an artifact or mint a token.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use crate::data_root::DataRoot;

pub fn release_key(root: &DataRoot) -> io::Result<[u8; 32]> {
    key(&root.secrets().join("release.key"))
}

pub fn approval_key(root: &DataRoot) -> io::Result<[u8; 32]> {
    key(&root.secrets().join("approval.key"))
}

/// Reads a 32-byte key, creating it (random, mode 0600) when missing. Creation
/// is atomic: the key is written to a temporary file and hard-linked into
/// place, so two processes starting together agree on one key.
pub fn key(path: &Path) -> io::Result<[u8; 32]> {
    match fs::read(path) {
        Ok(bytes) => {
            return bytes.try_into().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{} isn't a 32-byte key", path.display()),
                )
            });
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let key: [u8; 32] = rand::random();
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("key"),
        std::process::id()
    ));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    {
        let mut f = options.open(&tmp)?;
        f.write_all(&key)?;
        f.sync_all()?;
    }
    let linked = fs::hard_link(&tmp, path);
    let _ = fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(key),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => self::key(path),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn creates_once_and_rereads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets/k.key");
        let a = super::key(&path).unwrap();
        let b = super::key(&path).unwrap();
        assert_eq!(a, b);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(&path, b"short").unwrap();
        assert!(super::key(&path).is_err());
    }
}

/// The master key (`master.key`): encrypts write-only settings (E07-08). It
/// is never stored anywhere else, so it must be backed up separately: the
/// install wizard makes the admin save it (E07-09).
pub fn master_key(root: &DataRoot) -> io::Result<[u8; 32]> {
    key(&root.secrets().join("master.key"))
}

/// Whether the master key exists yet.
pub fn has_master_key(root: &DataRoot) -> bool {
    root.secrets().join("master.key").is_file()
}

/// A short, non-secret fingerprint of a key: the first 8 bytes of
/// SHA-256(`wordrust key fingerprint` ‖ key), hex, in groups of four.
pub fn fingerprint(key: &[u8; 32]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"wordrust key fingerprint\0");
    h.update(key);
    let hex = hex::encode(&h.finalize()[..8]);
    format!(
        "{}-{}-{}-{}",
        &hex[0..4],
        &hex[4..8],
        &hex[8..12],
        &hex[12..16]
    )
}

/// The printable backup form of a key: `wrk1-` + base64url.
pub fn export_key(key: &[u8; 32]) -> String {
    use base64::Engine;
    format!(
        "wrk1-{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key)
    )
}

const SEALED_PREFIX: &str = "wrs1.";

/// Encrypts `plaintext` with `key`, bound to `context` (e.g. the setting
/// name, so a value can't be moved to another setting). ChaCha20 with a
/// random 96-bit nonce, then HMAC-SHA256 over context, nonce and ciphertext
/// (encrypt-then-MAC, separate derived keys). Output: `wrs1.` + base64url of
/// nonce ‖ ciphertext ‖ tag.
pub fn seal(key: &[u8; 32], context: &str, plaintext: &[u8]) -> String {
    use base64::Engine;
    use chacha20::cipher::{KeyIvInit, StreamCipher};
    let (enc, mac) = subkeys(key);
    let nonce: [u8; 12] = rand::random();
    let mut buf = plaintext.to_vec();
    let mut cipher = chacha20::ChaCha20::new(&enc.into(), &nonce.into());
    cipher.apply_keystream(&mut buf);
    let tag = tag(&mac, context, &nonce, &buf);
    let mut out = Vec::with_capacity(12 + buf.len() + 32);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&buf);
    out.extend_from_slice(&tag);
    format!(
        "{SEALED_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(out)
    )
}

/// Reverses [`seal`]. Fails on a wrong key, a wrong context or any change.
pub fn open(key: &[u8; 32], context: &str, sealed: &str) -> Result<Vec<u8>, &'static str> {
    use base64::Engine;
    use chacha20::cipher::{KeyIvInit, StreamCipher};
    let bytes = sealed
        .strip_prefix(SEALED_PREFIX)
        .and_then(|b| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(b)
                .ok()
        })
        .ok_or("not a sealed value")?;
    if bytes.len() < 12 + 32 {
        return Err("not a sealed value");
    }
    let (nonce, rest) = bytes.split_at(12);
    let (ciphertext, given) = rest.split_at(rest.len() - 32);
    let (enc, mac) = subkeys(key);
    let nonce: [u8; 12] = nonce.try_into().map_err(|_| "not a sealed value")?;
    let expected = tag(&mac, context, &nonce, ciphertext);
    // Constant-time comparison.
    let diff = expected
        .iter()
        .zip(given)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b));
    if diff != 0 {
        return Err("the value doesn't match this key");
    }
    let mut buf = ciphertext.to_vec();
    let mut cipher = chacha20::ChaCha20::new(&enc.into(), &nonce.into());
    cipher.apply_keystream(&mut buf);
    Ok(buf)
}

fn subkeys(key: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let derive = |label: &[u8]| -> [u8; 32] {
        use hmac::{Hmac, KeyInit, Mac};
        let mut m = <Hmac<sha2::Sha256> as KeyInit>::new_from_slice(key).expect("any key length");
        m.update(label);
        m.finalize().into_bytes().into()
    };
    (
        derive(b"wordrust seal enc v1"),
        derive(b"wordrust seal mac v1"),
    )
}

fn tag(mac_key: &[u8; 32], context: &str, nonce: &[u8; 12], ciphertext: &[u8]) -> [u8; 32] {
    use hmac::{Hmac, KeyInit, Mac};
    let mut m = <Hmac<sha2::Sha256> as KeyInit>::new_from_slice(mac_key).expect("any key length");
    m.update(&(context.len() as u64).to_be_bytes());
    m.update(context.as_bytes());
    m.update(nonce);
    m.update(ciphertext);
    m.finalize().into_bytes().into()
}

#[cfg(test)]
mod seal_tests {
    use super::*;

    #[test]
    fn round_trips_and_refuses_tampering() {
        let key = [7u8; 32];
        let sealed = seal(&key, "module.a.token", b"s3cret");
        assert!(sealed.starts_with("wrs1."));
        assert!(!sealed.contains("s3cret"));
        assert_eq!(open(&key, "module.a.token", &sealed).unwrap(), b"s3cret");
        // Fresh nonce each time.
        assert_ne!(sealed, seal(&key, "module.a.token", b"s3cret"));
        // Wrong key, wrong context, flipped byte: all refused.
        assert!(open(&[8u8; 32], "module.a.token", &sealed).is_err());
        assert!(open(&key, "module.b.token", &sealed).is_err());
        let mut raw: Vec<char> = sealed.chars().collect();
        let i = raw.len() - 40;
        raw[i] = if raw[i] == 'A' { 'B' } else { 'A' };
        assert!(open(&key, "module.a.token", &raw.into_iter().collect::<String>()).is_err());
        assert!(open(&key, "x", "garbage").is_err());
    }

    #[test]
    fn fingerprints_and_exports() {
        let key = [1u8; 32];
        let fp = fingerprint(&key);
        assert_eq!(fp.len(), 19);
        assert_eq!(fp, fingerprint(&key));
        assert_ne!(fp, fingerprint(&[2u8; 32]));
        assert!(export_key(&key).starts_with("wrk1-"));
    }
}
