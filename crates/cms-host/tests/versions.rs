//! WIT cross-version support (E09-13, ADR-012): a host runs modules built
//! against the current and the previous major side by side. `cms@2` is
//! simulated by `wit-preview-v2/`, so this needs the `wit-v2-preview` feature
//! (the CI cross-version job: `cargo test -p cms-host --features
//! wit-v2-preview --test versions`).
#![cfg(feature = "wit-v2-preview")]

mod common;

use std::sync::Arc;

use cms_core::extension::{Manifest, Outcome};
use cms_host::world::Major;
use cms_host::{LoadError, LoadedModule, WasmRuntime};
use common::*;
use serde_json::{Map, Value, json};

/// `id`'s manifest with its id and contract replaced.
fn manifest_as(id: &str, new_id: &str, contract: &str) -> Manifest {
    let mut m = manifest(id);
    m.id = new_id.into();
    m.contract = contract.into();
    m
}

#[tokio::test]
async fn a_cms1_module_runs_next_to_a_cms2_module_on_one_host() {
    let site = site("versions_mixed").await;
    let mut rt = WasmRuntime::new(&Default::default(), "test-release").unwrap();
    let v1 = LoadedModule::load(rt.engine(), manifest("hostile"), &wasm("hostile"), None).unwrap();
    let v2 = LoadedModule::load(
        rt.engine(),
        manifest_as("hostile", "hostile_v2", "cms@2"),
        &wasm_v2("hostile"),
        None,
    )
    .unwrap();
    assert_eq!(v1.pre.major(), Major::V1);
    assert_eq!(v2.pre.major(), Major::V2);
    rt.add(v1).unwrap();
    rt.add(v2).unwrap();

    for module in ["hostile", "hostile_v2"] {
        // A command with a transaction, its typed error, a trap and the host
        // still serving afterwards: the whole call path, per major.
        let out = command(
            &rt,
            &site.state,
            module,
            "hostile.echo@1",
            json!({ "text": module }),
            None,
        )
        .await;
        match out {
            Outcome::Ok(bytes) => assert_eq!(decode::<Value>(&bytes), json!({ "text": module })),
            other => panic!("{module}: {other:?}"),
        }
        let out = command(
            &rt,
            &site.state,
            module,
            "hostile.write-then-fail@1",
            json!({}),
            None,
        )
        .await;
        assert!(
            matches!(out, Outcome::GuestError { .. }),
            "{module}: {out:?}"
        );
        let out = command(&rt, &site.state, module, "hostile.trap@1", json!({}), None).await;
        assert!(matches!(out, Outcome::Trap { .. }), "{module}: {out:?}");
        let out = command(
            &rt,
            &site.state,
            module,
            "hostile.echo@1",
            json!({ "text": "again" }),
            None,
        )
        .await;
        assert!(matches!(out, Outcome::Ok(_)), "{module}: {out:?}");
    }
    assert_eq!(
        count(&site.state, "SELECT count(*) FROM obj_events_event").await,
        0,
        "both rolled back their failed writes"
    );
}

#[tokio::test]
async fn a_cms2_interceptor_runs_inside_a_core_save() {
    let site = site("versions_intercept").await;
    let mut rt = WasmRuntime::new(&Default::default(), "test-release").unwrap();
    let m = LoadedModule::load(
        rt.engine(),
        manifest_as("guard", "guard", "cms@2"),
        &wasm_v2("guard"),
        None,
    )
    .unwrap();
    rt.add(m).unwrap();
    // The registry accepts `cms@2` in this build.
    site.state
        .install_runtime(Arc::new(rt))
        .expect("the registry builds");
    let Value::Object(input) = json!({
        "title": "A VETO party",
        "starts_at": "2027-01-15T09:30:00Z",
        "status": "draft",
    }) else {
        unreachable!()
    };
    let input: Map<String, Value> = input;
    let err = cms_core::objects::create(&site.state, &site.admin, "events.event", &input)
        .await
        .unwrap_err();
    assert_eq!(err.code, "title_banned");
}

#[test]
fn a_component_must_match_the_major_its_manifest_names() {
    let rt = WasmRuntime::new(&Default::default(), "test-release").unwrap();
    // Built against cms@2, declared cms@1 (and the other way round).
    for (wasm, contract) in [(wasm_v2("hostile"), "cms@1"), (wasm("hostile"), "cms@2")] {
        let m = manifest_as("hostile", "hostile", contract);
        let Err(e) = LoadedModule::load(rt.engine(), m, &wasm, None) else {
            panic!("a {contract} manifest on the other major's component must not load");
        };
        assert!(
            matches!(e, LoadError::Compile { .. }) && e.to_string().contains(contract),
            "{e}"
        );
    }
    // A major this host doesn't run.
    let Err(e) = LoadedModule::load(
        rt.engine(),
        manifest_as("hostile", "hostile", "cms@3"),
        &wasm("hostile"),
        None,
    ) else {
        panic!("cms@3 must not load");
    };
    assert!(e.to_string().contains("isn't supported"), "{e}");
}
