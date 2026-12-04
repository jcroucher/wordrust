//! E14-12 on the fixture pair: the M5 fixture WordPress site (old, served by
//! `scripts/wp-fixture-live.sh` at `WP_FIXTURE_URL`) against the same export
//! imported here with the default theme (new, in-process). Writes the
//! per-URL report to `target/parity-fixture.json`.
//!
//! Ignored by default (it needs the WordPress container):
//! `scripts/wp-fixture-live.sh` runs it.

#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;

use cms_core::auth::Role;
use cms_core::import::parity::{CrawlOptions, HttpFetcher, RouterFetcher, Site, crawl};
use cms_core::import::{self, Options};
use cms_theme::ThemeRenderer;
use common::setup_with_renderer;

#[tokio::test]
#[ignore = "needs the fixture WordPress site: scripts/wp-fixture-live.sh"]
async fn fixture_old_and_new_match() {
    let old_url = std::env::var("WP_FIXTURE_URL").expect("WP_FIXTURE_URL");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let renderer = Arc::new(ThemeRenderer::load(&root.join("themes/default")).unwrap());
    let app = setup_with_renderer("parity_fixture", Some(renderer)).await;
    app.user("admin@example.com", Role::Admin).await;
    let site = root.join("fixtures/wp-site");
    let (_, imported) = import::run_local_with(
        &app.state,
        None,
        &site.join("site.xml"),
        Some(&site.join("uploads")),
        Some(&site.join("site.sql")),
        Options::default(),
    )
    .await
    .expect("import");

    let old_host = url::Url::parse(&old_url)
        .unwrap()
        .host_str()
        .unwrap()
        .to_string();
    let old_fetcher = HttpFetcher::new(&old_url).unwrap();
    let new_fetcher = RouterFetcher::new(app.app.clone());
    let old = Site {
        fetcher: &old_fetcher,
        hosts: vec![old_host, "fixture.example.test".into()],
    };
    let new = Site {
        fetcher: &new_fetcher,
        hosts: vec!["test.local".into()],
    };
    // Imported as drafts on purpose (password-protected): the import says so.
    let expected = imported
        .items
        .iter()
        .filter_map(|i| {
            let note = i
                .warnings
                .iter()
                .find(|w| w.message.contains("password-protected"))?;
            Some((i.old_path.clone()?, note.message.clone()))
        })
        .collect();
    let opts = CrawlOptions {
        site_title: "Fixture Site".into(),
        expected,
        ..Default::default()
    };
    let report = crawl(&old, &new, &opts).await;

    let out = root.join("target/parity-fixture.json");
    std::fs::write(&out, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    let s = &report.summary;
    eprintln!("parity: {s:?}\nreport: {}", out.display());
    for p in report
        .pages
        .iter()
        .filter(|p| !p.issues.is_empty())
        .take(40)
    {
        eprintln!(
            "  {} {:?}: old {:?} / new {:?} {:?}",
            p.url, p.issues, p.old.facts.title, p.new.facts.title, p.new.redirects
        );
    }
    for b in report.broken_links.iter().take(20) {
        eprintln!("  broken: {} on {} ({})", b.href, b.on, b.status);
    }
    assert!(s.urls > 200, "{s:?}");
    assert_eq!(s.excluded, 1, "the password-protected post");
    assert_eq!(s.missing, 0, "every old URL answers 200 or 301 here");
    assert_eq!(s.broken_links, 0, "no broken internal links");
    // The fixture WordPress runs without Yoast and Rank Math, so it ignores
    // the SEO titles those two posts carry; the import uses them.
    let known = [
        ("/2022/07/yoast-post/", "SEO Title From Yoast"),
        ("/2022/07/rank-math-post/", "SEO Title From Rank Math"),
    ];
    for (url, title) in known {
        let p = report.pages.iter().find(|p| p.url == url).expect(url);
        assert_eq!(p.new.facts.title, title, "{url}");
    }
    let titles = report
        .pages
        .iter()
        .filter(|p| {
            p.issues.iter().any(|i| i == "title") && !known.iter().any(|(u, _)| *u == p.url)
        })
        .count();
    assert_eq!(titles, 0, "titles match");
    assert_eq!(s.h1_mismatches, 0, "H1s match");
    assert_eq!(s.description_mismatches, 0, "meta descriptions match");
}
