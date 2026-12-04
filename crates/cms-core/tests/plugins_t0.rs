//! M8 T0 importers (E16c-03 to E16c-07) against the plugin fixture
//! (fixtures/wp-plugins): every source item is mapped or reported (DoD 8.1),
//! and what they produce is valid here.
use std::io::BufReader;
use std::path::Path;

use cms_core::import::plugins::{Status, cf7, cpt_acf, redirection, seo};
use cms_wp::dump::{Dump, read_dump};

fn dump() -> Dump {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/wp-plugins/site.sql");
    read_dump(
        BufReader::new(std::fs::File::open(path).unwrap()),
        &[
            "posts",
            "postmeta",
            "options",
            "terms",
            "term_taxonomy",
            "term_relationships",
            "redirection_items",
            "redirection_groups",
        ],
    )
    .unwrap()
}

#[test]
fn cpt_ui_and_acf_become_types_and_fields() {
    let out = cpt_acf::read(&dump());
    for item in &out.items {
        eprintln!(
            "{:?} {:<10} {} → {}",
            item.status, item.plugin, item.source, item.detail
        );
    }
    assert_eq!(
        out.types.get("event").map(String::as_str),
        Some("site.event")
    );
    assert_eq!(
        out.taxonomies.get("venue").map(String::as_str),
        Some("site.venue")
    );
    // The schemas load, with the core ones, as a valid type set.
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/core");
    let mut sources: Vec<(String, String)> = std::fs::read_dir(&core)
        .unwrap()
        .flatten()
        .map(|e| {
            (
                e.path().display().to_string(),
                std::fs::read_to_string(e.path()).unwrap(),
            )
        })
        .collect();
    sources.extend(out.schemas.iter().map(|(k, v)| (k.clone(), v.clone())));
    let set = cms_schema::load::load_set(&sources)
        .unwrap_or_else(|e| panic!("{e:#?}\n{:#?}", out.schemas));
    let event = set.types.iter().find(|t| t.id == "site.event").unwrap();
    for f in [
        "title",
        "body",
        "excerpt",
        "featured_image",
        "venue",
        "subtitle",
        "capacity",
        "event_status",
        "audience",
        "featured",
        "start_date",
        "starts_at",
        "website",
        "contact_email",
        "details",
        "tickets",
        "speakers",
        "organiser_name",
        "organiser_phone",
    ] {
        assert!(event.fields.contains_key(f), "site.event lacks {f}");
    }
    assert!(
        !event.fields.contains_key("door_code"),
        "passwords aren't imported"
    );
    let guide = set.types.iter().find(|t| t.id == "site.guide").unwrap();
    assert!(guide.fields.contains_key("parent"));
    // Every item is accounted for, and the right ones are reported.
    let reported: Vec<&str> = out
        .items
        .iter()
        .filter(|i| i.status == Status::Reported)
        .map(|i| i.source.as_str())
        .collect();
    assert!(
        reported
            .iter()
            .any(|s| s.starts_with("field group Landing extras")),
        "{reported:?}"
    );
    assert!(
        reported.iter().any(|s| s.starts_with("field door_code")),
        "{reported:?}"
    );
    let groups = out
        .items
        .iter()
        .filter(|i| i.source.starts_with("field group"))
        .count();
    assert_eq!(groups, 3);
    // Pointer rows are skipped; core types keep ACF values in ext.
    assert!(out.fields.iter().any(|r| r.from == "_capacity" && r.action == cms_core::import::plan::FieldAction::Skip));
    let kicker = out
        .fields
        .iter()
        .find(|r| r.post_type == "post" && r.from == "kicker")
        .unwrap();
    assert_eq!(kicker.action, cms_core::import::plan::FieldAction::Ext);
}

#[test]
fn seo_redirection_and_forms_are_accounted_for() {
    let d = dump();
    let seo = seo::read(&d);
    let red = redirection::read(&d);
    let forms = cf7::read(&d);
    for i in seo.report.iter().chain(&red.items).chain(&forms.items) {
        eprintln!(
            "{:?} {:<10} {} → {}",
            i.status, i.plugin, i.source, i.detail
        );
    }
    // Five posts carry SEO; the templates expand for each.
    assert_eq!(seo.items.len(), 5);
    let first = seo
        .items
        .values()
        .find(|s| s.ext.get("focus_keyphrase") == Some(&serde_json::json!("harbour")))
        .unwrap();
    assert_eq!(first.fields["seo_title"], "Yoast one - Plugin Fixture");
    assert!(
        seo.items
            .values()
            .any(|s| s.fields.get("noindex") == Some(&serde_json::json!(true)))
    );
    assert_eq!(
        seo.settings["types"]["post"]["title"],
        "{{ object.title }} {{ seo.separator }} {{ site.title }}"
    );
    // Redirection: two exact, one prefix; four reported.
    assert_eq!(red.rules.len(), 3, "{:#?}", red.rules);
    assert!(
        red.rules
            .iter()
            .any(|r| r.match_kind == "prefix" && r.source == "/blog" && r.target == "/news")
    );
    assert_eq!(
        red.items
            .iter()
            .filter(|i| i.status == Status::Reported)
            .count(),
        4
    );
    // CF7 and Flamingo.
    assert_eq!(forms.forms.len(), 2);
    let booking = forms
        .forms
        .iter()
        .find(|f| f.title == "Event booking")
        .unwrap();
    let names: Vec<&str> = booking
        .fields
        .iter()
        .filter_map(|f| f["name"].as_str())
        .collect();
    assert_eq!(
        names,
        [
            "your_name",
            "your_email",
            "seats",
            "session",
            "extras",
            "how_heard",
            "your_message",
            "terms",
            "ticket_proof"
        ]
    );
    assert_eq!(booking.submit_label, "Book");
    assert_eq!(booking.mail.len(), 2);
    assert!(
        booking.mail[0]["subject"]
            .as_str()
            .unwrap()
            .contains("{{ fields.your_name }}")
    );
    assert!(forms.items.iter().any(
        |i| i.source == "form Event booking: mail attachments" && i.status == Status::Reported
    ));
    // Each converted form is a valid form here.
    for f in &forms.forms {
        let input = f.input().unwrap();
        assert_eq!(cms_core::forms::validate(&input), Ok(()), "{}", f.title);
    }
    let seats = &booking.fields[2];
    assert_eq!(
        (seats["min"].as_f64(), seats["max"].as_f64()),
        (Some(1.0), Some(10.0))
    );
    assert!(
        forms
            .items
            .iter()
            .any(|i| i.source.contains("[quiz") && i.status == Status::Reported)
    );
    assert_eq!(forms.submissions.len(), 3);
    assert!(
        forms
            .submissions
            .iter()
            .all(|s| s.form_slug.as_deref() == Some("contact-form-1")),
        "{:#?}",
        forms.submissions
    );
}
