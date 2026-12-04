//! E14-07: the `wpautop` port against WordPress 7.1.3's own `wpautop()` on
//! every classic-editor item of the M5 fixture site and the edge cases in
//! `fixtures/wp-site/wpautop.json` (written by build-site.php).

use serde_json::Value;

#[test]
fn matches_wordpress_on_the_fixture() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/wp-site/wpautop.json"
    );
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let from_items = cases
        .iter()
        .filter(|c| c["source"].as_str().unwrap().starts_with("post:"))
        .count();
    assert!(from_items >= 50, "{from_items} fixture strings");
    let mut wrong = Vec::new();
    for c in &cases {
        let input = c["input"].as_str().unwrap();
        let br = c.get("br").and_then(Value::as_bool).unwrap_or(true);
        let got = cms_wp::wpautop::wpautop(input, br);
        if got != c["output"].as_str().unwrap() {
            wrong.push(format!(
                "{} (br={br})\n  input: {input:?}\n  php:   {:?}\n  ours:  {got:?}",
                c["source"], c["output"]
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} differ:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}
