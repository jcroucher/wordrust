//! E16b-10 / DoD 7.3: a theme made from someone's site keeps its source's
//! fingerprints (`design-source.json`), and the checks gate's
//! `design-safety` step fails a later change that copies the source.

use builder::checks::{StepStatus, design_safety};
use cms_themeconv::safety::{Source, css_blocks, shingles};

#[test]
fn the_gate_fails_a_change_that_copies_the_source() {
    let tmp = tempfile::tempdir().unwrap();
    let theme = tmp.path().join("themes/inspired");
    std::fs::create_dir_all(theme.join("assets")).unwrap();
    let source = Source {
        format: 1,
        text: shingles("Acme Widgets makes the finest hand built widgets in the whole wide world"),
        css_blocks: css_blocks(
            ".acme-hero { background: linear-gradient(red, blue); padding: 4rem 2rem; }",
        ),
        assets: Default::default(),
        brands: ["acme widgets".to_string()].into(),
    };
    std::fs::write(
        theme.join("design-source.json"),
        serde_json::to_string(&source).unwrap(),
    )
    .unwrap();
    std::fs::write(theme.join("assets/theme.css"), ".hero { padding: 2rem; }").unwrap();
    // No theme made from a site: no step.
    assert!(design_safety(&tmp.path().join("nothing")).is_none());

    let step = design_safety(tmp.path()).unwrap();
    assert_eq!(step.status, StepStatus::Passed, "{step:#?}");

    // An edit pastes the source's CSS and names it.
    std::fs::write(
        theme.join("assets/theme.css"),
        ".acme-hero {\n  background: linear-gradient(red, blue);\n  padding: 4rem 2rem;\n}\n/* like Acme Widgets */",
    )
    .unwrap();
    let step = design_safety(tmp.path()).unwrap();
    assert_eq!(step.status, StepStatus::Failed);
    let messages: Vec<&str> = step
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert!(
        messages.iter().any(|m| m.starts_with("no copied CSS")),
        "{messages:#?}"
    );
    assert!(
        messages.iter().any(|m| m.starts_with("no brand")),
        "{messages:#?}"
    );
}
