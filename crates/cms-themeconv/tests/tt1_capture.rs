//! DoD 7.2 (E16b-08, E16b-09): Twenty Twenty-One, a classic theme, converts
//! through render-capture: its capture (fixtures/theme-capture, generated
//! from the theme running in WordPress) becomes an abstract description,
//! then an original theme that loads, meets AA and comes with a gap report.
use std::path::Path;

use cms_themeconv::extract::{contrast, extract, parse_rgb};

fn capture() -> serde_json::Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/theme-capture/twentytwentyone.capture.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[test]
fn twenty_twenty_one_converts_through_render_capture() {
    let a = extract(&capture()).unwrap();
    eprintln!("{}", serde_json::to_string_pretty(&a).unwrap());
    // Twenty Twenty-One: a pale green page, dark text, system fonts.
    assert!(
        ["near-black", "dark-gray"].contains(&a.palette_roles.text.as_str()),
        "{:?}",
        a.palette_roles
    );
    assert_eq!(a.palette_roles.background, "light-tinted-green");
    assert!(a.palette_roles.contrast_ratio_text_bg >= 7.0);
    assert_eq!(a.typography.body.classification, "system-sans");
    assert!(
        a.components.iter().any(|c| c == "search-form"),
        "{:?}",
        a.components
    );
    // No source values leave the extraction: no hex, URL or font name.
    let json = serde_json::to_string(&a).unwrap();
    for leak in ["#", "http", "rgb(", "Segoe", "BlinkMac", "twentytwentyone"] {
        assert!(!json.contains(leak), "{leak} in {json}");
    }

    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("tt1");
    let report = cms_themeconv::generate::generate(
        &a,
        &out,
        "inspired",
        "Inspired",
        serde_json::json!({"path": "render-capture", "name": "Twenty Twenty-One"}),
    )
    .unwrap();
    assert_eq!(report.summary.unmapped, 0);
    assert!(report.summary.templates >= 6);
    assert!(
        !report.not_migrated.is_empty(),
        "the gap report lists what didn't come across"
    );
    let theme = cms_theme::theme::Theme::load(&out).unwrap();
    for t in ["home", "article", "page", "archive", "search", "404"] {
        assert!(theme.template(t).is_some(), "{t}");
    }
    // AA: text and links on the background.
    let tokens = theme.tokens();
    let c = |k: &str| {
        let h = tokens["color"]["light"][k].as_str().unwrap();
        let n = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap();
        parse_rgb(&format!("rgb({}, {}, {})", n(1), n(3), n(5))).unwrap()
    };
    assert!(contrast(c("contrast"), c("base")) >= 4.5);
    assert!(contrast(c("primary"), c("base")) >= 4.5);
}
