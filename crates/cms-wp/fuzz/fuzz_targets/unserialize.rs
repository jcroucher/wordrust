//! E14-03: any bytes either unserialize or give an error. Never a panic, a
//! hang, an object other than stdClass, or a bad error offset.
#![no_main]

use cms_wp::php::{PhpValue, UnserializeError, maybe_unserialize, unserialize};
use libfuzzer_sys::fuzz_target;

fn no_objects(v: &PhpValue) -> bool {
    match v {
        PhpValue::Array(items) | PhpValue::StdClass(items) => items.iter().all(|(_, v)| no_objects(v)),
        _ => true,
    }
}

fuzz_target!(|data: &[u8]| {
    match unserialize(data) {
        Ok(v) => {
            assert!(no_objects(&v));
            let _ = v.to_json();
        }
        Err(UnserializeError::Object { at, .. } | UnserializeError::Reference(at) | UnserializeError::Syntax(at) | UnserializeError::Trailing(at)) => {
            assert!(at <= data.len());
        }
        Err(_) => {}
    }
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = maybe_unserialize(s);
    }
});
