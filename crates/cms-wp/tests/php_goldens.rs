//! E14-03: the unserializer agrees with PHP on every serialized value WordPress
//! stored in the M5 fixture site. `fixtures/wp-site/serialized.json` holds
//! PHP 8.3's own `unserialize(…, ['allowed_classes' => ['stdClass']])` +
//! `json_encode` result for each (written by build-site.php).

use cms_wp::php::{UnserializeError, unserialize};
use serde_json::Value;

const GOLDENS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/wp-site/serialized.json"
);

#[test]
fn matches_php_on_every_value_wordpress_stored() {
    let goldens: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(GOLDENS).unwrap()).unwrap();
    assert!(goldens.len() >= 50, "{} goldens", goldens.len());
    let mut wrong = Vec::new();
    for g in &goldens {
        let source = g["source"].as_str().unwrap();
        let got = unserialize(g["serialized"].as_str().unwrap().as_bytes());
        let ok = match (g["outcome"].as_str().unwrap(), &got) {
            ("ok", Ok(v)) => v.to_json() == g["json"],
            ("refused", Err(UnserializeError::Object { .. })) => true,
            ("malformed", Err(e)) => !matches!(e, UnserializeError::Object { .. }),
            _ => false,
        };
        if !ok {
            wrong.push(format!("{source}: PHP {}, ours {got:?}", g["outcome"]));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} disagreements:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn the_refusal_names_the_class() {
    let goldens: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(GOLDENS).unwrap()).unwrap();
    let g = goldens
        .iter()
        .find(|g| g["outcome"] == "refused")
        .expect("a refused golden");
    let err = unserialize(g["serialized"].as_str().unwrap().as_bytes()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "objects are not allowed (`O:` of class `Acme_Widget` at byte 0)"
    );
}
