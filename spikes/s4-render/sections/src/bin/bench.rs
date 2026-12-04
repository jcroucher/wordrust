//! Render time for the 5-section home page (input to S6). Template compile is
//! excluded (cached per release); settings validation, query planning, the fake
//! batch and rendering are included.

use std::path::Path;
use std::time::Instant;

use hdrhistogram::Histogram;
use s4_sections::*;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../theme");
    let theme = Theme::load_dir(&root).unwrap();
    let tpl: JsonTemplate =
        serde_json::from_str(&std::fs::read_to_string(root.join("templates/home.json")).unwrap())
            .unwrap();
    // Smallest per-section fuel that renders the page (binary search).
    let (mut lo, mut hi) = (1u64, SECTION_FUEL);
    let mut probe = Theme::load_dir(&root).unwrap();
    while lo < hi {
        let mid = (lo + hi) / 2;
        probe.set_fuel(Some(mid));
        if probe.render_page(&tpl, &FakeExecutor::default()).is_ok() {
            hi = mid
        } else {
            lo = mid + 1
        }
    }
    println!("minimum per-section fuel for the home page: {lo} (budget {SECTION_FUEL})");
    let mut h = Histogram::<u64>::new(3).unwrap();
    let mut bytes = 0;
    for i in 0..11_000 {
        let exec = FakeExecutor::default();
        let t = Instant::now();
        let page = theme.render_page(&tpl, &exec).unwrap();
        let ns = t.elapsed().as_nanos() as u64;
        bytes = page.iter().map(|s| s.html.len()).sum();
        if i >= 1000 {
            h.record(ns).unwrap();
        }
    }
    println!(
        "5-section home page ({bytes} B HTML), n={}: p50 {:.1} µs, p99 {:.1} µs, p99.9 {:.1} µs, max {:.1} µs",
        h.len(),
        h.value_at_quantile(0.5) as f64 / 1e3,
        h.value_at_quantile(0.99) as f64 / 1e3,
        h.value_at_quantile(0.999) as f64 / 1e3,
        h.max() as f64 / 1e3
    );

    // Phase split: the fake executor alone, and one section render without queries.
    let qs = vec![
        ResolvedQuery {
            name: "events.upcoming@1".into(),
            args: r#"{"limit":3}"#.into(),
        },
        ResolvedQuery {
            name: "content.latest@1".into(),
            args: r#"{"limit":2,"type":"core.article"}"#.into(),
        },
    ];
    let mut he = Histogram::<u64>::new(3).unwrap();
    for _ in 0..10_000 {
        let t = Instant::now();
        std::hint::black_box(FakeExecutor::default().execute_batch(&qs));
        he.record(t.elapsed().as_nanos() as u64).unwrap();
    }
    let rt: JsonTemplate = serde_json::from_str(r#"{"sections":[{"id":"intro","type":"rich-text","settings":{"body":{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Hi"}]}]}}}]}"#).unwrap();
    let mut hr = Histogram::<u64>::new(3).unwrap();
    for _ in 0..10_000 {
        let t = Instant::now();
        std::hint::black_box(theme.render_page(&rt, &FakeExecutor::default()).unwrap());
        hr.record(t.elapsed().as_nanos() as u64).unwrap();
    }
    println!(
        "fake executor batch: p50 {:.1} µs; single rich-text section page: p50 {:.1} µs p99 {:.1} µs",
        he.value_at_quantile(0.5) as f64 / 1e3,
        hr.value_at_quantile(0.5) as f64 / 1e3,
        hr.value_at_quantile(0.99) as f64 / 1e3
    );
}
