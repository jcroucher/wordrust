//! End-to-end over the real WordPress 7.1.3 export in fixtures/wp.

use cms_wp::{AttachmentIndex, ConvertContext, WarningKind, convert_content, parse_wxr};
use serde_json::Value;
use std::collections::BTreeMap;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/wp");

fn fixture() -> cms_wp::Wxr {
    let f = std::fs::File::open(format!("{DIR}/basic-site.xml")).expect("fixture");
    parse_wxr(std::io::BufReader::new(f)).expect("parse")
}

fn types(doc: &Value) -> Vec<String> {
    doc["content"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|n| n["type"].as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn parses_channel_authors_terms_and_items() {
    let w = fixture();
    assert_eq!(w.channel.title, "Fixture Site");
    assert_eq!(w.channel.base_site_url, "https://fixture.example.test");
    assert_eq!(w.channel.wxr_version, "1.2");
    assert_eq!(w.authors.len(), 2);
    assert_eq!(w.authors[1].display_name, "Eddie Editor");
    let mut by_type: BTreeMap<&str, usize> = BTreeMap::new();
    for i in &w.items {
        *by_type.entry(i.post_type.as_str()).or_default() += 1;
    }
    assert_eq!(by_type.get("post"), Some(&13));
    assert_eq!(by_type.get("page"), Some(&8));
    assert_eq!(by_type.get("attachment"), Some(&4));
    assert_eq!(by_type.get("nav_menu_item"), Some(&1));
    let cats: Vec<_> = w
        .terms
        .iter()
        .filter(|t| t.taxonomy == "category")
        .map(|t| t.slug.as_str())
        .collect();
    assert_eq!(cats.len(), 4);
    let rust = w
        .terms
        .iter()
        .find(|t| t.slug == "rust-guides")
        .expect("rust-guides");
    assert_eq!(rust.parent, "guides");
    assert_eq!(
        w.terms.iter().filter(|t| t.taxonomy == "post_tag").count(),
        4
    );

    let draft = w
        .items
        .iter()
        .find(|i| i.post_name == "draft-post")
        .expect("draft");
    assert!(draft.post_date_gmt.is_none());
    assert_eq!(
        draft.date_utc().map(|d| d.to_string()).as_deref(),
        Some("2024-08-15 08:00:00")
    );
    let yoast = w
        .items
        .iter()
        .find(|i| i.post_name == "yoast-post")
        .expect("yoast");
    assert_eq!(
        yoast.meta("_yoast_wpseo_metadesc"),
        Some("Meta description from Yoast.")
    );
    let hello = w
        .items
        .iter()
        .find(|i| i.post_name == "hello-rust")
        .expect("hello");
    assert_eq!(hello.excerpt, "A short hand-written excerpt.");
    assert_eq!(
        hello
            .terms_in("post_tag")
            .map(|t| t.slug.as_str())
            .collect::<Vec<_>>(),
        vec!["rust"]
    );
    assert_eq!(hello.comments.len(), 1);
    let team = w
        .items
        .iter()
        .find(|i| i.post_name == "team")
        .expect("team");
    let about = w
        .items
        .iter()
        .find(|i| i.post_name == "about")
        .expect("about");
    assert_eq!(team.post_parent, about.post_id);
}

#[test]
fn attachments_index() {
    let w = fixture();
    let idx = AttachmentIndex::from_items(&w.items);
    assert_eq!(idx.len(), 4);
    let harbour = idx.iter().find(|a| a.title == "harbour").expect("harbour");
    assert_eq!(harbour.file.as_deref(), Some("2024/03/harbour-scaled.jpg"));
    assert_eq!(
        harbour.original_file.as_deref(),
        Some("2024/03/harbour.jpg")
    );
    assert_eq!(harbour.width, Some(2560));
    assert_eq!(harbour.alt, "A harbour at dawn");
    assert_eq!(harbour.source_files()[0], "2024/03/harbour.jpg");
    // Every size variant URL resolves to the same attachment, and every source file exists.
    for size in &harbour.sizes {
        let url = format!("https://fixture.example.test/wp-content/uploads/{size}");
        assert_eq!(
            idx.find_by_url(&url).map(|a| a.id),
            Some(harbour.id),
            "{url}"
        );
    }
    for a in idx.iter() {
        let f = a.source_files().into_iter().next().expect("a file");
        assert!(
            std::path::Path::new(&format!("{DIR}/uploads/{f}")).exists(),
            "{f}"
        );
    }
}

#[test]
fn converts_every_post_and_page() {
    let w = fixture();
    let idx = AttachmentIndex::from_items(&w.items);
    let mut converted = 0;
    for item in w
        .items
        .iter()
        .filter(|i| i.post_type == "post" || i.post_type == "page")
    {
        let ctx = ConvertContext {
            attachments: &idx,
            post_id: item.post_id,
            reusable: None,
        };
        let c = convert_content(&item.content, &ctx);
        assert_eq!(c.doc["type"], "doc");
        let html = cms_richtext::render(&c.doc);
        assert!(!html.contains("<script"), "{}: {html}", item.post_name);
        assert!(!html.contains("onclick"), "{}: {html}", item.post_name);
        converted += 1;
    }
    assert_eq!(converted, 21);
}

fn convert(w: &cms_wp::Wxr, slug: &str) -> cms_wp::Converted {
    let idx = AttachmentIndex::from_items(&w.items);
    let item = w.items.iter().find(|i| i.post_name == slug).expect(slug);
    convert_content(
        &item.content,
        &ConvertContext {
            attachments: &idx,
            post_id: item.post_id,
            reusable: None,
        },
    )
}

#[test]
fn block_post_mapping() {
    let w = fixture();
    let c = convert(&w, "hello-rust");
    assert_eq!(
        types(&c.doc),
        vec!["paragraph", "codeBlock", "blockquote", "image"]
    );
    assert_eq!(
        c.doc["content"][1]["content"][0]["text"],
        "fn main() {\n    println!(\"hello & welcome\");\n}"
    );
    assert_eq!(c.doc["content"][3]["attrs"]["alt"], "Ferris the crab");
    assert!(
        c.doc["content"][3]["attrs"]["src"]
            .as_str()
            .is_some_and(|s| s.ends_with("ferris-300x225.jpg"))
    );
    assert!(c.doc["content"][3]["attrs"]["wpId"].as_u64().is_some());
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);

    let c = convert(&w, "about");
    assert_eq!(
        types(&c.doc),
        vec!["paragraph", "image", "heading", "bulletList"]
    );
    assert_eq!(
        c.doc["content"][1]["attrs"]["caption"],
        "Our harbour office"
    );

    let c = convert(&w, "services");
    assert_eq!(
        types(&c.doc),
        vec![
            "heading",
            "paragraph",
            "paragraph",
            "legacyHtml",
            "legacyHtml"
        ]
    );
    let unsupported: Vec<_> = c.warnings.unsupported().map(|w| w.name.clone()).collect();
    assert_eq!(
        unsupported,
        vec!["acme/pricing-table", "acme/newsletter-signup"]
    );

    let c = convert(&w, "benchmarks");
    assert_eq!(
        types(&c.doc),
        vec![
            "heading",
            "image",
            "orderedList",
            "horizontalRule",
            "codeBlock",
            "legacyHtml"
        ]
    );
    assert_eq!(c.doc["content"][2]["attrs"]["start"], 3);
    assert_eq!(
        c.warnings
            .unsupported()
            .map(|w| w.name.as_str())
            .collect::<Vec<_>>(),
        vec!["core/table"]
    );

    let c = convert(&w, "embed-and-html");
    assert_eq!(
        types(&c.doc),
        vec!["embed", "legacyHtml", "gallery", "dynamicBlock"]
    );
    assert_eq!(c.doc["content"][0]["attrs"]["provider"], "youtube");
    assert_eq!(
        c.doc["content"][2]["attrs"]["images"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    let html = c.doc["content"][1]["attrs"]["html"].as_str().unwrap_or("");
    assert!(
        html.contains("Custom <b>HTML</b>") && !html.contains("alert"),
        "{html}"
    );
    // The shortcode is a CF7 form now: no longer unsupported.
    assert_eq!(
        c.warnings
            .iter()
            .filter(|w| w.kind == WarningKind::UnsupportedShortcode)
            .count(),
        0
    );

    let c = convert(&w, "team");
    assert_eq!(types(&c.doc), vec!["paragraph", "paragraph"]);
}

#[test]
fn classic_post_mapping() {
    let w = fixture();
    let c = convert(&w, "classic-editor-post");
    assert_eq!(
        types(&c.doc),
        vec![
            "paragraph",
            "image",
            "embed",
            "gallery",
            "bulletList",
            "legacyHtml"
        ]
    );
    assert_eq!(
        cms_richtext::render(
            &serde_json::json!({"type":"doc","content":[c.doc["content"][0].clone()]})
        ),
        "<p>This post was written in the classic editor.<br>It has a line break and <strong>bold text</strong>.</p>"
    );
    assert_eq!(c.doc["content"][1]["attrs"]["caption"], "The office in May");
    assert_eq!(c.doc["content"][3]["attrs"]["columns"], 2);
    let gallery_srcs: Vec<_> = c.doc["content"][3]["attrs"]["images"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|i| i["src"].as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(gallery_srcs.len(), 2);
    assert!(gallery_srcs[0].ends_with("ferris.jpg"));
    assert_eq!(
        c.warnings
            .unsupported()
            .map(|w| w.name.as_str())
            .collect::<Vec<_>>(),
        vec!["unknown_widget"]
    );

    // A Contact Form 7 form becomes the form section (E16c-07).
    let c = convert(&w, "contact");
    assert_eq!(
        types(&c.doc),
        vec!["paragraph", "dynamicBlock", "paragraph"]
    );
    assert_eq!(c.doc["content"][1]["attrs"]["block"], "contact-form-7");
    assert_eq!(c.doc["content"][1]["attrs"]["section"], "form");

    let c = convert(&w, "history");
    assert_eq!(types(&c.doc), vec!["paragraph", "paragraph"]);
}

#[test]
fn urls_rewrite_to_new_media() {
    let w = fixture();
    let idx = AttachmentIndex::from_items(&w.items);
    let mut c = convert(&w, "classic-editor-post");
    cms_wp::rewrite_doc_urls(&mut c.doc, &|_, url| {
        idx.find_by_url(url)
            .map(|a| format!("/media/{}/{}", a.id, a.title))
    });
    assert!(
        !c.doc.to_string().contains("wp-content/uploads"),
        "{}",
        c.doc
    );
}

#[test]
fn password_vectors_from_wordpress() {
    let v: Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{DIR}/password-vectors.json")).expect("vectors"),
    )
    .expect("json");
    let pw = v["password"].as_str().expect("pw");
    let wrong = v["wrong_password"].as_str().expect("wrong");
    for key in [
        "wp_hash_password",
        "phpass_portable",
        "bcrypt_plain",
        "stored_editor",
    ] {
        let hash = v[key].as_str().expect(key);
        assert!(cms_wp::verify_wp_password(pw, hash), "{key}");
        assert!(!cms_wp::verify_wp_password(wrong, hash), "{key} wrong");
    }
    assert!(cms_wp::verify_wp_password(
        v["unicode_password"].as_str().expect("u"),
        v["unicode_wp_hash"].as_str().expect("uh")
    ));
    // The pre-hash makes $wp$ hashes safe beyond bcrypt's 72-byte limit.
    let long = v["long_password"].as_str().expect("long");
    let long_hash = v["long_wp_hash"].as_str().expect("lh");
    assert!(cms_wp::verify_wp_password(long, long_hash));
    assert!(!cms_wp::verify_wp_password(&format!("{long}y"), long_hash));
}
