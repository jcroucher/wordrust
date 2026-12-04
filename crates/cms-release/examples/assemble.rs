//! Assembles an artifact by hand (the builder does this in production):
//!
//! ```sh
//! cargo run -p cms-release --example assemble -- <out-dir> <commit> \
//!     [--module <module-dir>=<wasm>]... [--schemas <dir>] [--theme <dir>]
//! ```

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage =
        "usage: assemble <out-dir> <commit> [--module DIR=WASM]... [--schemas DIR] [--theme DIR]";
    let out = PathBuf::from(args.next().ok_or(usage)?);
    let mut inputs = cms_release::ArtifactInputs {
        commit: args.next().ok_or(usage)?,
        ..Default::default()
    };
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(usage)?;
        match flag.as_str() {
            "--module" => {
                let (dir, wasm) = value.split_once('=').ok_or(usage)?;
                inputs.modules.push(cms_release::ModuleInput {
                    dir: dir.into(),
                    wasm: wasm.into(),
                });
            }
            "--schemas" => inputs.schemas_dir = Some(value.into()),
            "--theme" => inputs.theme_dir = Some(value.into()),
            _ => return Err(usage.into()),
        }
    }
    let manifest = cms_release::assemble(&inputs, &out)?;
    println!("{} {}", manifest.commit, manifest.artifact_hash());
    Ok(())
}
