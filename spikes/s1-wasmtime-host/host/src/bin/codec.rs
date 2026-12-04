//! E00-04: codec size and speed, natively and across the WASM boundary
//! (host encode -> guest decode + re-encode -> host decode).

use std::sync::Arc;
use std::time::Instant;

use hdrhistogram::Histogram;
use s1_host::*;
use spike_types::*;

fn us(h: &Histogram<u64>, q: f64) -> f64 {
    h.value_at_quantile(q) as f64 / 1000.0
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let engine = engine(16).unwrap();
    let _ticker = EpochTicker::start(&engine);
    let wasm = std::fs::read(format!(
        "{}/../target/wasm32-wasip2/release/fixture.wasm",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let module = LoadedModule::load(&engine, &wasm, &Capabilities::default()).unwrap();
    let db = Arc::new(MemDb::default());
    let page = page_50kb();
    let rsvp = Rsvp {
        id: "0192f3a4-5b6c-7d8e-9f00-000000000001".into(),
        event_id: "0192f3a4-5b6c-7d8e-9f00-000000000002".into(),
        user_id: "0192f3a4-5b6c-7d8e-9f00-000000000003".into(),
        created_at: 1_760_000_000,
    };

    println!(
        "| Codec | Rsvp bytes | 50 KB page bytes | native encode p50 µs | native decode p50 µs | boundary round trip p50 µs | p99 µs |"
    );
    println!("|---|---|---|---|---|---|---|");
    for c in CODECS {
        let bytes = c.encode(&page);
        let (mut enc, mut dec, mut rt) = (
            Histogram::<u64>::new(3).unwrap(),
            Histogram::<u64>::new(3).unwrap(),
            Histogram::<u64>::new(3).unwrap(),
        );
        for _ in 0..2000 {
            let t = Instant::now();
            std::hint::black_box(c.encode(&page));
            enc.record(t.elapsed().as_nanos() as u64).unwrap();
            let t = Instant::now();
            std::hint::black_box(c.decode::<EventPage>(&bytes).unwrap());
            dec.record(t.elapsed().as_nanos() as u64).unwrap();
        }
        let tag = match c {
            Codec::Postcard => "postcard",
            Codec::Ciborium => "ciborium",
            Codec::Minicbor => "minicbor",
        };
        let cmd = format!("codec:{tag}");
        for i in 0..2100 {
            let t = Instant::now();
            let input = c.encode(&page);
            let out = invoke(
                &engine,
                &module,
                &cmd,
                &input,
                TxBackend::Mem {
                    db: db.clone(),
                    pending: vec![],
                },
                1000,
            )
            .await
            .unwrap();
            let Outcome::Ok(out) = out else {
                panic!("{out:?}")
            };
            let back: EventPage = c.decode(&out).unwrap();
            let ns = t.elapsed().as_nanos() as u64;
            assert_eq!(back.items.len(), page.items.len());
            if i >= 100 {
                rt.record(ns).unwrap();
            }
        }
        println!(
            "| {} | {} | {} | {:.1} | {:.1} | {:.1} | {:.1} |",
            c.name(),
            c.encode(&rsvp).len(),
            bytes.len(),
            us(&enc, 0.5),
            us(&dec, 0.5),
            us(&rt, 0.5),
            us(&rt, 0.99)
        );
    }
}
