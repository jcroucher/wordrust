//! `cms contracts diff` golden fixtures (E08-10): each directory under
//! `tests/fixtures/contracts/` holds `old.json` and `new.json` registries and
//! the `expected.txt` report. `CMS_UPDATE_GOLDEN=1` rewrites the reports
//! (review the diff before committing).

use std::path::Path;

use cms_core::extension::contracts::{self, Deprecation};
use serde_json::Value;

fn read(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn report(old: &Value, new: &Value) -> String {
    let findings = contracts::diff(old, new);
    let mut out: String = findings.iter().map(|f| format!("{f}\n")).collect();
    out.push_str(if contracts::is_breaking(&findings) {
        "result: breaking\n"
    } else {
        "result: compatible\n"
    });
    out
}

#[test]
fn golden_diffs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/contracts");
    let update = std::env::var_os("CMS_UPDATE_GOLDEN").is_some();
    let mut cases: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    cases.sort();
    assert!(cases.len() >= 10, "fixtures missing from {}", dir.display());
    let mut wrong = Vec::new();
    for case in cases {
        let got = report(&read(&case.join("old.json")), &read(&case.join("new.json")));
        let expected = case.join("expected.txt");
        if update {
            std::fs::write(&expected, &got).unwrap();
            continue;
        }
        let want = std::fs::read_to_string(&expected).unwrap_or_default();
        if got != want {
            wrong.push(format!(
                "{}:\n--- expected\n{want}--- got\n{got}",
                case.file_name().unwrap().to_string_lossy()
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_acceptance_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/contracts");
    let breaking = |case: &str| {
        let d = dir.join(case);
        contracts::is_breaking(&contracts::diff(
            &read(&d.join("old.json")),
            &read(&d.join("new.json")),
        ))
    };
    // Adding a required field in a minor fails; an optional one with the bump doesn't.
    assert!(breaking("required-field-in-a-minor"));
    assert!(!breaking("optional-field-with-a-minor-bump"));
    // Removing a contract without a deprecation fails, and so does removing
    // it before two core minors have passed.
    assert!(breaking("removed-without-deprecation"));
    assert!(breaking("removed-before-the-deprecation-window-ends"));
    assert!(!breaking("removed-after-the-deprecation-window"));
    // The same registry is no change at all.
    let same = read(&dir.join("required-field-in-a-minor/old.json"));
    assert!(contracts::diff(&same, &same).is_empty());
}

#[test]
fn a_deprecation_is_removable_two_core_minors_later() {
    let d = Deprecation {
        since: "0.6.2".into(),
        replacement: Some("events.rsvp@2".into()),
        note: None,
    };
    assert_eq!(d.removal().as_deref(), Some("0.8"));
    assert_eq!(d.to_json()["removal"], "0.8");
    assert_eq!(contracts::core_minor("1.12.0-beta"), Some((1, 12)));
    assert_eq!(contracts::core_minor("soon"), None);
}

#[cfg(unix)]
#[test]
fn a_checkout_with_a_symlink_is_refused() {
    use std::os::unix::fs::symlink;
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(outside.join("schemas")).unwrap();
    std::fs::write(
        outside.join("module.toml"),
        "id = \"shop\"\nversion = \"1.0.0\"\ncontract = \"cms@1\"\nlicense = \"MIT\"\n",
    )
    .unwrap();

    // A module directory that's a link out of the checkout.
    let site = tmp.path().join("site");
    std::fs::create_dir_all(site.join("modules")).unwrap();
    symlink(&outside, site.join("modules/shop")).unwrap();
    let err = contracts::load_registry(&core, &site).unwrap_err();
    assert!(format!("{err:#}").contains("symlink"), "{err:#}");

    // A schema file that's a link.
    let site = tmp.path().join("site2");
    std::fs::create_dir_all(site.join("schemas")).unwrap();
    std::fs::write(outside.join("x.toml"), "").unwrap();
    symlink(outside.join("x.toml"), site.join("schemas/x.toml")).unwrap();
    let err = contracts::load_registry(&core, &site).unwrap_err();
    assert!(format!("{err:#}").contains("symlink"), "{err:#}");

    // Without links it loads.
    let plain = tmp.path().join("plain");
    std::fs::create_dir_all(plain.join("modules/shop")).unwrap();
    std::fs::copy(
        outside.join("module.toml"),
        plain.join("modules/shop/module.toml"),
    )
    .unwrap();
    let reg = contracts::load_registry(&core, &plain).unwrap();
    assert!(reg["modules"]["shop"].is_object());
}
