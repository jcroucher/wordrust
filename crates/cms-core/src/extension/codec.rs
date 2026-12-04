//! The payload codec at the module boundary: CBOR via `minicbor-serde`
//! (PLAN §21 item 5). REST and MCP speak JSON; modules get CBOR.
//!
//! Never encode a `serde_json::Value` with plain `minicbor_serde::to_vec`: it
//! serialises JSON `null` (a serde unit) as an empty CBOR array, and an `Option`
//! field then fails to decode (found in S3). [`json_to_cbor`] maps `null` to CBOR
//! `null`.

use serde::Serialize;
use serde::ser::{SerializeMap, SerializeSeq};
use serde_json::Value;

/// Encodes a JSON value as CBOR, with JSON `null` as CBOR `null`.
pub fn json_to_cbor(value: &Value) -> Vec<u8> {
    to_cbor(&NullAsNone(value))
}

/// Encodes any serde value as CBOR. Use [`json_to_cbor`] for `serde_json::Value`.
pub fn to_cbor<T: Serialize + ?Sized>(value: &T) -> Vec<u8> {
    // Encoding into a Vec can't fail for well-formed serde values; a custom
    // Serialize impl that errors is a programming error.
    minicbor_serde::to_vec(value).unwrap_or_default()
}

/// Decodes CBOR into JSON. CBOR `null` (and undefined) become JSON `null`;
/// byte strings become arrays of numbers.
pub fn cbor_to_json(bytes: &[u8]) -> Result<Value, String> {
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    minicbor_serde::from_slice(bytes).map_err(|e| format!("invalid CBOR payload: {e}"))
}

struct NullAsNone<'a>(&'a Value);

impl Serialize for NullAsNone<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Null => s.serialize_none(),
            Value::Bool(b) => s.serialize_bool(*b),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    s.serialize_i64(i)
                } else if let Some(u) = n.as_u64() {
                    s.serialize_u64(u)
                } else {
                    s.serialize_f64(n.as_f64().unwrap_or(f64::NAN))
                }
            }
            Value::String(x) => s.serialize_str(x),
            Value::Array(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(&NullAsNone(item))?;
                }
                seq.end()
            }
            Value::Object(map) => {
                let mut m = s.serialize_map(Some(map.len()))?;
                for (k, v) in map {
                    m.serialize_entry(k, &NullAsNone(v))?;
                }
                m.end()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::json;

    #[test]
    fn json_round_trips() {
        let v = json!({ "a": 1, "b": [true, null, "x"], "c": { "d": -2.5 }, "e": null });
        assert_eq!(cbor_to_json(&json_to_cbor(&v)).unwrap(), v);
    }

    #[test]
    fn null_decodes_into_an_option() {
        #[derive(Deserialize)]
        struct T {
            note: Option<String>,
        }
        let t: T = minicbor_serde::from_slice(&json_to_cbor(&json!({ "note": null }))).unwrap();
        assert!(t.note.is_none());
    }

    #[test]
    fn empty_payload_is_null() {
        assert_eq!(cbor_to_json(&[]).unwrap(), Value::Null);
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(cbor_to_json(&[0xff, 0x00, 0x13]).is_err());
    }
}
