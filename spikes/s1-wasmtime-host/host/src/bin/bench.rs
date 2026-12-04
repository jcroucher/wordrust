//! S1 bench: per-invocation cost (fresh Store + instantiate from InstancePre + call + tx finish).
//! Prints a Markdown table; numbers go into the S1 verdict.

use std::sync::Arc;
use std::time::Instant;

use hdrhistogram::Histogram;
use s1_host::*;

const ITERS: usize = 100_000;

fn wasm(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/../target/wasm32-wasip2/release/{name}.wasm",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("run ./run.sh guests first")
}

fn row(label: &str, h: &Histogram<u64>) {
    println!(
        "| {label} | {} | {:.1} | {:.1} | {:.1} | {:.1} |",
        h.len(),
        h.value_at_quantile(0.50) as f64 / 1000.0,
        h.value_at_quantile(0.99) as f64 / 1000.0,
        h.value_at_quantile(0.999) as f64 / 1000.0,
        h.max() as f64 / 1000.0,
    );
}

async fn sequential(
    engine: &wasmtime::Engine,
    module: &LoadedModule,
    payload: &[u8],
) -> Histogram<u64> {
    let db = Arc::new(MemDb::default());
    let mut h = Histogram::<u64>::new(3).unwrap();
    for i in 0..ITERS + 1000 {
        let t = Instant::now();
        let out = invoke(
            engine,
            module,
            "echo",
            payload,
            TxBackend::Mem {
                db: db.clone(),
                pending: Vec::new(),
            },
            1000,
        )
        .await
        .unwrap();
        let ns = t.elapsed().as_nanos() as u64;
        assert!(matches!(out, Outcome::Ok(ref o) if o.len() == payload.len()));
        if i >= 1000 {
            h.record(ns).unwrap(); // first 1000 are warm-up
        }
    }
    h
}

async fn concurrent(
    engine: &wasmtime::Engine,
    module: &LoadedModule,
    tasks: usize,
) -> (Histogram<u64>, f64) {
    let per_task = ITERS / tasks;
    let started = Instant::now();
    let mut handles = Vec::new();
    for _ in 0..tasks {
        let (engine, module) = (engine.clone(), module.clone());
        handles.push(tokio::spawn(async move {
            let db = Arc::new(MemDb::default());
            let mut h = Histogram::<u64>::new(3).unwrap();
            for _ in 0..per_task {
                let t = Instant::now();
                invoke(
                    &engine,
                    &module,
                    "echo",
                    b"ping",
                    TxBackend::Mem {
                        db: db.clone(),
                        pending: Vec::new(),
                    },
                    1000,
                )
                .await
                .unwrap();
                h.record(t.elapsed().as_nanos() as u64).unwrap();
            }
            h
        }));
    }
    let mut total = Histogram::<u64>::new(3).unwrap();
    for h in handles {
        total.add(h.await.unwrap()).unwrap();
    }
    let rate = total.len() as f64 / started.elapsed().as_secs_f64();
    (total, rate)
}

#[tokio::main]
async fn main() {
    let engine = engine(256).unwrap();
    let _ticker = EpochTicker::start(&engine);
    let fixture = wasm("fixture");

    let t = Instant::now();
    let caps = Capabilities {
        email: true,
        jobs: true,
        http: true,
    };
    let module = LoadedModule::load(&engine, &fixture, &caps).unwrap();
    let load_ms = t.elapsed().as_secs_f64() * 1000.0;

    println!(
        "Wasmtime 48.0.5, {} logical CPUs, fixture.wasm {} KB",
        std::thread::available_parallelism().unwrap(),
        fixture.len() / 1024
    );
    println!("Cranelift compile + link + InstancePre of fixture: {load_ms:.1} ms\n");
    println!("| Scenario | n | p50 µs | p99 µs | p99.9 µs | max µs |");
    println!("|---|---|---|---|---|---|");
    row(
        "instantiate + echo, 4 B payload (sequential)",
        &sequential(&engine, &module, b"ping").await,
    );
    row(
        "instantiate + echo, 50 KB payload (sequential)",
        &sequential(&engine, &module, &vec![7u8; 50 * 1024]).await,
    );
    let (h, rate) = concurrent(&engine, &module, 64).await;
    row("instantiate + echo, 4 B payload, 64 concurrent tasks", &h);
    println!("\n64-task throughput: {rate:.0} invocations/s");
}
