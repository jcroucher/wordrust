//! E00-07 / E03-05: `cms codegen` emits a `site-types` crate against the real
//! `cms-sdk` that compiles natively and for wasm32-wasip2 and passes clippy,
//! and `examples/site-types` is exactly its output for the example schemas.
mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use cms_schema::codegen::{self, Options};
use cms_schema::load;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// Outside the workspace: `crates/*` would otherwise pick it up as a member.
fn scratch() -> PathBuf {
    std::env::temp_dir().join("cms-schema-test")
}

/// The workspace's pinned channel. The crate is built outside the workspace, so
/// rustup wouldn't see `rust-toolchain.toml` and would fall back to its default
/// toolchain, which may lack the wasm32-wasip2 target.
fn toolchain() -> String {
    let text = std::fs::read_to_string(repo_root().join("rust-toolchain.toml")).unwrap();
    text.lines()
        .find_map(|l| l.trim().strip_prefix("channel"))
        .and_then(|rest| rest.split('"').nth(1))
        .expect("rust-toolchain.toml has a channel")
        .to_string()
}

fn cargo(dir: &Path, args: &[&str]) -> (bool, String, f64) {
    let t = Instant::now();
    let home = std::env::var("HOME").unwrap();
    let path = format!(
        "{home}/.cargo/bin:{}",
        std::env::var("PATH").unwrap_or_default()
    );
    // The cargo running this test (rustup's, wherever it's installed).
    let o = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(args)
        .current_dir(dir)
        .env("PATH", path)
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .env("RUSTUP_TOOLCHAIN", toolchain())
        .env_remove("RUSTFLAGS")
        .output()
        .expect("cargo");
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stderr).to_string(),
        t.elapsed().as_secs_f64(),
    )
}

/// What a module would do with the generated types: CBOR round trip through
/// the SDK codec, and typed filters that only accept the field's value type.
const ROUND_TRIP: &str = r#"use site_types::events::{Event, Venue, VenueKind, event};
use site_types::sdk::{self, Ref, Status};

#[test]
fn cbor_round_trip_and_typed_filters() {
    let e = Event {
        title: "Meetup".into(),
        status: Status::Published,
        venue: Some(Ref::<Venue>::new("v1")),
        tags: vec!["t1".into()],
        ..Default::default()
    };
    let back: Event = sdk::decode(&sdk::encode(&e)).unwrap();
    assert_eq!(back, e);
    let f = event::starts_at.gte(1_760_000_000_000);
    assert_eq!((f.field, f.op), ("starts_at", "gte"));
    let v = event::venue.eq(Ref::new("v1"));
    assert_eq!(v.value.id, "v1");
    assert_eq!(VenueKind::default(), VenueKind::Indoor);
    assert_eq!(<Event as sdk::Object>::TYPE_ID, "events.event");
}
"#;

#[test]
fn generated_crate_snapshot_and_builds_native_and_wasm() {
    let set = load::load_dir(&common::fixtures().join("v1")).unwrap();
    let root = scratch();
    let out = root.join("site-types");
    let _ = std::fs::remove_dir_all(&out);
    let sdk = repo_root().join("crates/cms-sdk").display().to_string();
    let files = codegen::generate(&set.types, &out, &Options { sdk_path: sdk }).unwrap();
    insta::assert_snapshot!("site_types_events_rs", files["src/events.rs"]);
    assert_eq!(
        files.keys().collect::<Vec<_>>(),
        ["Cargo.toml", "src/events.rs", "src/lib.rs"],
        "core types and taxonomies aren't emitted"
    );
    // A site workspace around it, as in a site repo.
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver = \"3\"\nmembers = [\"site-types\"]\n",
    )
    .unwrap();
    std::fs::create_dir_all(out.join("tests")).unwrap();
    std::fs::write(out.join("tests/round_trip.rs"), ROUND_TRIP).unwrap();

    for (label, args) in [
        ("native test", vec!["test", "-q"]),
        (
            "wasm32-wasip2 build",
            vec!["build", "-q", "--release", "--target", "wasm32-wasip2"],
        ),
        (
            "clippy -D warnings",
            vec!["clippy", "-q", "--all-targets", "--", "-D", "warnings"],
        ),
        ("rustfmt", vec!["fmt", "--check"]),
    ] {
        let (ok, err, secs) = cargo(&root, &args);
        println!(
            "{label}: {} in {secs:.1}s",
            if ok { "ok" } else { "FAILED" }
        );
        assert!(ok, "{label} failed:\n{err}");
    }
}

/// The platform's own schemas (`schemas/`: core and commerce) generate a
/// crate that builds: every site gets the commerce types, with their media
/// and term fields.
#[test]
fn the_platform_schemas_generate_a_crate_that_builds() {
    let set = load::load_dir(&repo_root().join("schemas")).unwrap();
    let root = std::env::temp_dir().join("cms-schema-test-platform");
    let out = root.join("site-types");
    let _ = std::fs::remove_dir_all(&out);
    let sdk = repo_root().join("crates/cms-sdk").display().to_string();
    let files = codegen::generate(&set.types, &out, &Options { sdk_path: sdk }).unwrap();
    assert!(files["src/commerce.rs"].contains("sdk::Ref<sdk::Media>"));
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver = \"3\"\nmembers = [\"site-types\"]\n",
    )
    .unwrap();
    let (ok, err, _) = cargo(
        &root,
        &["clippy", "-q", "--all-targets", "--", "-D", "warnings"],
    );
    assert!(ok, "the platform's site-types don't build:\n{err}");
}

/// The `git diff --exit-code` check of E03-05: regenerating the example
/// site's types changes nothing.
#[test]
fn examples_site_types_is_the_codegen_output() {
    let root = repo_root();
    let mut sources = Vec::new();
    let mut dirs = vec![root.join("schemas")];
    for m in std::fs::read_dir(root.join("examples/modules")).unwrap() {
        dirs.push(m.unwrap().path().join("schemas"));
    }
    for dir in dirs.iter().filter(|d| d.is_dir()) {
        let mut paths = Vec::new();
        collect(dir, &mut paths);
        paths.sort();
        for p in paths {
            sources.push((
                p.display().to_string(),
                std::fs::read_to_string(&p).unwrap(),
            ));
        }
    }
    let set = load::load_set(&sources).unwrap();
    let options = Options {
        sdk_path: "../../crates/cms-sdk".into(),
    };
    let files = codegen::files(&set.types, &options);
    let dir = root.join("examples/site-types");
    let on_disk: BTreeMap<String, String> = ["Cargo.toml", "src/lib.rs"]
        .into_iter()
        .map(String::from)
        .chain(
            std::fs::read_dir(dir.join("src"))
                .unwrap()
                .map(|e| format!("src/{}", e.unwrap().file_name().to_string_lossy())),
        )
        .map(|rel| {
            let text = std::fs::read_to_string(dir.join(&rel)).unwrap();
            (rel, text)
        })
        .collect();
    for (rel, text) in &files {
        assert_eq!(
            on_disk.get(rel),
            Some(text),
            "examples/site-types/{rel} differs from `cms codegen` output"
        );
    }
    assert_eq!(
        on_disk.keys().collect::<Vec<_>>(),
        files.keys().collect::<Vec<_>>()
    );
    assert!(codegen::stale_files(&dir, &files).unwrap().is_empty());
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|x| x == "toml") {
            out.push(p);
        }
    }
}
