//! Value types shared by `site-types` and modules, and the payload codec.
//!
//! The codec is CBOR via `minicbor-serde` (S1, PLAN §21 item 5): self-describing,
//! so a reader built against an older or newer `site-types` still decodes records
//! written by the other (releases N and N-1 run side by side, ADR-009).
use core::marker::PhantomData;
use serde::{Deserialize, Serialize};

pub type ObjectId = String;
/// Unix epoch milliseconds, UTC.
pub type DateTime = i64;
/// ISO 8601 date, `YYYY-MM-DD`.
pub type Date = String;
pub type Slug = String;
/// Tiptap/ProseMirror JSON document.
pub type RichText = serde_json::Value;
pub type Json = serde_json::Value;
pub type TermRef = ObjectId;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Draft,
    Pending,
    Private,
    Scheduled,
    Published,
    Archived,
    Trash,
}

/// The built-in user type. Only `id` is visible to modules.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: ObjectId,
}

impl Object for User {
    const TYPE_ID: &'static str = "core.user";
    const VERSION: u32 = 1;
}

/// A media library item (the `media` field type). Only `id` is visible to
/// modules.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub id: ObjectId,
}

impl Object for Media {
    const TYPE_ID: &'static str = "core.media";
    const VERSION: u32 = 1;
}

/// Implemented by every generated object type.
pub trait Object {
    const TYPE_ID: &'static str;
    const VERSION: u32;
}

/// Typed reference to another object (serialised as its id).
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct Ref<T> {
    pub id: ObjectId,
    #[serde(skip)]
    _t: PhantomData<fn() -> T>,
}
impl<T> Ref<T> {
    pub fn new(id: impl Into<ObjectId>) -> Self {
        Self {
            id: id.into(),
            _t: PhantomData,
        }
    }
}
impl<T> Clone for Ref<T> {
    fn clone(&self) -> Self {
        Self::new(self.id.clone())
    }
}
impl<T> Default for Ref<T> {
    fn default() -> Self {
        Self::new(String::new())
    }
}
impl<T> PartialEq for Ref<T> {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
    }
}
impl<T> core::fmt::Debug for Ref<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Ref({})", self.id)
    }
}

/// A queryable field of `T` with value type `V`. Filters type-check at compile time.
pub struct Field<T, V> {
    pub name: &'static str,
    _p: PhantomData<fn() -> (T, V)>,
}
impl<T, V> Field<T, V> {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            _p: PhantomData,
        }
    }
    pub fn eq(&self, v: V) -> Filter<T, V> {
        Filter::new(self.name, "eq", v)
    }
    pub fn ne(&self, v: V) -> Filter<T, V> {
        Filter::new(self.name, "ne", v)
    }
    pub fn gte(&self, v: V) -> Filter<T, V> {
        Filter::new(self.name, "gte", v)
    }
    pub fn lte(&self, v: V) -> Filter<T, V> {
        Filter::new(self.name, "lte", v)
    }
}

/// One `field op value` predicate on objects of type `T`.
#[derive(Debug, Serialize)]
pub struct Filter<T, V> {
    pub field: &'static str,
    pub op: &'static str,
    pub value: V,
    #[serde(skip)]
    _t: PhantomData<fn() -> T>,
}
impl<T, V> Filter<T, V> {
    fn new(field: &'static str, op: &'static str, value: V) -> Self {
        Self {
            field,
            op,
            value,
            _t: PhantomData,
        }
    }
}

/// The payload codec decided in S1: CBOR via minicbor-serde.
/// An outbound request (`ctx.http()`, the `http` feature). The host sends it
/// only to hosts the module's `http:<host>` capabilities name, over https.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: Vec<u8>,
    /// At most 10 s, the default.
    #[serde(default)]
    pub timeout_ms: Option<u32>,
    /// A secret the module holds `secret:<name>` for: the host adds it as
    /// `authorization: Bearer …`. The module never sees the value.
    #[serde(default)]
    pub auth_secret: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The first header named `name` (case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json<T: for<'de> Deserialize<'de>>(&self) -> Result<T, String> {
        serde_json::from_slice(&self.body).map_err(|e| e.to_string())
    }
}

pub fn encode<T: Serialize + ?Sized>(v: &T) -> Vec<u8> {
    minicbor_serde::to_vec(v).expect("CBOR encoding of a serde value cannot fail")
}

pub fn decode<T: for<'de> Deserialize<'de>>(b: &[u8]) -> Result<T, String> {
    minicbor_serde::from_slice(b).map_err(|e| e.to_string())
}

/// Encodes a `serde_json::Value` as CBOR with JSON `null` as CBOR `null`.
///
/// `encode(&value)` is wrong for JSON: minicbor-serde serialises unit (which is how
/// `Value::Null` serialises) as an empty array, so a stored `null` would no longer
/// decode into an `Option` field. Hosts and test backends must use this instead.
pub fn encode_json(v: &serde_json::Value) -> Vec<u8> {
    encode(&NullAsNone(v))
}

struct NullAsNone<'a>(&'a serde_json::Value);

impl Serialize for NullAsNone<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::{SerializeMap, SerializeSeq};
        use serde_json::Value;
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
                for i in items {
                    seq.serialize_element(&NullAsNone(i))?;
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

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct RsvpV1 {
        event: String,
        user: String,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct RsvpV2 {
        event: String,
        user: String,
        #[serde(default)]
        guests: Option<i32>,
    }

    #[test]
    fn new_reader_decodes_old_data() {
        let old = encode(&RsvpV1 {
            event: "e".into(),
            user: "u".into(),
        });
        let new: RsvpV2 = decode(&old).expect("decodes");
        assert_eq!(new.guests, None);
    }

    #[test]
    fn old_reader_decodes_new_data() {
        let new = encode(&RsvpV2 {
            event: "e".into(),
            user: "u".into(),
            guests: Some(2),
        });
        let old: RsvpV1 = decode(&new).expect("decodes");
        assert_eq!(old.event, "e");
    }

    #[test]
    fn json_null_round_trips_into_option() {
        #[derive(Deserialize)]
        struct WithOption {
            capacity: Option<i32>,
        }
        let v = serde_json::json!({ "capacity": null });
        let decoded: WithOption = decode(&encode_json(&v)).expect("decodes");
        assert_eq!(decoded.capacity, None);
        // The bug encode_json exists for: plain `encode` writes null as an empty array.
        assert!(decode::<WithOption>(&encode(&v)).is_err());
    }

    #[test]
    fn json_values_round_trip() {
        let v = serde_json::json!({ "a": [1, -2, 3.5, "x", true, null], "b": { "c": null } });
        let back: serde_json::Value = decode(&encode_json(&v)).expect("decodes");
        assert_eq!(back, v);
    }
}
