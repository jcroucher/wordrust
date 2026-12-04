//! DoD 7.1 (E16b-04, E16b-07): Twenty Twenty-Five converts with ≥ 90% of its
//! templates mapped, into a theme that loads; the report lists the rest.
use std::path::Path;

#[test]
fn twenty_twenty_five_converts() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/themes/twentytwentyfive");
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("tt5");
    let report = cms_themeconv::convert_block_theme(&src, &out, &Default::default()).unwrap();
    let s = &report.summary;
    eprintln!("{}", serde_json::to_string_pretty(&report).unwrap());
    assert!(s.templates >= 8, "{s:?}");
    assert!(s.mapped_pct >= 90.0, "{s:?}");
    assert_eq!(s.unmapped, 0, "{:#?}", report.templates);
    let theme = cms_theme::theme::Theme::load(&out).unwrap();
    for t in [
        "home",
        "archive",
        "404",
        "article",
        "page",
        "search",
        "index",
        "page.no-title",
    ] {
        assert!(theme.template(t).is_some(), "missing {t}");
    }
    assert_eq!(theme.variants("core.page"), ["default", "no-title"]);
    assert_eq!(report.patterns.failed, Vec::<String>::new());
    assert!(
        report.fonts.iter().all(|f| f.action == "copied"),
        "{:#?}",
        report.fonts
    );
    assert!(
        out.join("assets/fonts/manrope/Manrope-VariableFont_wght.woff2")
            .is_file()
    );
    assert!(
        report
            .not_migrated
            .iter()
            .any(|n| n.starts_with("functions.php"))
    );
    assert!(out.join("conversion-report.json").is_file());
}
