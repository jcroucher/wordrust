//! E03-06: `cms codegen-ts` emits TypeScript types and field metadata for the
//! admin. The committed `admin/src/generated/types.ts` is exactly the output
//! for the core schemas (the `git diff --exit-code` check), and adding a field
//! changes the output deterministically.
mod common;

use std::path::PathBuf;

use cms_schema::admin;
use cms_schema::load;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn sources(dir: &std::path::Path) -> Vec<(String, String)> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap();
            (p.display().to_string(), text)
        })
        .collect()
}

fn events_sources() -> Vec<(String, String)> {
    let root = repo_root();
    let mut all = sources(&root.join("schemas/core"));
    all.extend(sources(&root.join("examples/modules/events/schemas")));
    all
}

#[test]
fn admin_generated_types_are_the_codegen_output() {
    // Every first-party schema (`schemas/core`, `schemas/commerce`), as
    // `cms codegen-ts` reads them.
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(repo_root().join("schemas"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let all: Vec<(String, String)> = dirs.iter().flat_map(|d| sources(d)).collect();
    let set = load::load_set(&all).unwrap();
    let expected = admin::typescript(&set.types);
    let path = repo_root().join("admin/src/generated/types.ts");
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk == expected,
        "{} is stale: run `cargo run -p cms -- codegen-ts --out admin/src/generated/types.ts`",
        path.display()
    );
}

#[test]
fn events_typescript_snapshot() {
    let set = load::load_set(&events_sources()).unwrap();
    insta::assert_snapshot!("admin_ts_events", admin::typescript(&set.types));
}

#[test]
fn output_does_not_depend_on_load_order() {
    let mut src = events_sources();
    let a = admin::typescript(&load::load_set(&src).unwrap().types);
    src.reverse();
    let b = admin::typescript(&load::load_set(&src).unwrap().types);
    assert_eq!(a, b);
}

/// Adding a field adds exactly its interface line and its metadata entry.
#[test]
fn adding_a_field_changes_the_output_deterministically() {
    let before_src = events_sources();
    let after_src: Vec<(String, String)> = before_src
        .iter()
        .map(|(name, text)| {
            if name.ends_with("events.venue.toml") {
                let text = text.replacen(
                    "[fields]\n",
                    "[fields]\nwheelchair_access = { type = \"bool\", label = \"Step-free access\" }\n",
                    1,
                );
                (name.clone(), text)
            } else {
                (name.clone(), text.clone())
            }
        })
        .collect();
    assert_ne!(before_src, after_src, "fixture edit applied");
    let before = admin::typescript(&load::load_set(&before_src).unwrap().types);
    let after = admin::typescript(&load::load_set(&after_src).unwrap().types);
    let again = admin::typescript(&load::load_set(&after_src).unwrap().types);
    assert_eq!(after, again, "re-running produces no diff");

    let before_lines: Vec<&str> = before.lines().collect();
    let added: Vec<&str> = after
        .lines()
        .filter(|l| !before_lines.contains(l))
        .collect();
    assert!(
        added.contains(&"  wheelchair_access: boolean"),
        "{added:#?}"
    );
    assert!(
        added.contains(&"        \"name\": \"wheelchair_access\","),
        "{added:#?}"
    );
    assert!(
        added.contains(&"        \"label\": \"Step-free access\""),
        "{added:#?}"
    );
    // Nothing else moved: every old line is still there.
    let after_lines: Vec<&str> = after.lines().collect();
    assert!(before_lines.iter().all(|l| after_lines.contains(l)));
}
