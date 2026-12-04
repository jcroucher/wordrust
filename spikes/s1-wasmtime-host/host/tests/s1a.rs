//! E00-02 acceptance tests against the fixture guest (in-memory tx backend).

use std::sync::Arc;
use std::time::Instant;

use s1_host::*;

fn fixture_wasm() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../target/wasm32-wasip2/release/fixture.wasm"
    );
    std::fs::read(path).expect("build the guest first: ./run.sh guests")
}

fn all_caps() -> Capabilities {
    Capabilities {
        email: true,
        jobs: true,
        http: true,
    }
}

fn mem(db: &Arc<MemDb>) -> TxBackend {
    TxBackend::Mem {
        db: db.clone(),
        pending: Vec::new(),
    }
}

#[tokio::test]
async fn echo_round_trips_payload() {
    let engine = engine(16).unwrap();
    let module = LoadedModule::load(&engine, &fixture_wasm(), &all_caps()).unwrap();
    let db = Arc::new(MemDb::default());
    let payload = vec![7u8; 50 * 1024];
    match invoke(&engine, &module, "echo", &payload, mem(&db), 100)
        .await
        .unwrap()
    {
        Outcome::Ok(out) => assert_eq!(out, payload),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn epoch_deadline_stops_infinite_loop_and_host_keeps_serving() {
    let engine = engine(16).unwrap();
    let _ticker = EpochTicker::start(&engine);
    let module = LoadedModule::load(&engine, &fixture_wasm(), &all_caps()).unwrap();
    let db = Arc::new(MemDb::default());

    let started = Instant::now();
    let outcome = invoke(&engine, &module, "spin", b"", mem(&db), 5)
        .await
        .unwrap();
    let elapsed = started.elapsed();
    assert!(
        matches!(outcome, Outcome::Trap(_)),
        "spin must trap, got {outcome:?}"
    );
    assert!(elapsed.as_millis() < 100, "deadline took {elapsed:?}");

    // The same engine and module keep serving after the trap.
    match invoke(&engine, &module, "echo", b"still alive", mem(&db), 100)
        .await
        .unwrap()
    {
        Outcome::Ok(out) => assert_eq!(out, b"still alive"),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn guest_panic_is_a_trap_and_rolls_back() {
    let engine = engine(16).unwrap();
    let module = LoadedModule::load(&engine, &fixture_wasm(), &all_caps()).unwrap();
    let db = Arc::new(MemDb::default());
    let outcome = invoke(&engine, &module, "trap", b"", mem(&db), 100)
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Trap(_)));
    assert_eq!(db.len(), 0);
}

#[tokio::test]
async fn mem_tx_commits_on_ok_and_rolls_back_on_error() {
    let engine = engine(16).unwrap();
    let module = LoadedModule::load(&engine, &fixture_wasm(), &all_caps()).unwrap();
    let db = Arc::new(MemDb::default());

    let outcome = invoke(&engine, &module, "create-then-fail", b"{}", mem(&db), 100)
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::GuestError(ref e) if e.code == "validation-failed"));
    assert_eq!(db.len(), 0, "rollback must discard the create");

    let outcome = invoke(&engine, &module, "create", b"{}", mem(&db), 100)
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Ok(_)), "got {outcome:?}");
    assert_eq!(db.len(), 1);
}

/// Records which imports the component actually declares. wit-component drops
/// unused world imports, which matters for capability gating (see verdict).
#[test]
fn report_component_imports() {
    let engine = engine(16).unwrap();
    let component = wasmtime::component::Component::new(&engine, &fixture_wasm()).unwrap();
    let ty = component.component_type();
    let imports: Vec<_> = ty
        .imports(&engine)
        .map(|(name, _)| name.to_string())
        .collect();
    println!("fixture imports: {imports:#?}");
    assert!(imports.iter().any(|i| i.starts_with("cms:host/objects")));
}

/// A module whose component imports an interface it did not declare must fail
/// to link (`instantiate_pre`), not at call time.
#[test]
fn undeclared_capability_fails_to_link() {
    let engine = engine(16).unwrap();
    let wasm = fixture_wasm();
    let component = wasmtime::component::Component::new(&engine, &wasm).unwrap();
    let imports: Vec<String> = component
        .component_type()
        .imports(&engine)
        .map(|(n, _)| n.to_string())
        .collect();
    let none = Capabilities::default();
    let result = LoadedModule::load(&engine, &wasm, &none);
    let gated = ["cms:host/email", "cms:host/jobs", "cms:host/http-egress"];
    if imports
        .iter()
        .any(|i| gated.iter().any(|g| i.starts_with(g)))
    {
        let err = result
            .err()
            .expect("linking must fail without the capability");
        println!("link error: {err:#}");
    } else {
        assert!(
            result.is_ok(),
            "fixture imports no gated interface, so linking succeeds"
        );
    }
}

fn mailer_wasm() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../target/wasm32-wasip2/release/mailer.wasm"
    );
    std::fs::read(path).expect("build the guest first: ./run.sh guests")
}

#[tokio::test]
async fn email_import_requires_email_capability() {
    let engine = engine(16).unwrap();
    let wasm = mailer_wasm();

    let err = LoadedModule::load(&engine, &wasm, &Capabilities::default())
        .err()
        .expect("linking must fail without email:send");
    let msg = format!("{err:#}");
    println!("link error without capability: {msg}");
    assert!(
        msg.contains("cms:host/email"),
        "error should name the missing import: {msg}"
    );

    let caps = Capabilities {
        email: true,
        ..Default::default()
    };
    let module = LoadedModule::load(&engine, &wasm, &caps).unwrap();
    let db = Arc::new(MemDb::default());
    let outcome = invoke(&engine, &module, "notify", b"{}", mem(&db), 100)
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Ok(_)), "got {outcome:?}");
}
