//! Property tests: no input panics, and PHP serialization round-trips.

use cms_wp::php::{PhpKey, PhpValue, unserialize};
use cms_wp::{AttachmentIndex, ConvertContext, convert_content};
use proptest::prelude::*;

fn serialize(v: &PhpValue, out: &mut Vec<u8>) {
    match v {
        PhpValue::Null => out.extend_from_slice(b"N;"),
        PhpValue::Bool(b) => out.extend_from_slice(format!("b:{};", u8::from(*b)).as_bytes()),
        PhpValue::Int(i) => out.extend_from_slice(format!("i:{i};").as_bytes()),
        PhpValue::Float(f) => out.extend_from_slice(format!("d:{f};").as_bytes()),
        PhpValue::Str(s) => {
            out.extend_from_slice(format!("s:{}:\"", s.len()).as_bytes());
            out.extend_from_slice(s);
            out.extend_from_slice(b"\";");
        }
        PhpValue::Array(items) | PhpValue::StdClass(items) => {
            if matches!(v, PhpValue::StdClass(_)) {
                out.extend_from_slice(br#"O:8:"stdClass":"#);
                out.extend_from_slice(format!("{}:{{", items.len()).as_bytes());
            } else {
                out.extend_from_slice(format!("a:{}:{{", items.len()).as_bytes());
            }
            for (k, v) in items {
                match k {
                    PhpKey::Int(i) => out.extend_from_slice(format!("i:{i};").as_bytes()),
                    PhpKey::Str(s) => serialize(&PhpValue::Str(s.as_bytes().to_vec()), out),
                }
                serialize(v, out);
            }
            out.push(b'}');
        }
    }
}

fn php_value() -> impl Strategy<Value = PhpValue> {
    let leaf = prop_oneof![
        Just(PhpValue::Null),
        any::<bool>().prop_map(PhpValue::Bool),
        any::<i64>().prop_map(PhpValue::Int),
        (-1e9f64..1e9).prop_map(PhpValue::Float),
        proptest::collection::vec(any::<u8>(), 0..20).prop_map(PhpValue::Str),
    ];
    leaf.prop_recursive(4, 64, 8, |inner| {
        proptest::collection::vec(
            (
                prop_oneof![
                    any::<i64>().prop_map(PhpKey::Int),
                    "[a-z\"; ]{0,6}".prop_map(PhpKey::Str)
                ],
                inner,
            ),
            0..6,
        )
        .prop_flat_map(|items| {
            prop_oneof![
                Just(PhpValue::Array(items.clone())),
                Just(PhpValue::StdClass(items)),
            ]
        })
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn php_round_trip(v in php_value()) {
        let mut bytes = Vec::new();
        serialize(&v, &mut bytes);
        let back = unserialize(&bytes).expect("round trip");
        // Floats print with Rust formatting; compare through JSON to allow that.
        prop_assert_eq!(back.to_json(), v.to_json());
    }

    #[test]
    fn unserialize_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
        let _ = unserialize(&bytes);
    }

    #[test]
    fn content_pipeline_never_panics(s in "(<!-- /?wp:[a-z/-]{0,12} ?(\\{[^}]{0,10}\\})? ?/?-->|\\[/?[a-z_]{0,8}[^\\]]{0,10}\\]?|<[a-z/]{0,6}[^>]{0,10}>?|[a-z \n]{0,10}|https://youtu.be/x\n){0,25}") {
        let idx = AttachmentIndex::default();
        let c = convert_content(&s, &ConvertContext { attachments: &idx, post_id: 1, reusable: None });
        let _ = cms_richtext::render(&c.doc);
        let _ = cms_wp::wpautop::wpautop(&s, true);
        let _ = cms_wp::shortcodes::find_shortcodes(&s);
    }

    #[test]
    fn wxr_parser_never_panics(s in "(<[a-z:]{1,12}>|</[a-z:]{1,12}>|<!\\[CDATA\\[[^\\]]{0,8}\\]\\]>|&[a-z#0-9]{0,6};|[a-z <>&]{0,8}){0,40}") {
        let _ = cms_wp::parse_wxr(s.as_bytes());
    }

    /// E02-10: malformed hashes in every family WordPress accepts never panic
    /// and never verify.
    #[test]
    fn password_verifiers_never_panic(
        prefix in prop_oneof![Just("$wp$2y$"), Just("$wp$2"), Just("$P$"), Just("$H$"), Just("$2y$"), Just("$2a$"), Just("")],
        rest in "[./0-9A-Za-z$]{0,70}",
        pw in ".{0,40}",
    ) {
        let hash = format!("{prefix}{rest}");
        let ok = cms_wp::verify_wp_password(&pw, &hash);
        // A random string is never a valid hash of a random password (32 hex
        // characters are MD5, and hitting one by chance is out of reach).
        prop_assert!(!ok || hash.len() == 32);
    }

    #[test]
    fn upload_urls_never_panic(s in "(https?://[a-z.]{1,8})?/wp-content/uploads/[a-z0-9%/._-]{0,30}") {
        let _ = cms_wp::parse_upload_url(&s);
    }
}
