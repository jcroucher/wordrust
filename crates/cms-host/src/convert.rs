//! Between the API shape (what `cms-core` reads and writes) and the guest shape
//! (what `site-types` structs decode).
//!
//! The only difference is time: the API speaks RFC 3339 strings, guests speak
//! Unix epoch milliseconds (`cms_sdk::types::DateTime`), which are cheap to
//! compare and need no date library in the guest.

use chrono::{DateTime, TimeZone, Utc};
use cms_schema::model::{FieldType, ObjectType};
use serde_json::{Map, Value};

/// System timestamp keys present on every object.
const SYSTEM_TIMES: [&str; 3] = ["created_at", "updated_at", "published_at"];

fn is_datetime(ty: &ObjectType, key: &str) -> bool {
    SYSTEM_TIMES.contains(&key)
        || ty
            .fields
            .get(key)
            .is_some_and(|f| f.ty == FieldType::Datetime)
}

/// API → guest: datetimes become epoch milliseconds.
pub fn to_guest(ty: &ObjectType, mut object: Value) -> Value {
    if let Value::Object(map) = &mut object {
        for (key, value) in map.iter_mut() {
            if is_datetime(ty, key)
                && let Some(ms) = value
                    .as_str()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.timestamp_millis())
            {
                *value = Value::from(ms);
            }
        }
    }
    object
}

/// Guest → API: epoch milliseconds become RFC 3339. Values that aren't numbers
/// are left for validation to reject or accept.
pub fn to_api(ty: &ObjectType, mut input: Map<String, Value>) -> Map<String, Value> {
    for (key, value) in input.iter_mut() {
        if is_datetime(ty, key) {
            *value = datetime_to_api(value.take());
        }
    }
    input
}

/// API → guest for a whole value (same as [`to_guest`]).
pub fn to_guest_value(ty: &ObjectType, value: Value) -> Value {
    to_guest(ty, value)
}

/// Guest → API for a whole value; non-maps are left alone.
pub fn to_api_value(ty: &ObjectType, value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(to_api(ty, map)),
        other => other,
    }
}

/// One filter value for `field`, guest → API.
pub fn filter_value(ty: &ObjectType, field: &str, value: Value) -> Value {
    if is_datetime(ty, field) {
        datetime_to_api(value)
    } else {
        value
    }
}

fn datetime_to_api(value: Value) -> Value {
    match value
        .as_i64()
        .and_then(|ms| Utc.timestamp_millis_opt(ms).single())
    {
        Some(d) => Value::String(d.to_rfc3339()),
        None => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event() -> ObjectType {
        let text = r#"
id = "events.event"
version = 1
class = "editorial"
label = { one = "Event", many = "Events" }
permissions = { read = "public:published", write = "events.manage" }
[fields]
title = { type = "text", required = true }
starts_at = { type = "datetime", required = true }
"#;
        cms_schema::load::load_set(&[("event.toml".into(), text.into())])
            .expect("valid")
            .types
            .remove(0)
    }

    #[test]
    fn datetimes_round_trip() {
        let ty = event();
        let api =
            json!({ "title": "x", "starts_at": "2027-01-15T09:30:00+00:00", "published_at": null });
        let guest = to_guest(&ty, api);
        assert_eq!(guest["starts_at"], json!(1_800_005_400_000_i64));
        assert_eq!(guest["published_at"], Value::Null);
        assert_eq!(guest["title"], json!("x"));
        let Value::Object(map) = guest else {
            panic!("object")
        };
        let back = to_api(&ty, map);
        assert_eq!(back["starts_at"], json!("2027-01-15T09:30:00+00:00"));
    }
}
