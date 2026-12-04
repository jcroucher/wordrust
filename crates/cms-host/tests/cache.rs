//! The `.cwasm` cache (E09-11): reuse what this host compiled, and refuse
//! anything it didn't write.

mod common;

use cms_host::cache::{CwasmCache, Source};
use cms_host::{LoadedModule, WasmRuntime};
use common::*;

fn cache_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "cwasm"))
        .collect()
}

#[test]
fn compiles_once_then_loads_from_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = CwasmCache::open(
        tmp.path().join("cwasm"),
        &tmp.path().join("secrets/cwasm.key"),
    )
    .unwrap();
    let rt = WasmRuntime::new(&Default::default(), "r").unwrap();
    let first = LoadedModule::load(
        rt.engine(),
        manifest("events"),
        &wasm("events"),
        Some(&cache),
    )
    .unwrap();
    assert_eq!(first.source, Source::Compiled);
    let second = LoadedModule::load(
        rt.engine(),
        manifest("events"),
        &wasm("events"),
        Some(&cache),
    )
    .unwrap();
    assert_eq!(second.source, Source::Cached);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(tmp.path().join("secrets/cwasm.key"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn a_tampered_cache_file_is_never_loaded() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("cwasm");
    let key = tmp.path().join("secrets/cwasm.key");
    let cache = CwasmCache::open(&dir, &key).unwrap();
    let rt = WasmRuntime::new(&Default::default(), "r").unwrap();
    LoadedModule::load(
        rt.engine(),
        manifest("events"),
        &wasm("events"),
        Some(&cache),
    )
    .unwrap();
    let files = cache_files(&dir);
    assert_eq!(files.len(), 1);
    // Flip one byte of the compiled code (after the 32-byte tag).
    let mut bytes = std::fs::read(&files[0]).unwrap();
    let i = bytes.len() / 2;
    bytes[i] ^= 0xff;
    std::fs::write(&files[0], &bytes).unwrap();
    let m = LoadedModule::load(
        rt.engine(),
        manifest("events"),
        &wasm("events"),
        Some(&cache),
    )
    .unwrap();
    assert_eq!(m.source, Source::Recompiled);
    // The replacement verifies again.
    let m = LoadedModule::load(
        rt.engine(),
        manifest("events"),
        &wasm("events"),
        Some(&cache),
    )
    .unwrap();
    assert_eq!(m.source, Source::Cached);
}

#[test]
fn a_cache_file_from_another_key_is_never_loaded() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("cwasm");
    let rt = WasmRuntime::new(&Default::default(), "r").unwrap();
    let ours = CwasmCache::open(&dir, &tmp.path().join("a.key")).unwrap();
    LoadedModule::load(
        rt.engine(),
        manifest("events"),
        &wasm("events"),
        Some(&ours),
    )
    .unwrap();
    // Same directory, different key: as if someone else wrote the file.
    let theirs = CwasmCache::open(&dir, &tmp.path().join("b.key")).unwrap();
    let m = LoadedModule::load(
        rt.engine(),
        manifest("events"),
        &wasm("events"),
        Some(&theirs),
    )
    .unwrap();
    assert_eq!(m.source, Source::Recompiled);
}

#[test]
fn load_dir_reads_module_toml_and_wasm() {
    let tmp = tempfile::tempdir().unwrap();
    for id in ["events", "hostile"] {
        let d = tmp.path().join(id);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("module.toml"), manifest_text(id)).unwrap();
        std::fs::write(d.join(format!("{id}.wasm")), wasm(id)).unwrap();
    }
    let rt = WasmRuntime::load_dir(tmp.path(), None, "r").unwrap();
    assert!(rt.module("events").is_some());
    assert!(rt.module("hostile").is_some());
}
