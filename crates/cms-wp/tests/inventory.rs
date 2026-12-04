//! E14-04: the inventory of the M5 fixture site (`fixtures/wp-site`). Expected
//! counts are asserted outright; the whole document is also compared with a
//! committed snapshot (`UPDATE_SNAPSHOTS=1` rewrites it after a deliberate change).

use cms_wp::Support;
use cms_wp::inventory::{FieldKind, Inventory};

const SITE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/wp-site/site.xml"
);
const SNAPSHOT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/snapshots/wp-site-inventory.json"
);

fn inventory() -> Inventory {
    let f = std::fs::File::open(SITE).expect("fixtures/wp-site/site.xml");
    Inventory::from_wxr(&cms_wp::parse_wxr(std::io::BufReader::new(f)).expect("parse"))
}

#[test]
fn expected_counts() {
    let inv = inventory();
    assert_eq!(inv.source.wordpress_version.as_deref(), Some("7.1.3"));
    assert_eq!(inv.post_types["post"].by_status["publish"], 200);
    assert_eq!(inv.post_types["page"].by_status["publish"], 50);
    assert!(inv.post_types["page"].hierarchical && !inv.post_types["post"].hierarchical);
    assert_eq!(inv.post_types["attachment"].total, 10);
    assert_eq!(inv.authors, 4);
    assert_eq!(inv.media.scaled, 2);
    assert_eq!(inv.media.by_extension["pdf"], 1);
    assert_eq!(inv.features.menus, 2);
    assert_eq!(inv.features.menu_items, 12);
    assert_eq!(inv.features.sticky_posts, 3);
    assert_eq!(inv.features.password_protected, 1);
    assert_eq!(inv.features.reusable_blocks, 1);

    let cat = &inv.taxonomies["category"];
    assert!(cat.hierarchical && cat.builtin);
    assert_eq!(cat.terms, 7);
    assert_eq!(inv.taxonomies["post_tag"].terms, 13);

    // Meta: kinds, owners, internal bookkeeping, masking.
    let post = &inv.fields["post"];
    assert_eq!(post["custom_rating"].kind, FieldKind::Int);
    assert_eq!(post["_thumbnail_id"].kind, FieldKind::IdRef);
    assert_eq!(post["_fixture_serialized"].kind, FieldKind::Serialized);
    assert_eq!(
        post["_yoast_wpseo_title"].owner.as_deref(),
        Some("Yoast SEO")
    );
    assert_eq!(post["rank_math_title"].owner.as_deref(), Some("Rank Math"));
    assert!(post["_wp_trash_meta_time"].internal && post["_wp_trash_meta_time"].sample.is_none());
    assert_eq!(
        inv.fields["page"]["_wp_page_template"].owner.as_deref(),
        Some("WordPress")
    );

    // Blocks and shortcodes, with what the converter does with them.
    assert_eq!(inv.blocks["core/paragraph"].support, Support::Converted);
    assert_eq!(
        inv.blocks["acme/pricing-table"].support,
        Support::Unsupported
    );
    assert_eq!(
        inv.blocks["core/latest-posts"].empty_saved_html,
        inv.blocks["core/latest-posts"].uses
    );
    assert_eq!(inv.blocks["core/archives"].empty_saved_html, 2);
    assert_eq!(inv.shortcodes["gallery"].support, Support::Converted);
    assert_eq!(
        inv.shortcodes["contact-form-7"].owner.as_deref(),
        Some("Contact Form 7")
    );
    assert_eq!(inv.shortcodes["acme_map"].items, 7); // even location pages divisible by 3
    assert!(
        !inv.shortcodes.contains_key("[gallery"),
        "escaped [[gallery]] isn't a use"
    );
    assert!(inv.classic_items > 50);

    // Plugins referenced, and how each is handled.
    let plugins: Vec<(&str, &str)> = inv
        .plugins
        .iter()
        .map(|(k, p)| (k.as_str(), p.handling.as_str()))
        .collect();
    assert_eq!(
        plugins,
        [
            ("Contact Form 7", "reported"),
            ("Rank Math", "imported"),
            ("Unknown plugin “acme”", "reported"),
            ("Yoast SEO", "imported"),
        ]
    );

    // Data quality: the fixture's planted problems, and nothing else.
    let zero: Vec<(&str, &str)> = inv
        .data_quality
        .zero_gmt_dates
        .iter()
        .map(|r| (r.post_type.as_str(), r.status.as_str()))
        .collect();
    assert_eq!(zero.len(), 4, "{zero:?}");
    assert!(zero.contains(&("post", "publish")) && zero.contains(&("page", "draft")));
    assert_eq!(inv.data_quality.mojibake.len(), 1);
    assert_eq!(inv.data_quality.refused_objects.len(), 1);
    assert_eq!(
        inv.data_quality.refused_objects[0].detail,
        "PHP object `O:Acme_Widget`"
    );
    assert_eq!(inv.data_quality.broken_serialized.len(), 1);
    assert_eq!(
        inv.data_quality.broken_serialized[0].key,
        "_fixture_broken_length"
    );
}

#[test]
fn matches_the_snapshot() {
    let json = serde_json::to_string_pretty(&inventory()).unwrap() + "\n";
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(SNAPSHOT, &json).unwrap();
    }
    let want = std::fs::read_to_string(SNAPSHOT)
        .expect("run with UPDATE_SNAPSHOTS=1 to create the snapshot");
    assert!(
        json == want,
        "inventory changed; review it and rerun with UPDATE_SNAPSHOTS=1"
    );
}

#[test]
fn users_from_the_fixture_dump() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/wp-site/site.sql"
    );
    let users =
        cms_wp::dump::read_users(std::io::BufReader::new(std::fs::File::open(path).unwrap()))
            .unwrap();
    let mut got: Vec<(String, Vec<String>, Option<cms_wp::passwords::HashKind>)> = users
        .iter()
        .map(|u| {
            (
                u.login.clone(),
                u.roles.clone(),
                cms_wp::passwords::hash_kind(&u.pass),
            )
        })
        .collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    use cms_wp::passwords::HashKind::*;
    assert_eq!(
        got,
        [
            (
                "admin".into(),
                vec!["administrator".into()],
                Some(WordPressBcrypt)
            ),
            ("bree".into(), vec!["contributor".into()], Some(Bcrypt)),
            ("eddie".into(), vec!["editor".into()], Some(WordPressBcrypt)),
            ("mona".into(), vec!["subscriber".into()], Some(Md5)),
            ("phil".into(), vec!["author".into()], Some(Phpass)),
            (
                "ulla".into(),
                vec!["subscriber".into()],
                Some(WordPressBcrypt)
            ),
        ]
    );
    assert!(users.iter().all(|u| u.email.ends_with("@example.test")));
}
