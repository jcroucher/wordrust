//! Compares the Rust renderer with `@tiptap/html` goldens (fixtures/richtext/*.html).

use std::path::Path;
use std::time::Instant;

fn normalise(s: &str) -> String {
    // Whitespace between tags only; text and <pre> content are left alone.
    let mut out = String::new();
    let mut chars = s.trim().chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '>' {
            let mut ws = String::new();
            while matches!(chars.peek(), Some(c) if c.is_whitespace()) {
                ws.push(chars.next().unwrap());
            }
            if chars.peek() != Some(&'<') {
                out.push_str(&ws);
            }
        }
    }
    out
}

#[test]
fn matches_tiptap_goldens() {
    check_dir("richtext");
}

/// 300 seeded random docs (goldens/random_docs.py), golden-rendered by @tiptap/html.
#[test]
fn matches_tiptap_random_goldens() {
    check_dir("richtext-random");
}

fn check_dir(sub: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(sub);
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    names.sort();
    let (mut exact, mut normalised, mut failed) = (0, 0, Vec::new());
    for json_path in &names {
        let json = std::fs::read_to_string(json_path).unwrap();
        let golden = std::fs::read_to_string(json_path.with_extension("html"))
            .expect("run ./run.sh goldens");
        let got = cms_richtext::render(&cms_richtext::parse(&json).unwrap());
        if got == golden {
            exact += 1;
        } else if normalise(&got) == normalise(&golden) {
            normalised += 1;
        } else {
            failed.push(format!(
                "{}\n  want: {golden}\n  got:  {got}",
                json_path.file_name().unwrap().to_string_lossy()
            ));
        }
    }
    println!(
        "{sub} goldens: {} fixtures, {exact} byte-equal, {normalised} equal after whitespace normalisation, {} mismatched",
        names.len(),
        failed.len()
    );
    assert!(failed.is_empty(), "mismatches:\n{}", failed.join("\n"));
}

#[test]
fn render_throughput() {
    let json = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/richtext/29-mixed-article.json"),
    )
    .unwrap();
    let mut h = hdrhistogram::Histogram::<u64>::new(3).unwrap();
    let doc = cms_richtext::parse(&json).unwrap();
    for i in 0..101_000 {
        let t = Instant::now();
        std::hint::black_box(cms_richtext::render(&doc));
        if i >= 1000 {
            h.record(t.elapsed().as_nanos() as u64).unwrap();
        }
    }
    let mut hp = hdrhistogram::Histogram::<u64>::new(3).unwrap();
    for i in 0..21_000 {
        let t = Instant::now();
        std::hint::black_box(cms_richtext::render(&cms_richtext::parse(&json).unwrap()));
        if i >= 1000 {
            hp.record(t.elapsed().as_nanos() as u64).unwrap();
        }
    }
    println!(
        "richtext render (29-mixed-article, {} B JSON): render p50 {:.2} µs p99 {:.2} µs; parse+render p50 {:.2} µs p99 {:.2} µs",
        json.len(),
        h.value_at_quantile(0.5) as f64 / 1e3,
        h.value_at_quantile(0.99) as f64 / 1e3,
        hp.value_at_quantile(0.5) as f64 / 1e3,
        hp.value_at_quantile(0.99) as f64 / 1e3
    );
}
