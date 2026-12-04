//! Oracle goldens (E16c-10):
//!
//! - `goldens normalise <raw-dir> <out-dir>`: each `<id>.json` normalised.
//! - `goldens same <dir> <dir>…`: whether the normalised goldens of each
//!   directory are the same (exits 1, listing the differences, when not).
use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, bail};
use serde_json::Value;

fn read(dir: &Path) -> anyhow::Result<BTreeMap<String, Value>> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let p = e?.path();
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        // A module's goldens directory also holds its setup and waivers.
        if p.extension().is_some_and(|x| x == "json")
            && !matches!(name.as_ref(), "setup.json" | "waivers.json")
        {
            let v: Value = serde_json::from_slice(&std::fs::read(&p)?)
                .with_context(|| format!("parsing {}", p.display()))?;
            out.insert(
                p.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                cms_plugconv::goldens::normalise(&v),
            );
        }
    }
    Ok(out)
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("normalise") if args.len() == 3 => {
            std::fs::create_dir_all(&args[2])?;
            for (name, v) in read(Path::new(&args[1]))? {
                std::fs::write(
                    Path::new(&args[2]).join(&name),
                    serde_json::to_string_pretty(&v)? + "\n",
                )?;
            }
            Ok(())
        }
        Some("same") if args.len() >= 3 => {
            let first = read(Path::new(&args[1]))?;
            let mut differ = Vec::new();
            for dir in &args[2..] {
                let other = read(Path::new(dir))?;
                if other.keys().ne(first.keys()) {
                    differ.push(format!("{dir}: other scenarios"));
                }
                for (name, v) in &first {
                    if other.get(name) != Some(v) {
                        differ.push(format!("{dir}/{name} differs from {}/{name}", args[1]));
                    }
                }
            }
            if differ.is_empty() {
                println!(
                    "{} goldens, the same in {} runs",
                    first.len(),
                    args.len() - 1
                );
                Ok(())
            } else {
                bail!("{}", differ.join("\n"))
            }
        }
        _ => bail!("usage: goldens normalise <raw-dir> <out-dir> | goldens same <dir> <dir>…"),
    }
}
