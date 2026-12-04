//! Splits one invocation into phases to find where the time goes.
use hdrhistogram::Histogram;
use s1_host::*;
use std::time::Instant;
use wasmtime::Store;
use wasmtime::component::Resource;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let engine = engine(64).unwrap();
    let _ticker = EpochTicker::start(&engine);
    let wasm = std::fs::read(format!(
        "{}/../target/wasm32-wasip2/release/fixture.wasm",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let module = LoadedModule::load(
        &engine,
        &wasm,
        &Capabilities {
            email: true,
            jobs: true,
            http: true,
        },
    )
    .unwrap();
    let mut hs: Vec<Histogram<u64>> = (0..4).map(|_| Histogram::new(3).unwrap()).collect();
    let db = std::sync::Arc::new(MemDb::default());
    for i in 0..51_000 {
        let t0 = Instant::now();
        let mut store = Store::new(&engine, HostState::new());
        store.set_epoch_deadline(1000);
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
        let t1 = Instant::now();
        let inst = module.pre.instantiate_async(&mut store).await.unwrap();
        let t2 = Instant::now();
        inst.cms_guest_handlers()
            .call_run_command(
                &mut store,
                &invocation(),
                "echo",
                &b"ping".to_vec(),
                Resource::new_borrow(tx.rep()),
            )
            .await
            .unwrap()
            .unwrap();
        let t3 = Instant::now();
        drop(store);
        let t4 = Instant::now();
        if i >= 1000 {
            for (h, d) in hs.iter_mut().zip([t1 - t0, t2 - t1, t3 - t2, t4 - t3]) {
                h.record(d.as_nanos() as u64).unwrap();
            }
        }
    }
    for (name, h) in ["store+wasi ctx", "instantiate", "call", "drop store"]
        .iter()
        .zip(&hs)
    {
        println!(
            "{name:>15}: p50 {:>7.1} µs  p99 {:>7.1} µs",
            h.value_at_quantile(0.5) as f64 / 1e3,
            h.value_at_quantile(0.99) as f64 / 1e3
        );
    }
}
