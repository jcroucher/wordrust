//! The WooCommerce store as a step of a site import (the final demo's step
//! 4: Woo → the commerce importer): an export with a database dump that holds
//! a store brings the store over with the content, every order at the total
//! WooCommerce recorded, and a re-run duplicates nothing. A dump without a
//! store has no store step.

mod common;

use std::path::{Path, PathBuf};

use cms_core::import::{self, Options};
use common::setup;
use serde_json::Value;

fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(path)
}

fn count(r: &import::report::Report, k: &str) -> u64 {
    r.counts.get(k).copied().unwrap_or(0)
}

async fn run(t: &common::TestApp, dump: &str) -> import::report::Report {
    let (_, report) = import::run_local_with(
        &t.state,
        None,
        &fixture("wp/basic-site.xml"),
        None,
        Some(&fixture(dump)),
        Options::default(),
    )
    .await
    .unwrap();
    report
}

#[tokio::test]
async fn an_import_with_a_store_dump_brings_the_store() {
    let t = setup("migration_store").await;
    t.admin().await;
    let recorded: Vec<Value> =
        serde_json::from_slice(&std::fs::read(fixture("woo-store/orders-hpos.json")).unwrap())
            .unwrap();

    let r = run(&t, "woo-store/store-hpos.sql").await;
    assert!(
        count(&r, "posts") > 0,
        "the content came too: {:?}",
        r.counts
    );
    assert_eq!(count(&r, "store_orders"), recorded.len() as u64);
    assert_eq!(count(&r, "store_products"), 6);
    assert_eq!(count(&r, "store_variants"), 8);
    // The fixture store has nothing the store importer can't bring.
    assert!(
        !r.skipped
            .iter()
            .any(|s| s.title.starts_with("WooCommerce: ")),
        "{:?}",
        r.skipped
    );

    // Each order at WooCommerce's total.
    let orders: Vec<(String, i64)> =
        sqlx::query_as("SELECT origin, total FROM commerce_orders WHERE origin IS NOT NULL")
            .fetch_all(&t.state.pool)
            .await
            .unwrap();
    assert_eq!(orders.len(), recorded.len());
    for o in &recorded {
        let origin = format!("woocommerce:{}", o["id"]);
        let total = orders.iter().find(|(k, _)| *k == origin).map(|(_, v)| *v);
        let want = (o["total"].as_str().unwrap().parse::<f64>().unwrap() * 100.0).round() as i64;
        assert_eq!(total, Some(want), "order {origin}");
    }

    // Again: the store is unchanged.
    let again = run(&t, "woo-store/store-hpos.sql").await;
    assert_eq!(
        (
            count(&again, "store_orders"),
            count(&again, "store_products")
        ),
        (0, 0),
        "{:?}",
        again.counts
    );
    assert!(count(&again, "store_unchanged") > 0);
}

#[tokio::test]
async fn a_dump_without_a_store_has_no_store_step() {
    let t = setup("migration_no_store").await;
    t.admin().await;
    let r = run(&t, "wp-plugins/site.sql").await;
    assert!(
        r.counts.keys().all(|k| !k.starts_with("store_")),
        "{:?}",
        r.counts
    );
}
