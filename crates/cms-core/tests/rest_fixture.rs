//! E14-15 on the fixture: the M5 fixture WordPress (served by
//! `scripts/wp-fixture-live.sh` at `WP_FIXTURE_URL`, with an application
//! password for `WP_REST_USER` in `WP_REST_PASSWORD`) read over the REST API
//! matches its export for posts, pages, terms and media, and imports the same.
//!
//! Ignored by default (it needs the WordPress container).
mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use cms_core::auth::Role;
use cms_core::import::rest::{RestSource, read_site};
use cms_core::import::{self, Options};
use cms_wp::wxr::Item;
use common::setup;

const SITE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/wp-site");

/// The path of a URL, so the served address and the export's compare equal.
fn path(u: &str) -> String {
    url::Url::parse(u)
        .map(|u| u.path().to_string())
        .unwrap_or_else(|_| u.to_string())
}

fn compared(i: &Item) -> BTreeMap<&'static str, String> {
    let mut terms: Vec<String> = i
        .terms
        .iter()
        .map(|t| format!("{}:{}:{}", t.domain, t.slug, t.name))
        .collect();
    terms.sort();
    BTreeMap::from([
        ("title", i.title.clone()),
        ("slug", i.post_name.clone()),
        ("status", i.status.clone()),
        ("content", i.content.clone()),
        ("excerpt", i.excerpt.clone()),
        ("date", format!("{:?}", i.post_date)),
        ("date_gmt", format!("{:?}", i.post_date_gmt)),
        ("parent", i.post_parent.to_string()),
        ("menu_order", i.menu_order.to_string()),
        ("password", i.post_password.clone()),
        ("sticky", i.is_sticky.to_string()),
        ("author", i.creator.clone()),
        ("terms", terms.join(", ")),
        (
            "file",
            i.attachment_url.as_deref().map(path).unwrap_or_default(),
        ),
        (
            "featured",
            i.meta("_thumbnail_id").unwrap_or_default().to_string(),
        ),
        (
            "alt",
            i.meta("_wp_attachment_image_alt")
                .unwrap_or_default()
                .to_string(),
        ),
    ])
}

#[tokio::test]
#[ignore = "needs the fixture WordPress site: scripts/wp-fixture-live.sh"]
async fn rest_source_matches_the_export() {
    let src = RestSource {
        site: std::env::var("WP_FIXTURE_URL").expect("WP_FIXTURE_URL"),
        user: std::env::var("WP_REST_USER").expect("WP_REST_USER"),
        app_password: std::env::var("WP_REST_PASSWORD").expect("WP_REST_PASSWORD"),
        allow_private: true,
    };
    let rest = read_site(&src).await.expect("read over REST");
    let site = Path::new(SITE);
    let export = cms_wp::parse_wxr(std::io::BufReader::new(
        std::fs::File::open(site.join("site.xml")).unwrap(),
    ))
    .unwrap();
    let mut problems = Vec::new();

    // The reading settings come over too.
    assert_eq!(
        rest.options.get("show_on_front").map(String::as_str),
        Some("page")
    );
    assert_eq!(rest.wxr.channel.title, export.channel.title);

    // Terms.
    let terms = |w: &cms_wp::Wxr| -> BTreeSet<(String, String, String, String, String)> {
        w.terms
            .iter()
            .filter(|t| t.taxonomy == "category" || t.taxonomy == "post_tag")
            .map(|t| {
                (
                    t.taxonomy.clone(),
                    t.slug.clone(),
                    t.name.clone(),
                    t.parent.clone(),
                    t.description.clone(),
                )
            })
            .collect()
    };
    let (a, b) = (terms(&rest.wxr), terms(&export));
    for t in a.symmetric_difference(&b) {
        problems.push(format!("term only on one side: {t:?}"));
    }

    // Authors of the export are users over REST.
    for au in &export.authors {
        match rest.wxr.authors.iter().find(|r| r.login == au.login) {
            Some(r) if r.email == au.email && r.display_name == au.display_name => {}
            other => problems.push(format!("author {}: {other:?}", au.login)),
        }
    }

    // Posts, pages and media, field by field.
    let items = |w: &cms_wp::Wxr| -> BTreeMap<(String, u64), BTreeMap<&'static str, String>> {
        w.items
            .iter()
            .filter(|i| {
                matches!(i.post_type.as_str(), "post" | "page" | "attachment")
                    && i.status != "trash"
            })
            .map(|i| ((i.post_type.clone(), i.post_id), compared(i)))
            .collect()
    };
    let (a, b) = (items(&rest.wxr), items(&export));
    for key in a
        .keys()
        .collect::<BTreeSet<_>>()
        .symmetric_difference(&b.keys().collect())
    {
        problems.push(format!("item only on one side: {key:?}"));
    }
    for (key, want) in &b {
        let Some(got) = a.get(key) else { continue };
        for (field, w) in want {
            // Where the export's GMT date is zero (drafts, and posts saved
            // that way), REST gives the GMT time WordPress works out: better.
            if *field == "date_gmt" && w == "None" {
                continue;
            }
            if got[field] != *w {
                problems.push(format!(
                    "{key:?} {field}: REST {:?} vs export {:?}",
                    got[field], w
                ));
            }
        }
    }
    assert!(b.len() > 250, "{} items compared", b.len());
    assert!(
        problems.is_empty(),
        "{} differences:\n{}",
        problems.len(),
        problems.join("\n")
    );

    // Both import the same.
    let dir = tempfile::tempdir().unwrap();
    let rest_file = dir.path().join("rest.xml");
    cms_wp::write_wxr(&rest.wxr, std::fs::File::create(&rest_file).unwrap()).unwrap();
    let mut counts = Vec::new();
    for (name, file) in [
        ("rest_fixture_rest", rest_file.clone()),
        ("rest_fixture_wxr", site.join("site.xml")),
    ] {
        let app = setup(name).await;
        app.user("admin@example.com", Role::Admin).await;
        let (_, report) = import::run_local_with(
            &app.state,
            None,
            &file,
            Some(&site.join("uploads")),
            None,
            Options::default(),
        )
        .await
        .expect("import");
        let pick = ["posts", "pages", "attachments", "categories", "tags"];
        counts.push(pick.map(|k| (k, report.counts.get(k).copied().unwrap_or(0))));
    }
    assert_eq!(counts[0], counts[1], "REST import vs export import");
}
