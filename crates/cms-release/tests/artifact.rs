//! Artifact assembly, sealing and verification (E10-01).

use std::fs;
use std::path::{Path, PathBuf};

use cms_release::{
    ArtifactInputs, ModuleInput, ReleaseError, assemble, install, read_lock, seal, verify,
    verify_unsigned,
};

const KEY: &[u8] = b"deployer key for tests, 32 bytes";
const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A module source dir (the events example's manifest and schemas) and a fake
/// component: assembly doesn't look inside the wasm.
fn inputs(tmp: &Path) -> ArtifactInputs {
    let wasm = tmp.join("events.wasm");
    fs::write(&wasm, b"\0asm fake component").unwrap();
    ArtifactInputs {
        commit: COMMIT.into(),
        modules: vec![ModuleInput {
            dir: root().join("examples/modules/events"),
            wasm,
        }],
        schemas_dir: None,
        theme_dir: Some(root().join("themes/default")),
        registry_json: Some(b"{\"contracts\":[]}\n".to_vec()),
    }
}

#[test]
fn assembling_twice_gives_an_identical_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let src = inputs(tmp.path());
    let a = assemble(&src, &tmp.path().join("a")).unwrap();
    let b = assemble(&src, &tmp.path().join("b")).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.artifact_hash(), b.artifact_hash());
    assert_eq!(
        fs::read(tmp.path().join("a/manifest.json")).unwrap(),
        fs::read(tmp.path().join("b/manifest.json")).unwrap()
    );
    assert_eq!(a.modules[0].id, "events");
    assert!(a.files.contains_key("modules/events/events.wasm"));
    assert!(a.files.contains_key("modules/events/module.toml"));
    assert!(
        a.files
            .contains_key("modules/events/schemas/events.event.toml")
    );
    assert!(a.files.contains_key("theme/theme.toml"));
    assert!(a.files.contains_key("migrations.lock"));
    let lock = read_lock(&tmp.path().join("a")).unwrap();
    let ids: Vec<_> = lock.types.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["events.event", "events.rsvp", "events.venue"]);
}

#[test]
fn a_sealed_artifact_verifies_and_a_tampered_one_does_not() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("a");
    let built = assemble(&inputs(tmp.path()), &dir).unwrap();
    // Unsealed: hashes are fine, the signature is missing.
    verify_unsigned(&dir).unwrap();
    assert!(matches!(verify(&dir, KEY), Err(ReleaseError::Signature)));
    let sealed = seal(&dir, KEY).unwrap();
    assert_eq!(sealed, built);
    assert_eq!(verify(&dir, KEY).unwrap(), built);
    // Another key (a builder signing its own artifact) is refused.
    assert!(matches!(
        verify(&dir, b"some other key"),
        Err(ReleaseError::Signature)
    ));

    // A changed file.
    let wasm = dir.join("modules/events/events.wasm");
    fs::write(&wasm, b"\0asm evil").unwrap();
    assert!(
        matches!(verify(&dir, KEY), Err(ReleaseError::Tampered(p)) if p == "modules/events/events.wasm")
    );
    fs::write(&wasm, b"\0asm fake component").unwrap();
    verify(&dir, KEY).unwrap();

    // An added file.
    fs::write(dir.join("theme/extra.js"), b"alert(1)").unwrap();
    assert!(matches!(verify(&dir, KEY), Err(ReleaseError::Unlisted(_))));
    fs::remove_file(dir.join("theme/extra.js")).unwrap();

    // A removed file.
    fs::remove_file(dir.join("registry.json")).unwrap();
    assert!(matches!(verify(&dir, KEY), Err(ReleaseError::Missing(_))));
    fs::write(dir.join("registry.json"), b"{\"contracts\":[]}\n").unwrap();

    // An edited manifest (to cover a changed file) breaks the signature.
    let manifest = fs::read_to_string(dir.join("manifest.json")).unwrap();
    fs::write(
        dir.join("manifest.json"),
        manifest.replace("\"version\": \"1.4.0\"", "\"version\": \"1.4.1\""),
    )
    .unwrap();
    assert!(matches!(verify(&dir, KEY), Err(ReleaseError::Signature)));
}

#[test]
fn install_copies_seals_and_refuses_a_different_artifact_for_the_same_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("build");
    let built = assemble(&inputs(tmp.path()), &src).unwrap();
    let releases = tmp.path().join("releases");
    let (m, dest) = install(&src, &releases, KEY).unwrap();
    assert_eq!(m, built);
    assert_eq!(dest, releases.join(COMMIT));
    verify(&dest, KEY).unwrap();
    // Idempotent.
    let (again, _) = install(&src, &releases, KEY).unwrap();
    assert_eq!(again, built);

    // Same commit, different content.
    let other = tmp.path().join("other-build");
    let mut changed = inputs(tmp.path());
    changed.registry_json = Some(b"{\"contracts\":[1]}\n".to_vec());
    assemble(&changed, &other).unwrap();
    assert!(matches!(
        install(&other, &releases, KEY),
        Err(ReleaseError::Conflict { .. })
    ));
}

#[test]
fn bad_inputs_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let mut src = inputs(tmp.path());
    src.commit = "../../etc".into();
    assert!(matches!(
        assemble(&src, &tmp.path().join("x")),
        Err(ReleaseError::Input(_))
    ));

    let mut twice = inputs(tmp.path());
    twice.modules.push(twice.modules[0].clone());
    assert!(matches!(
        assemble(&twice, &tmp.path().join("y")),
        Err(ReleaseError::Input(m)) if m.contains("two modules")
    ));
    assert!(
        !tmp.path().join("y").exists(),
        "no partial artifact is left"
    );

    let out = tmp.path().join("z");
    fs::create_dir(&out).unwrap();
    assert!(matches!(
        assemble(&inputs(tmp.path()), &out),
        Err(ReleaseError::Exists(_))
    ));
}

#[cfg(unix)]
#[test]
fn symbolic_links_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let theme = tmp.path().join("theme");
    fs::create_dir(&theme).unwrap();
    fs::write(theme.join("theme.toml"), "id = \"t\"\n").unwrap();
    std::os::unix::fs::symlink("/etc/passwd", theme.join("passwd")).unwrap();
    let mut src = inputs(tmp.path());
    src.theme_dir = Some(theme);
    assert!(matches!(
        assemble(&src, &tmp.path().join("out")),
        Err(ReleaseError::Symlink(_))
    ));
}

#[cfg(unix)]
#[test]
fn a_symlinked_source_directory_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let theme = tmp.path().join("theme");
    std::os::unix::fs::symlink(root().join("themes/default"), &theme).unwrap();
    let mut src = inputs(tmp.path());
    src.theme_dir = Some(theme);
    assert!(matches!(
        assemble(&src, &tmp.path().join("out")),
        Err(ReleaseError::Symlink(_))
    ));
}
