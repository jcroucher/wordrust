//! E00-07: `cms codegen` emits a `site-types` crate that compiles natively and for
//! wasm32-wasip2, and whose own tests (CBOR round trip, typed filters) pass.
mod common;

use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use cms_schema::{codegen, load};

fn out_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/site-types")
}

fn cargo(args: &[&str]) -> (bool, String, f64) {
    let t = Instant::now();
    let home = std::env::var("HOME").unwrap();
    let path = format!(
        "{home}/.cargo/bin:{}",
        std::env::var("PATH").unwrap_or_default()
    );
    let o = Command::new(format!("{home}/.cargo/bin/cargo"))
        .args(args)
        .current_dir(out_dir())
        .env("PATH", path)
        .env("CARGO_TARGET_DIR", out_dir().join("target"))
        .env_remove("RUSTFLAGS")
        .output()
        .expect("cargo");
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stderr).to_string(),
        t.elapsed().as_secs_f64(),
    )
}

#[test]
fn generated_crate_snapshot_and_builds_native_and_wasm() {
    let set = load::load_dir(&common::fixtures().join("v1")).unwrap();
    let files = codegen::generate(&set.types, &out_dir()).unwrap();
    insta::assert_snapshot!("site_types_events_rs", files["src/events.rs"]);

    for (label, args) in [
        ("native test", vec!["test", "-q"]),
        (
            "wasm32-wasip2 build",
            vec!["build", "-q", "--release", "--target", "wasm32-wasip2"],
        ),
        (
            "clippy -D warnings",
            vec!["clippy", "-q", "--", "-D", "warnings"],
        ),
    ] {
        let (ok, err, secs) = cargo(&args);
        println!(
            "{label}: {} in {secs:.1}s",
            if ok { "ok" } else { "FAILED" }
        );
        assert!(ok, "{label} failed:\n{err}");
    }
}
