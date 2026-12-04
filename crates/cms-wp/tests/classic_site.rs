//! E14-07 on the M5 fixture site's classic content: shortcode mappers, the
//! shortcodes that stay unmapped (and are reported), and oEmbed lines.

use cms_wp::{AttachmentIndex, ConvertContext, WarningKind, convert_content};
use serde_json::Value;

fn site() -> cms_wp::Wxr {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/wp-site/site.xml"
    );
    cms_wp::parse_wxr(std::io::BufReader::new(std::fs::File::open(path).unwrap())).unwrap()
}

fn converted(wxr: &cms_wp::Wxr, slug: &str) -> cms_wp::Converted {
    let idx = AttachmentIndex::from_items(&wxr.items);
    let item = wxr.items.iter().find(|i| i.post_name == slug).unwrap();
    convert_content(
        &item.content,
        &ConvertContext {
            attachments: &idx,
            post_id: item.post_id,
            reusable: None,
        },
    )
}

fn types(doc: &Value) -> Vec<&str> {
    doc["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["type"].as_str().unwrap())
        .collect()
}

fn unsupported(c: &cms_wp::Converted) -> Vec<String> {
    let mut v: Vec<String> = c
        .warnings
        .iter()
        .filter(|w| w.kind == WarningKind::UnsupportedShortcode)
        .map(|w| w.name.clone())
        .collect();
    v.sort();
    v
}

#[test]
fn every_wordpress_shortcode_maps_and_the_rest_are_listed() {
    let wxr = site();
    let c = converted(&wxr, "shortcode-zoo");
    let t = types(&c.doc);
    for want in ["embed", "audio", "video", "gallery", "image"] {
        assert!(t.contains(&want), "{want} in {t:?}");
    }
    let nodes = c.doc["content"].as_array().unwrap();
    let audio = nodes.iter().find(|n| n["type"] == "audio").unwrap();
    assert_eq!(
        audio["attrs"]["src"],
        "https://media.example.org/podcast-episode-1.mp3"
    );
    let video = nodes.iter().find(|n| n["type"] == "video").unwrap();
    assert_eq!(
        (
            video["attrs"]["width"].as_u64(),
            video["attrs"]["height"].as_u64()
        ),
        (Some(640), Some(360))
    );
    let gallery = nodes.iter().find(|n| n["type"] == "gallery").unwrap();
    assert_eq!(gallery["attrs"]["images"].as_array().unwrap().len(), 3);
    assert_eq!(gallery["attrs"]["columns"], 3);
    // The linked [caption]: an image with its caption.
    assert!(
        nodes
            .iter()
            .any(|n| n["type"] == "image" && n["attrs"]["caption"] == "Ferris, linked")
    );
    // The escaped [[gallery]] is literal text, not a gallery.
    assert!(c.doc.to_string().contains("[gallery]"));
    // Plugin shortcodes stay as text and are listed, nested ones included once each.
    assert_eq!(
        unsupported(&c),
        ["acme_button", "acme_tabs", "unknown_widget"]
    );
}

#[test]
fn oembed_lines_become_embeds_and_inline_urls_stay_text() {
    let wxr = site();
    let c = converted(&wxr, "oembed-lines");
    let embeds: Vec<&str> = c.doc["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["type"] == "embed")
        .map(|n| n["attrs"]["provider"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        embeds,
        ["youtube", "youtube", "vimeo", "twitter", "wordpress-tv"]
    );
    let text = c.doc.to_string();
    assert!(text.contains("stays a link: https://www.youtube.com/watch?v=dQw4w9WgXcQ in text"));
}

#[test]
fn classic_paragraphs_follow_wpautop() {
    let wxr = site();
    let c = converted(&wxr, "classic-editor-post");
    let t = types(&c.doc);
    assert_eq!(t[0], "paragraph");
    // "line break and" sits in the first paragraph after a hard break, as wpautop's <br />.
    let first = &c.doc["content"][0]["content"];
    assert!(
        first
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["type"] == "hardBreak")
    );
    assert!(t.contains(&"bulletList") && t.contains(&"embed"));
    assert_eq!(unsupported(&c), ["unknown_widget"]);
}
