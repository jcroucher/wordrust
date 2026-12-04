//! E00-05: Cranelift compile time for large components, and RSS per live instance.
//! Usage: measure <component.wasm>...   (RSS uses the fixture guest)

use std::sync::Arc;
use std::time::Instant;

use s1_host::*;
use wasmtime::Store;
use wasmtime::component::{Component, Resource};

fn rss_kib() -> u64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    const LIVE: usize = 1000;
    let engine = engine(LIVE as u32 + 16).unwrap();

    println!("| Component | Size KB | Cranelift compile (cold, parallel) ms |");
    println!("|---|---|---|");
    for path in std::env::args().skip(1) {
        let wasm = std::fs::read(&path).unwrap();
        // Fresh engine per run so no in-memory caching helps; the disk cache is not enabled.
        let e = s1_host::engine(4).unwrap();
        let t = Instant::now();
        Component::new(&e, &wasm).unwrap();
        println!(
            "| {} | {} | {:.0} |",
            path.rsplit('/').next().unwrap(),
            wasm.len() / 1024,
            t.elapsed().as_secs_f64() * 1e3
        );
    }

    let wasm = std::fs::read(format!(
        "{}/../target/wasm32-wasip2/release/fixture.wasm",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let module = LoadedModule::load(&engine, &wasm, &Capabilities::default()).unwrap();
    let db = Arc::new(MemDb::default());
    let before = rss_kib();
    let mut live = Vec::with_capacity(LIVE);
    for _ in 0..LIVE {
        let mut store = Store::new(&engine, HostState::new());
        store.set_epoch_deadline(u64::MAX / 2);
        let tx = store
            .data_mut()
            .table
            .push(TxRes {
                backend: TxBackend::Mem {
                    db: db.clone(),
                    pending: vec![],
                },
                read_only: false,
            })
            .unwrap();
        let inst = module.pre.instantiate_async(&mut store).await.unwrap();
        // One call so the guest touches its stack and heap like a real invocation.
        inst.cms_guest_handlers()
            .call_run_command(
                &mut store,
                &invocation(),
                "echo",
                &vec![1u8; 4096],
                Resource::new_borrow(tx.rep()),
            )
            .await
            .unwrap()
            .unwrap();
        live.push((store, inst));
    }
    let after = rss_kib();
    println!(
        "\nRSS: {before} KiB before, {after} KiB with {LIVE} live instances = {:.0} KiB per instance",
        (after - before) as f64 / LIVE as f64
    );
    drop(live);
}
