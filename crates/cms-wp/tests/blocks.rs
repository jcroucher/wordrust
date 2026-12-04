//! E14-06: golden conversions, one per block type the M5 fixture site uses.
//! `tests/goldens/blocks.json` holds each input with its Tiptap output and
//! warnings (`UPDATE_SNAPSHOTS=1` rewrites it after a deliberate change), and
//! every core block in the fixture must have a golden and a mapping.

use std::collections::{BTreeMap, HashMap};

use cms_wp::inventory::Inventory;
use cms_wp::{AttachmentIndex, ConvertContext, Support, block_support, convert_content};
use serde_json::{Value, json};

const SITE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/wp-site/site.xml"
);
const GOLDENS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/goldens/blocks.json");

/// (block, markup) in the shapes WordPress 7.1 saves them.
const CASES: &[(&str, &str)] = &[
    (
        "core/paragraph",
        "<!-- wp:paragraph -->\n<p>We build <strong>fast</strong> sites, <a href=\"https://ex.test/a/\">see</a>.</p>\n<!-- /wp:paragraph -->",
    ),
    (
        "core/heading",
        "<!-- wp:heading {\"level\":3} -->\n<h3 class=\"wp-block-heading\">Migration</h3>\n<!-- /wp:heading -->",
    ),
    (
        "core/list",
        "<!-- wp:list {\"ordered\":true,\"start\":3} -->\n<ol start=\"3\" class=\"wp-block-list\"><!-- wp:list-item -->\n<li>Third</li>\n<!-- /wp:list-item --></ol>\n<!-- /wp:list -->",
    ),
    (
        "core/list-item",
        "<!-- wp:list -->\n<ul class=\"wp-block-list\"><!-- wp:list-item -->\n<li>Speed</li>\n<!-- /wp:list-item --></ul>\n<!-- /wp:list -->",
    ),
    (
        "core/quote",
        "<!-- wp:quote -->\n<blockquote class=\"wp-block-quote\"><!-- wp:paragraph -->\n<p>Fearless concurrency.</p>\n<!-- /wp:paragraph --><cite>The Rust Book</cite></blockquote>\n<!-- /wp:quote -->",
    ),
    (
        "core/code",
        "<!-- wp:code -->\n<pre class=\"wp-block-code\"><code>fn main() {}</code></pre>\n<!-- /wp:code -->",
    ),
    (
        "core/image",
        "<!-- wp:image {\"id\":7,\"sizeSlug\":\"medium\"} -->\n<figure class=\"wp-block-image size-medium\"><img src=\"https://ex.test/wp-content/uploads/2019/06/ferris-300x225.jpg\" alt=\"Ferris the crab\" class=\"wp-image-7\"/></figure>\n<!-- /wp:image -->",
    ),
    (
        "core/gallery",
        "<!-- wp:gallery {\"linkTo\":\"none\"} -->\n<figure class=\"wp-block-gallery has-nested-images\"><!-- wp:image {\"id\":7} -->\n<figure class=\"wp-block-image\"><img src=\"https://ex.test/wp-content/uploads/2019/06/ferris.jpg\" alt=\"Ferris\" class=\"wp-image-7\"/></figure>\n<!-- /wp:image --></figure>\n<!-- /wp:gallery -->",
    ),
    (
        "core/embed",
        "<!-- wp:embed {\"url\":\"https://www.youtube.com/watch?v=dQw4w9WgXcQ\",\"type\":\"video\",\"providerNameSlug\":\"youtube\"} -->\n<figure class=\"wp-block-embed\"><div class=\"wp-block-embed__wrapper\">\nhttps://www.youtube.com/watch?v=dQw4w9WgXcQ\n</div></figure>\n<!-- /wp:embed -->",
    ),
    (
        "core/html",
        "<!-- wp:html -->\n<div class=\"callout\" onclick=\"alert(1)\"><script>alert('x')</script>Custom <b>HTML</b></div>\n<!-- /wp:html -->",
    ),
    (
        "core/shortcode",
        "<!-- wp:shortcode -->\n[gallery ids=\"7\"]\n<!-- /wp:shortcode -->",
    ),
    (
        "core/group",
        "<!-- wp:group {\"layout\":{\"type\":\"constrained\"}} -->\n<div class=\"wp-block-group\"><!-- wp:paragraph -->\n<p>Inside a group.</p>\n<!-- /wp:paragraph --></div>\n<!-- /wp:group -->",
    ),
    (
        "core/columns",
        "<!-- wp:columns -->\n<div class=\"wp-block-columns\"><!-- wp:column -->\n<div class=\"wp-block-column\"><!-- wp:paragraph -->\n<p>Left</p>\n<!-- /wp:paragraph --></div>\n<!-- /wp:column --></div>\n<!-- /wp:columns -->",
    ),
    (
        "core/column",
        "<!-- wp:column -->\n<div class=\"wp-block-column\"><!-- wp:paragraph -->\n<p>One column</p>\n<!-- /wp:paragraph --></div>\n<!-- /wp:column -->",
    ),
    (
        "core/buttons",
        "<!-- wp:buttons -->\n<div class=\"wp-block-buttons\"><!-- wp:button -->\n<div class=\"wp-block-button\"><a class=\"wp-block-button__link wp-element-button\" href=\"https://ex.test/contact/\">Get in touch</a></div>\n<!-- /wp:button --></div>\n<!-- /wp:buttons -->",
    ),
    (
        "core/button",
        "<!-- wp:button -->\n<div class=\"wp-block-button\"><a class=\"wp-block-button__link wp-element-button\" href=\"https://ex.test/contact/\">Get in touch</a></div>\n<!-- /wp:button -->",
    ),
    (
        "core/file",
        "<!-- wp:file {\"id\":9,\"href\":\"https://ex.test/wp-content/uploads/2023/09/brochure.pdf\"} -->\n<div class=\"wp-block-file\"><a href=\"https://ex.test/wp-content/uploads/2023/09/brochure.pdf\">Our brochure</a><a href=\"https://ex.test/wp-content/uploads/2023/09/brochure.pdf\" class=\"wp-block-file__button wp-element-button\" download>Download</a></div>\n<!-- /wp:file -->",
    ),
    ("core/block", "<!-- wp:block {\"ref\":5} /-->"),
    (
        "core/more",
        "<!-- wp:paragraph -->\n<p>Intro.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:more -->\n<!--more-->\n<!-- /wp:more -->",
    ),
    (
        "core/nextpage",
        "<!-- wp:nextpage -->\n<!--nextpage-->\n<!-- /wp:nextpage -->",
    ),
    (
        "core/latest-posts",
        "<!-- wp:latest-posts {\"postsToShow\":3,\"displayPostDate\":true} /-->",
    ),
    (
        "core/categories",
        "<!-- wp:categories {\"showPostCounts\":true} /-->",
    ),
    ("core/tag-cloud", "<!-- wp:tag-cloud /-->"),
    (
        "core/archives",
        "<!-- wp:archives -->\n<!-- /wp:archives -->",
    ),
    ("core/calendar", "<!-- wp:calendar /-->"),
    (
        "core/latest-comments",
        "<!-- wp:latest-comments -->\n<!-- /wp:latest-comments -->",
    ),
    (
        "core/rss",
        "<!-- wp:rss {\"feedURL\":\"https://example.org/feed/\"} /-->",
    ),
];

