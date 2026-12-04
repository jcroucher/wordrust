//! Diagnostics: phase split of the uncached article render (prefetch vs render), sequential.
use std::sync::Arc;

use hdrhistogram::Histogram;
use s6_server::*;

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect(&database_url())
        .await
        .unwrap();
    let app = Arc::new(AppState::new(pool, Config::from_env()).await);
    let (mut pre, mut ren) = (
        Histogram::<u64>::new(3).unwrap(),
        Histogram::<u64>::new(3).unwrap(),
    );
    for i in 0..3000u32 {
        let (p, r) = app
            .profile_article(&format!("article-{}", 1 + i % 9999))
            .await;
        if i >= 200 {
            pre.record(p).unwrap();
            ren.record(r).unwrap();
        }
    }
    let mut per: std::collections::BTreeMap<String, Histogram<u64>> = Default::default();
    for i in 0..2000u32 {
        for (id, us) in app
            .profile_sections(&format!("article-{}", 1 + i % 9999))
            .await
        {
            per.entry(id)
                .or_insert_with(|| Histogram::new(3).unwrap())
                .record(us)
                .unwrap();
        }
    }
    for (id, h) in &per {
        println!(
            "{id:>28}: p50 {} µs  p95 {} µs",
            h.value_at_quantile(0.5),
            h.value_at_quantile(0.95)
        );
    }
    for (name, h) in [
        ("prefetch (2 queries)", &pre),
        ("render (5 sections)", &ren),
    ] {
        println!(
            "{name:>22}: p50 {} µs  p95 {} µs  p99 {} µs",
            h.value_at_quantile(0.5),
            h.value_at_quantile(0.95),
            h.value_at_quantile(0.99)
        );
    }
}
