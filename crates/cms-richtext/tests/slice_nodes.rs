//! Content-slice nodes and robustness (snapshot tests).

use cms_richtext::{plain_text, render, render_with_warnings};
use serde_json::json;

#[test]
fn image_plain_and_captioned() {
    insta::assert_snapshot!(render(&json!({"type":"doc","content":[
        {"type":"image","attrs":{"src":"/media/ab/x.jpg","alt":"A \"q\"","title":null,"width":640,"height":"480","mediaId":"m1"}},
        {"type":"image","attrs":{"src":"/media/ab/y.jpg","alt":"","caption":"Our <office>"}}
    ]})));
}

#[test]
fn legacy_html_is_sanitised() {
    insta::assert_snapshot!(render(&json!({"type":"legacyHtml","attrs":{
        "html":"<div class=\"callout\" onclick=\"alert(1)\"><script>alert('x')</script>Custom <b>HTML</b> <img src=x onerror=alert(1)></div>",
        "source":"block:core/html"
    }})));
}

#[test]
fn embed_and_gallery() {
    insta::assert_snapshot!(render(&json!({"type":"doc","content":[
        {"type":"embed","attrs":{"url":"https://www.youtube.com/watch?v=dQw4w9WgXcQ","provider":"youtube"}},
        {"type":"embed","attrs":{"url":"javascript:alert(1)"}},
        {"type":"gallery","attrs":{"columns":2,"images":[{"src":"/media/a.jpg","alt":"A","mediaId":"1"},{"src":"/media/b.jpg"}]}}
    ]})));
}

#[test]
fn audio_and_video_players() {
    insta::assert_snapshot!(render(&json!({"type":"doc","content":[
        {"type":"audio","attrs":{"src":"https://media.example.org/a.mp3"}},
        {"type":"audio","attrs":{"src":"javascript:alert(1)"}},
        {"type":"video","attrs":{"src":"/media/v.mp4","width":"640","height":"36\"0","poster":"data:x"}}
    ]})));
}

#[test]
fn unknown_nodes_render_children_and_warn() {
    let out = render_with_warnings(&json!({"type":"doc","content":[
        {"type":"callout","content":[{"type":"paragraph","content":[{"type":"text","text":"inside"}]}]},
        {"type":"paragraph","content":[{"type":"text","text":"x","marks":[{"type":"highlight"},{"type":"bold"}]}]},
        {"notype":true},
        "a string",
        {"type":"heading","content":[{"type":"text","text":"no level"}]}
    ]}));
    insta::assert_snapshot!(out.html);
    assert_eq!(out.warnings.len(), 3, "{:?}", out.warnings);
}

#[test]
fn deep_documents_do_not_overflow() {
    let mut node = json!({"type":"text","text":"deep"});
    for _ in 0..2_000 {
        let mut m = serde_json::Map::new();
        m.insert("type".into(), json!("blockquote"));
        m.insert("content".into(), serde_json::Value::Array(vec![node]));
        node = serde_json::Value::Object(m);
    }
    let out = render_with_warnings(&node);
    assert!(out.html.starts_with("<blockquote>"));
    assert!(!out.warnings.is_empty());
    let _ = plain_text(&node);
    // Dropping a 2k-deep Value is recursive in serde_json; leak it in the test.
    std::mem::forget(node);
}

#[test]
fn garbage_input_never_panics() {
    for v in [
        json!(null),
        json!(1),
        json!([]),
        json!({"type":1}),
        json!({"type":"image"}),
        json!({"type":"orderedList","attrs":{"start":"x"}}),
        json!({"type":"gallery","attrs":{"images":"no"}}),
    ] {
        let _ = render(&v);
        let _ = plain_text(&v);
    }
}