/// Core blocks the fixture uses that stay unsupported on purpose (listed in
/// the report): fetching another site's feed at render time is out of scope.
const UNSUPPORTED_ON_PURPOSE: &[&str] = &["core/rss"];

fn convert(markup: &str) -> Value {
    let reusable = HashMap::from([(
        5u64,
        "<!-- wp:paragraph -->\n<p>Moving from WordPress? Talk to us.</p>\n<!-- /wp:paragraph -->"
            .to_string(),
    )]);
    let idx = AttachmentIndex::default();
    let c = convert_content(
        markup,
        &ConvertContext {
            attachments: &idx,
            post_id: 1,
            reusable: Some(&reusable),
        },
    );
    let warnings: Vec<Value> = c
        .warnings
        .iter()
        .map(|w| json!(format!("{:?}: {}", w.kind, w.name)))
        .collect();
    json!({ "doc": c.doc, "warnings": warnings })
}

#[test]
fn every_block_type_matches_its_golden() {
    let mut got = BTreeMap::new();
    for (name, markup) in CASES {
        got.insert(
            name.to_string(),
            json!({ "input": markup, "support": block_support(name), "output": convert(markup) }),
        );
    }
    let text = serde_json::to_string_pretty(&got).unwrap() + "\n";
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(GOLDENS, &text).unwrap();
    }
    let want = std::fs::read_to_string(GOLDENS)
        .expect("run with UPDATE_SNAPSHOTS=1 to create the goldens");
    let want: BTreeMap<String, Value> = serde_json::from_str(&want).unwrap();
    for (name, g) in &got {
        assert_eq!(
            Some(g),
            want.get(name),
            "{name} changed; review it and rerun with UPDATE_SNAPSHOTS=1"
        );
    }
    assert_eq!(got.len(), want.len());
}

#[test]
fn every_fixture_core_block_has_a_golden_and_a_mapping() {
    let f = std::fs::File::open(SITE).unwrap();
    let inv = Inventory::from_wxr(&cms_wp::parse_wxr(std::io::BufReader::new(f)).unwrap());
    for name in inv.blocks.keys().filter(|n| n.starts_with("core/")) {
        assert!(CASES.iter().any(|(n, _)| n == name), "{name} has no golden");
        let s = block_support(name);
        assert!(
            s != Support::Unsupported || UNSUPPORTED_ON_PURPOSE.contains(&name.as_str()),
            "{name} has no mapping"
        );
    }
}

#[test]
fn dynamic_blocks_carry_their_section_and_settings() {
    let posts = convert(
        CASES
            .iter()
            .find(|(n, _)| *n == "core/latest-posts")
            .unwrap()
            .1,
    );
    let node = &posts["doc"]["content"][0];
    assert_eq!(node["type"], cms_wp::DYNAMIC_NODE);
    assert_eq!(node["attrs"]["section"], "latest-posts");
    assert_eq!(
        node["attrs"]["settings"],
        json!({"count": 3, "show_dates": true})
    );
    let cloud =
        convert("<!-- wp:tag-cloud {\"taxonomy\":\"category\",\"showTagCounts\":true} /-->");
    assert_eq!(
        cloud["doc"]["content"][0]["attrs"]["settings"],
        json!({"taxonomy": "core.category", "style": "cloud", "show_counts": true})
    );
}

#[test]
fn a_reusable_block_that_includes_itself_stops() {
    let reusable = HashMap::from([(
        5u64,
        "<!-- wp:paragraph --><p>x</p><!-- /wp:paragraph --><!-- wp:block {\"ref\":5} /-->"
            .to_string(),
    )]);
    let idx = AttachmentIndex::default();
    let c = convert_content(
        "<!-- wp:block {\"ref\":5} /-->",
        &ConvertContext {
            attachments: &idx,
            post_id: 1,
            reusable: Some(&reusable),
        },
    );
    assert_eq!(c.doc["content"].as_array().unwrap().len(), 1);
    assert!(
        c.warnings
            .iter()
            .any(|w| w.name.contains("includes itself"))
    );
}
