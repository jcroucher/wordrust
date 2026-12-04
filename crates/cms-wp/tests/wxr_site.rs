//! The WXR parser against the M5 fixture site (`fixtures/wp-site`, E14-01):
//! every record is counted, by the streaming reader and by `parse`.

use cms_wp::wxr::{Entry, WxrReader};
use std::collections::HashMap;
use std::io::BufReader;

const SITE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/wp-site/site.xml"
);

fn open() -> BufReader<std::fs::File> {
    BufReader::new(std::fs::File::open(SITE).expect("fixtures/wp-site/site.xml"))
}

/// Opening tags counted in the raw text: an oracle that doesn't share the parser.
fn raw(tag: &str) -> usize {
    std::fs::read_to_string(SITE)
        .unwrap()
        .matches(&format!("<{tag}>"))
        .count()
}

#[test]
fn the_stream_yields_every_record() {
    let mut r = WxrReader::new(open());
    let (mut authors, mut terms, mut items, mut meta, mut comments) = (0, 0, 0, 0, 0);
    while let Some(e) = r.next_entry().expect("parse") {
        match e {
            Entry::Author(_) => authors += 1,
            Entry::Term(_) => terms += 1,
            Entry::Item(i) => {
                items += 1;
                meta += i.postmeta.len();
                comments += i.comments.len();
            }
        }
    }
    assert_eq!(authors, raw("wp:author"));
    assert_eq!(terms, raw("wp:category") + raw("wp:tag") + raw("wp:term"));
    assert_eq!(items, raw("item"));
    assert_eq!(meta, raw("wp:postmeta"));
    assert_eq!(comments, raw("wp:comment"));
    assert_eq!(r.bytes_read(), std::fs::metadata(SITE).unwrap().len());
}

#[test]
fn parse_counts_match_the_fixture() {
    let w = cms_wp::parse_wxr(open()).expect("parse");
    assert_eq!(w.channel.wxr_version, "1.2");
    assert_eq!(w.channel.base_site_url, "https://fixture.example.test");

    let mut by: HashMap<(&str, &str), usize> = HashMap::new();
    for i in &w.items {
        *by.entry((i.post_type.as_str(), i.status.as_str()))
            .or_default() += 1;
    }
    assert_eq!(by[&("post", "publish")], 200);
    assert_eq!(by[&("page", "publish")], 50);
    for s in ["draft", "pending", "future", "private", "trash"] {
        assert_eq!(by[&("post", s)], 1, "{s} post");
    }
    assert_eq!(by[&("attachment", "inherit")], 10);
    assert_eq!(by[&("nav_menu_item", "publish")], 12);
    assert_eq!(by[&("wp_block", "publish")], 1);

    // Authors are the four users who wrote something.
    let mut logins: Vec<_> = w.authors.iter().map(|a| a.login.as_str()).collect();
    logins.sort();
    assert_eq!(logins, ["admin", "bree", "eddie", "phil"]);

    // nav_menu terms come twice in the file; parse keeps one of each.
    let menus: Vec<_> = w
        .terms
        .iter()
        .filter(|t| t.taxonomy == "nav_menu")
        .map(|t| t.slug.as_str())
        .collect();
    assert_eq!(menus.len(), 2, "{menus:?}");
    assert!(
        w.terms
            .iter()
            .any(|t| t.slug == "%e6%bc%a2%e5%ad%97" && t.name == "漢字")
    );
    let adv = w.terms.iter().find(|t| t.slug == "advanced-rust").unwrap();
    assert_eq!(adv.parent, "rust-guides");

    assert_eq!(w.items.iter().filter(|i| i.is_sticky).count(), 3);
    let by_slug = |s: &str| {
        w.items
            .iter()
            .find(|i| i.post_name == s)
            .unwrap_or_else(|| panic!("{s}"))
    };

    // Zero GMT dates parse as None; the local date is still there.
    let z = by_slug("zero-gmt-published");
    assert!(z.post_date_gmt.is_none() && z.post_date.is_some());

    // Comments: WXR leaves spam out, keeps the pending one, the reply and the pingback.
    let c = &by_slug("comments-post").comments;
    assert_eq!(c.len(), 4);
    assert!(c.iter().any(|c| c.parent != 0));
    assert!(c.iter().any(|c| c.approved == "0"));
    assert!(c.iter().any(|c| c.comment_type == "pingback"));
    assert_eq!(by_slug("comments-post").comment_status, "open");

    // Raw values come through untouched: serialized meta, mojibake, the password.
    let m = by_slug("serialized-meta");
    assert!(
        m.meta("_fixture_foreign_object")
            .unwrap()
            .starts_with("O:11:\"Acme_Widget\"")
    );
    assert!(by_slug("mojibake-post").title.contains("CafÃ©"));
    assert_eq!(by_slug("password-protected").post_password, "fixture");
    assert!(w.items.iter().any(|i| {
        i.attachment_url
            .as_deref()
            .is_some_and(|u| u.ends_with("-scaled.jpg"))
    }));
}

/// E14-15: writing the fixture site back out reads to the same value.
#[test]
fn the_fixture_site_round_trips_through_the_writer() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/wp-site/site.xml"
    );
    let wxr =
        cms_wp::parse_wxr(std::io::BufReader::new(std::fs::File::open(path).unwrap())).unwrap();
    let mut out = Vec::new();
    cms_wp::write_wxr(&wxr, &mut out).unwrap();
    let back = cms_wp::parse_wxr(std::io::BufReader::new(out.as_slice())).unwrap();
    assert_eq!(back.channel, wxr.channel);
    assert_eq!(back.authors, wxr.authors);
    assert_eq!(back.terms, wxr.terms);
    assert_eq!(back.items.len(), wxr.items.len());
    for (a, b) in back.items.iter().zip(&wxr.items) {
        assert_eq!(a, b, "item {}", b.post_id);
    }
}
