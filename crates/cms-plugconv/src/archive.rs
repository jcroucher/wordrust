//! A plugin zip, read in memory. Entries must be relative paths without
//! `..`; symlinks are refused; entry count and sizes are capped on the bytes
//! actually read. Only the files the scan needs are kept: an oversized PHP or
//! licence file refuses the plugin, an oversized asset is only counted.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path};

use anyhow::{Context, bail};

pub const MAX_ENTRIES: usize = 10_000;
/// Largest total of the files kept.
pub const MAX_TOTAL: u64 = 64 * 1024 * 1024;
/// Largest single file kept.
pub const MAX_FILE: u64 = 4 * 1024 * 1024;
/// Most bytes decompressed in all, kept or skipped: an oversized asset is
/// read up to the cap before it's skipped, so skipping alone must not let a
/// small zip make the scan inflate gigabytes.
pub const MAX_READ: u64 = 2 * MAX_TOTAL;

/// Extensions read; everything else is only counted.
const KEPT: &[&str] = &["php", "txt", "md", "json", "js", "css", "html"];

#[derive(Debug, Clone, Default)]
pub struct Plugin {
    /// The plugin's folder name in the zip (its slug), if it has one.
    pub folder: Option<String>,
    /// Path relative to the plugin's folder → contents (lossy UTF-8).
    pub files: BTreeMap<String, String>,
    /// Files not read (images, fonts, binaries), by path.
    pub other: Vec<String>,
}

impl Plugin {
    pub fn php(&self) -> impl Iterator<Item = (&String, &String)> {
        self.files.iter().filter(|(p, _)| p.ends_with(".php"))
    }

    /// The main file: a top-level PHP file with a `Plugin Name:` header.
    pub fn main(&self) -> anyhow::Result<(String, crate::header::Header)> {
        let mut found: Vec<(String, crate::header::Header)> = self
            .php()
            .filter(|(p, _)| !p.contains('/'))
            .filter_map(|(p, src)| crate::header::parse(src).map(|h| (p.clone(), h)))
            .collect();
        match found.len() {
            0 => bail!("no PHP file has a Plugin Name header: this isn't a WordPress plugin"),
            1 => Ok(found.remove(0)),
            _ => {
                // WordPress takes the file named after the folder first.
                let slug = self.folder.clone().unwrap_or_default();
                let at = found
                    .iter()
                    .position(|(p, _)| p.trim_end_matches(".php") == slug)
                    .unwrap_or(0);
                Ok(found.remove(at))
            }
        }
    }
}

pub fn read(bytes: &[u8]) -> anyhow::Result<Plugin> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).context("not a zip archive")?;
    if archive.len() > MAX_ENTRIES {
        bail!(
            "the archive has {} entries; at most {MAX_ENTRIES}",
            archive.len()
        );
    }
    let mut names = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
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
            bail!("{name:?}: symlinks aren't allowed in a plugin");
        }
        names.push(name);
    }
    // One wrapping folder (the usual plugin zip) is the plugin's folder.
    let tops: std::collections::BTreeSet<&str> = names
        .iter()
        .filter_map(|n| n.split('/').next())
        .filter(|t| !t.is_empty())
        .collect();
    let folder = (tops.len() == 1 && names.iter().all(|n| n.contains('/')))
        .then(|| tops.iter().next().map(|t| (*t).to_string()))
        .flatten();
    let mut plugin = Plugin {
        folder: folder.clone(),
        ..Plugin::default()
    };
    let mut total = 0u64;
    let mut read_bytes = 0u64;
    for (i, name) in names.iter().enumerate() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name = name.clone();
        let rel = match &folder {
            Some(f) => name
                .strip_prefix(&format!("{f}/"))
                .unwrap_or(&name)
                .to_string(),
            None => name.clone(),
        };
        let ext = rel
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        if !KEPT.contains(&ext.as_str()) && !is_licence_file(&rel) {
            plugin.other.push(rel);
            continue;
        }
        let cap = MAX_FILE.min(MAX_TOTAL.saturating_sub(total));
        let mut buf = Vec::new();
        (&mut entry).take(cap + 1).read_to_end(&mut buf)?;
        read_bytes += buf.len() as u64;
        if read_bytes > MAX_READ {
            bail!("the plugin is larger than {MAX_READ} bytes uncompressed");
        }
        if buf.len() as u64 > cap {
            // PHP and the licence decide the scan: those can't be skipped.
            // An oversized asset (a compiled stylesheet, a bundled script) is
            // only counted, like an image.
            if ext == "php" || is_licence_file(&rel) {
                bail!("{name:?} is too large, or the plugin is larger than {MAX_TOTAL} bytes");
            }
            plugin.other.push(rel);
            continue;
        }
        total += buf.len() as u64;
        plugin
            .files
            .insert(rel, String::from_utf8_lossy(&buf).into_owned());
    }
    Ok(plugin)
}

/// `LICENSE`, `license.txt`, `COPYING`, … at any depth.
pub fn is_licence_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let stem = name.split('.').next().unwrap_or_default();
    matches!(stem, "license" | "licence" | "copying" | "eula")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    pub(crate) fn zip_of(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            for (name, body) in entries {
                w.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                w.write_all(body.as_bytes()).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn reads_the_folder_and_its_files() {
        let z = zip_of(&[
            ("toc/toc.php", "<?php\n/*\nPlugin Name: TOC\n*/"),
            ("toc/inc/a.php", "<?php"),
            ("toc/logo.png", "\u{89}PNG"),
            ("toc/LICENSE", "GPL"),
        ]);
        let p = read(&z).unwrap();
        assert_eq!(p.folder.as_deref(), Some("toc"));
        assert!(p.files.contains_key("inc/a.php") && p.files.contains_key("LICENSE"));
        assert_eq!(p.other, ["logo.png"]);
        assert_eq!(p.main().unwrap().0, "toc.php");
    }

    #[test]
    fn refuses_escapes_and_non_plugins() {
        for bad in ["../x.php", "/abs.php", "a\\b.php"] {
            assert!(read(&zip_of(&[(bad, "x")])).is_err(), "{bad}");
        }
        let p = read(&zip_of(&[("x/readme.txt", "hi")])).unwrap();
        assert!(p.main().is_err());
        assert!(read(b"not a zip").is_err());
    }

    #[test]
    fn an_oversized_asset_is_counted_but_oversized_php_refuses() {
        let big = "a".repeat(MAX_FILE as usize + 1);
        let p = read(&zip_of(&[
            ("s/s.php", "<?php\n/*\nPlugin Name: S\n*/"),
            ("s/dist/admin.css", &big),
            ("s/dist/app.js", "x"),
        ]))
        .unwrap();
        assert_eq!(p.other, ["dist/admin.css"]);
        assert!(p.files.contains_key("dist/app.js"));
        assert!(read(&zip_of(&[("s/s.php", &big)])).is_err());
        assert!(read(&zip_of(&[("s/LICENSE.txt", &big)])).is_err());
    }

    #[test]
    fn skipped_assets_still_count_against_the_read_budget() {
        let big = "a".repeat(MAX_FILE as usize + 1);
        let names: Vec<String> = (0..=(MAX_READ / MAX_FILE))
            .map(|i| format!("s/dist/{i}.css"))
            .collect();
        let mut entries = vec![("s/s.php", "<?php\n/*\nPlugin Name: S\n*/")];
        entries.extend(names.iter().map(|n| (n.as_str(), big.as_str())));
        let e = read(&zip_of(&entries)).unwrap_err();
        assert!(e.to_string().contains("uncompressed"), "{e}");
    }
}
