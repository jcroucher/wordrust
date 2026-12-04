//! E16c-02: every table the T0 importers read comes out of the plugin
//! fixture's dump (fixtures/wp-plugins/site.sql), with serialised values
//! intact.
use std::io::BufReader;
use std::path::Path;

use cms_wp::dump::read_dump;
use cms_wp::php::{PhpValue, unserialize};

#[test]
fn the_plugin_fixture_dump_reads() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/wp-plugins/site.sql");
    let file = std::fs::File::open(path).unwrap();
    let dump = read_dump(
        BufReader::new(file),
        &[
            "posts",
            "postmeta",
            "options",
            "terms",
            "term_taxonomy",
            "redirection_items",
            "redirection_groups",
        ],
    )
    .unwrap();
    assert_eq!(dump.prefix, "wp_");
    let count = |ty: &str| {
        dump.rows("posts")
            .iter()
            .filter(|r| r["post_type"].as_deref() == Some(ty))
            .count()
    };
    assert_eq!(count("acf-field-group"), 3);
    assert_eq!(count("wpcf7_contact_form"), 2);
    assert_eq!(count("flamingo_inbound"), 3);
    assert_eq!(dump.rows("redirection_items").len(), 7);
    assert!(dump.has("redirection_groups"));
    let cptui = dump.option("cptui_post_types").unwrap();
    match unserialize(cptui.as_bytes()).unwrap() {
        PhpValue::Array(entries) => assert_eq!(entries.len(), 3),
        other => panic!("{other:?}"),
    }
    let meta = dump.postmeta();
    assert!(
        meta.values()
            .flatten()
            .any(|(k, v)| k == "_capacity" && v == "field_capacity")
    );
    assert!(
        meta.values()
            .flatten()
            .any(|(k, _)| k == "_yoast_wpseo_metadesc")
    );
    // The secret a plugin generated was blanked by the generator.
    assert_eq!(dump.option("mcp_jwt_secret"), Some("fixture-not-a-secret"));
}
