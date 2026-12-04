//! Unpacking an uploaded theme zip (E16b-06), defensively: the archive is
//! untrusted input. Entries must be relative paths without `..`, symlinks
//! and devices are refused, and the sizes are capped, so a zip can't write
//! outside `dest` or fill the disk.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail};

/// Most entries an archive may have.
pub const MAX_ENTRIES: usize = 5_000;
/// Largest total unpacked size.
pub const MAX_TOTAL: u64 = 100 * 1024 * 1024;
/// Largest single file.
pub const MAX_FILE: u64 = 20 * 1024 * 1024;

/// Unpacks `zip` into `dest` (created). Returns the theme's root: the
/// directory holding `style.css` (a zip usually wraps the theme in one
/// folder).
pub fn extract(zip: &Path, dest: &Path) -> anyhow::Result<PathBuf> {
    let file = fs::File::open(zip).with_context(|| format!("opening {}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("not a zip archive")?;
    if archive.len() > MAX_ENTRIES {
        bail!(
            "the archive has {} entries; at most {MAX_ENTRIES}",
            archive.len()
        );
    }
    fs::create_dir_all(dest)?;
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry
            .name()
            .context("an entry name that isn't UTF-8")?
            .to_string();
        let rel = Path::new(&name);
        if rel.is_absolute()
            || name.contains('\\')
            || rel
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            bail!("{name:?}: entries must be relative paths inside the archive");
        }
        if entry.is_symlink() {
            bail!("{name:?}: symlinks aren't allowed in a theme");
        }
        let out = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
            continue;
        }
        if entry.size() > MAX_FILE {
            bail!("{name:?} is {} bytes; at most {MAX_FILE}", entry.size());
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        // The bytes actually read count, whatever the header claims.
        let cap = MAX_FILE.min(MAX_TOTAL - total);
        let mut buf = Vec::new();
        (&mut entry).take(cap + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > cap {
            bail!("{name:?} is too large, or the archive unpacks to more than {MAX_TOTAL} bytes");
        }
        total += buf.len() as u64;
        // A new file only: never write through something already there.
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&out)
            .with_context(|| format!("{name:?}: a file is there already"))?;
        std::io::Write::write_all(&mut f, &buf)?;
    }
    root(dest)
}

/// The directory under `dir` (itself or one level down) with `style.css`.
pub fn root(dir: &Path) -> anyhow::Result<PathBuf> {
    if dir.join("style.css").is_file() {
        return Ok(dir.to_path_buf());
    }
    let mut found = Vec::new();
    for e in fs::read_dir(dir)?.flatten() {
        let p = e.path();
        if p.is_dir() && p.join("style.css").is_file() {
            found.push(p);
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => bail!("no style.css: this isn't a WordPress theme"),
        _ => bail!("the archive holds more than one theme; upload one at a time"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_with(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let f = tempfile::NamedTempFile::new().unwrap();
        let mut w = zip::ZipWriter::new(f.reopen().unwrap());
        for (name, body) in entries {
            w.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(body).unwrap();
        }
        w.finish().unwrap();
        f
    }

    #[test]
    fn unpacks_a_wrapped_theme() {
        let z = zip_with(&[
            ("mytheme/style.css", b"/* Theme Name: Mine */"),
            ("mytheme/theme.json", b"{}"),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let root = extract(z.path(), dir.path()).unwrap();
        assert!(root.ends_with("mytheme"));
        assert!(root.join("theme.json").is_file());
    }

    #[test]
    fn refuses_paths_out_of_the_archive() {
        for name in ["../evil.txt", "/etc/evil", "a/../../evil", "a\\..\\evil"] {
            let z = zip_with(&[(name, b"x")]);
            let dir = tempfile::tempdir().unwrap();
            let err = extract(z.path(), &dir.path().join("out")).unwrap_err();
            assert!(
                format!("{err:#}").contains("relative paths"),
                "{name}: {err:#}"
            );
            assert!(!dir.path().join("evil.txt").exists());
        }
        let z = zip_with(&[("readme.txt", b"no theme")]);
        let dir = tempfile::tempdir().unwrap();
        assert!(
            format!("{:#}", extract(z.path(), dir.path()).unwrap_err()).contains("no style.css")
        );
    }
}
