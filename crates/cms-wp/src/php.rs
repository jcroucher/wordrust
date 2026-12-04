//! A safe subset of PHP `unserialize()` for WordPress meta values.
//!
//! Supports `N`, `b`, `i`, `d`, `s`, `a`, and `O:` of class `stdClass` (a
//! plain property bag, which `update_post_meta()` writes for any object
//! meta). Every other object (`O:`, `C:`), enums (`E:`) and references
//! (`r:`, `R:`) are refused, naming the class, so nothing can be
//! instantiated. String lengths are in bytes, as PHP writes them. Depth and
//! element counts are bounded.

use serde_json::{Map, Number, Value};

const MAX_DEPTH: usize = 32;
const MAX_ELEMENTS: usize = 100_000;

#[derive(Debug, Clone, PartialEq)]
pub enum PhpValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// PHP strings are byte strings.
    Str(Vec<u8>),
    /// Ordered key/value pairs.
    Array(Vec<(PhpKey, PhpValue)>),
    /// A `stdClass` object's properties, in order. Always a JSON object.
    StdClass(Vec<(PhpKey, PhpValue)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhpKey {
    Int(i64),
    Str(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnserializeError {
    /// `kind` is `O`, `C` or `E`; `class` is the class (or `Enum:Case`) named.
    #[error("objects are not allowed (`{kind}:` of class `{class}` at byte {at})")]
    Object {
        kind: char,
        class: String,
        at: usize,
    },
    #[error("references are not allowed (byte {0})")]
    Reference(usize),
    #[error("malformed serialized data at byte {0}")]
    Syntax(usize),
    #[error("nested deeper than {MAX_DEPTH}")]
    TooDeep,
    #[error("more than {MAX_ELEMENTS} elements")]
    TooMany,
    #[error("trailing data at byte {0}")]
    Trailing(usize),
}

/// `is_serialized()` (strict): does this look like PHP serialized data?
pub fn is_serialized(data: &str) -> bool {
    let d = data.trim();
    if d == "N;" {
        return true;
    }
    if d.len() < 4 || d.as_bytes()[1] != b':' {
        return false;
    }
    let last = d.as_bytes()[d.len() - 1];
    if last != b';' && last != b'}' {
        return false;
    }
    matches!(
        d.as_bytes()[0],
        b's' | b'a' | b'O' | b'C' | b'E' | b'b' | b'i' | b'd'
    )
}

/// Unserializes a complete value; trailing bytes are an error.
pub fn unserialize(input: &[u8]) -> Result<PhpValue, UnserializeError> {
    let mut p = P {
        b: input,
        i: 0,
        count: 0,
    };
    let v = p.value(0)?;
    if p.i != input.len() {
        return Err(UnserializeError::Trailing(p.i));
    }
    Ok(v)
}

/// `maybe_unserialize()`: unserialize when it looks serialized, otherwise
/// return the string itself. Refused or malformed data is returned as a string.
pub fn maybe_unserialize(s: &str) -> PhpValue {
    if is_serialized(s)
        && let Ok(v) = unserialize(s.trim().as_bytes())
    {
        return v;
    }
    PhpValue::Str(s.as_bytes().to_vec())
}

impl PhpValue {
    /// JSON: sequential 0..n integer-keyed arrays become JSON arrays, other
    /// arrays objects; non-UTF-8 strings are decoded lossily; NaN/inf → null.
    pub fn to_json(&self) -> Value {
        match self {
            PhpValue::Null => Value::Null,
            PhpValue::Bool(b) => Value::Bool(*b),
            PhpValue::Int(i) => Value::Number((*i).into()),
            PhpValue::Float(f) => Number::from_f64(*f).map_or(Value::Null, Value::Number),
            PhpValue::Str(s) => Value::String(String::from_utf8_lossy(s).into_owned()),
            PhpValue::StdClass(props) => Value::Object(json_map(props)),
            PhpValue::Array(items) => {
                let is_list = items
                    .iter()
                    .enumerate()
                    .all(|(n, (k, _))| *k == PhpKey::Int(n as i64));
                if is_list {
                    Value::Array(items.iter().map(|(_, v)| v.to_json()).collect())
                } else {
                    Value::Object(json_map(items))
                }
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&PhpValue> {
        match self {
            PhpValue::Array(items) | PhpValue::StdClass(items) => {
                items.iter().find_map(|(k, v)| match k {
                    PhpKey::Str(s) if s == key => Some(v),
                    PhpKey::Int(i) if i.to_string() == key => Some(v),
                    _ => None,
                })
            }
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            PhpValue::Int(i) => Some(*i),
            PhpValue::Str(s) => std::str::from_utf8(s).ok()?.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            PhpValue::Str(s) => std::str::from_utf8(s).ok(),
            _ => None,
        }
    }
}

fn json_map(items: &[(PhpKey, PhpValue)]) -> Map<String, Value> {
    let mut m = Map::new();
    for (k, v) in items {
        let key = match k {
            PhpKey::Int(i) => i.to_string(),
            PhpKey::Str(s) => s.clone(),
        };
        m.insert(key, v.to_json());
    }
    m
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
    count: usize,
}

impl P<'_> {
    fn expect(&mut self, c: u8) -> Result<(), UnserializeError> {
        if self.b.get(self.i) == Some(&c) {
            self.i += 1;
            Ok(())
        } else {
            Err(UnserializeError::Syntax(self.i))
        }
    }

    /// Bytes up to (not including) `end`, which is consumed.
    fn until(&mut self, end: u8) -> Result<&str, UnserializeError> {
        let start = self.i;
        let rel = self.b[start..]
            .iter()
            .position(|&c| c == end)
            .ok_or(UnserializeError::Syntax(start))?;
        self.i = start + rel + 1;
        std::str::from_utf8(&self.b[start..start + rel])
            .map_err(|_| UnserializeError::Syntax(start))
    }

    fn int(&mut self, end: u8) -> Result<i64, UnserializeError> {
        let at = self.i;
        let s = self.until(end)?;
        s.parse().map_err(|_| UnserializeError::Syntax(at))
    }

    /// `<len>:"<len bytes>"`, the length in bytes.
    fn quoted(&mut self, at: usize) -> Result<&[u8], UnserializeError> {
        let len = usize::try_from(self.int(b':')?).map_err(|_| UnserializeError::Syntax(at))?;
        self.expect(b'"')?;
        let start = self.i;
        let end = start.checked_add(len).ok_or(UnserializeError::Syntax(at))?;
        if end > self.b.len() {
            return Err(UnserializeError::Syntax(at));
        }
        self.i = end;
        self.expect(b'"')?;
        Ok(&self.b[start..end])
    }

    /// `<n>:{<key><value>…}`: the members of an array or a stdClass.
    fn members(
        &mut self,
        at: usize,
        depth: usize,
    ) -> Result<Vec<(PhpKey, PhpValue)>, UnserializeError> {
        let n = usize::try_from(self.int(b':')?).map_err(|_| UnserializeError::Syntax(at))?;
        if n > MAX_ELEMENTS {
            return Err(UnserializeError::TooMany);
        }
        self.expect(b'{')?;
        let mut items = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            let key = match self.value(depth + 1)? {
                PhpValue::Int(i) => PhpKey::Int(i),
                PhpValue::Str(s) => PhpKey::Str(String::from_utf8_lossy(&s).into_owned()),
                _ => return Err(UnserializeError::Syntax(self.i)),
            };
            let v = self.value(depth + 1)?;
            items.push((key, v));
        }
        self.expect(b'}')?;
        Ok(items)
    }

    fn value(&mut self, depth: usize) -> Result<PhpValue, UnserializeError> {
        if depth > MAX_DEPTH {
            return Err(UnserializeError::TooDeep);
        }
        self.count += 1;
        if self.count > MAX_ELEMENTS {
            return Err(UnserializeError::TooMany);
        }
        let at = self.i;
        let kind = *self.b.get(at).ok_or(UnserializeError::Syntax(at))?;
        self.i += 1;
        match kind {
            b'N' => {
                self.expect(b';')?;
                Ok(PhpValue::Null)
            }
            b'b' => {
                self.expect(b':')?;
                match self.int(b';')? {
                    0 => Ok(PhpValue::Bool(false)),
                    1 => Ok(PhpValue::Bool(true)),
                    _ => Err(UnserializeError::Syntax(at)),
                }
            }
            b'i' => {
                self.expect(b':')?;
                Ok(PhpValue::Int(self.int(b';')?))
            }
            b'd' => {
                self.expect(b':')?;
                let s = self.until(b';')?;
                let f = match s {
                    "INF" => f64::INFINITY,
                    "-INF" => f64::NEG_INFINITY,
                    "NAN" => f64::NAN,
                    _ => s.parse().map_err(|_| UnserializeError::Syntax(at))?,
                };
                Ok(PhpValue::Float(f))
            }
            b's' => {
                self.expect(b':')?;
                let bytes = self.quoted(at)?.to_vec();
                self.expect(b';')?;
                Ok(PhpValue::Str(bytes))
            }
            b'a' => {
                self.expect(b':')?;
                Ok(PhpValue::Array(self.members(at, depth)?))
            }
            b'O' | b'C' | b'E' => {
                // All three start `X:<len>:"<name>"`.
                self.expect(b':')?;
                let class = self.quoted(at)?;
                if kind == b'O' && class.eq_ignore_ascii_case(b"stdClass") {
                    self.expect(b':')?;
                    return Ok(PhpValue::StdClass(self.members(at, depth)?));
                }
                Err(UnserializeError::Object {
                    kind: kind as char,
                    class: String::from_utf8_lossy(class).into_owned(),
                    at,
                })
            }
            b'r' | b'R' => Err(UnserializeError::Reference(at)),
            _ => Err(UnserializeError::Syntax(at)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn attachment_metadata() {
        let s = r#"a:3:{s:5:"width";i:2560;s:4:"file";s:26:"2024/03/harbour-scaled.jpg";s:5:"sizes";a:1:{s:6:"medium";a:2:{s:4:"file";s:18:"harbour-300x46.jpg";s:5:"width";i:300;}}}"#;
        let v = unserialize(s.as_bytes()).expect("parse");
        assert_eq!(v.get("width").and_then(PhpValue::as_i64), Some(2560));
        assert_eq!(
            v.to_json(),
            json!({"width":2560,"file":"2024/03/harbour-scaled.jpg","sizes":{"medium":{"file":"harbour-300x46.jpg","width":300}}})
        );
    }

    #[test]
    fn lists_scalars_and_multibyte_lengths() {
        let v = unserialize("a:4:{i:0;b:1;i:1;d:1.5;i:2;N;i:3;s:4:\"ü!\";}".as_bytes());
        // "ü!" is 3 bytes, so the declared 4 is wrong.
        assert!(v.is_err());
        let v =
            unserialize("a:4:{i:0;b:1;i:1;d:1.5;i:2;N;i:3;s:3:\"ü!\";}".as_bytes()).expect("ok");
        assert_eq!(v.to_json(), json!([true, 1.5, null, "ü!"]));
    }

    #[test]
    fn refuses_objects_and_references() {
        assert_eq!(
            unserialize(br#"O:11:"Acme_Widget":1:{s:5:"title";s:5:"Hello";}"#),
            Err(UnserializeError::Object {
                kind: 'O',
                class: "Acme_Widget".into(),
                at: 0
            })
        );
        // Nested, and a class whose name only starts like stdClass.
        assert!(matches!(
            unserialize(br#"a:1:{i:0;O:9:"stdClassX":0:{}}"#),
            Err(UnserializeError::Object { kind: 'O', class, at: 9 }) if class == "stdClassX"
        ));
        assert!(matches!(
            unserialize(br#"a:1:{i:0;C:3:"Foo":0:{}}"#),
            Err(UnserializeError::Object { kind: 'C', .. })
        ));
        assert!(matches!(
            unserialize(br#"E:11:"Suit:Hearts";"#),
            Err(UnserializeError::Object { kind: 'E', class, .. }) if class == "Suit:Hearts"
        ));
        assert!(matches!(
            unserialize(b"a:2:{i:0;i:1;i:1;R:2;}"),
            Err(UnserializeError::Reference(_))
        ));
    }

    #[test]
    fn std_class_is_a_property_bag() {
        let v = unserialize(br#"O:8:"stdClass":2:{s:6:"colour";s:3:"red";s:4:"size";i:2;}"#)
            .expect("stdClass");
        assert_eq!(v.get("size").and_then(PhpValue::as_i64), Some(2));
        assert_eq!(v.to_json(), json!({"colour": "red", "size": 2}));
        // Integer-keyed or empty, it stays a JSON object, as json_encode() does.
        assert_eq!(
            unserialize(br#"O:8:"stdclass":1:{i:0;N;}"#)
                .unwrap()
                .to_json(),
            json!({"0": null})
        );
        assert_eq!(
            unserialize(br#"O:8:"stdClass":0:{}"#).unwrap().to_json(),
            json!({})
        );
        let nested = "O:8:\"stdClass\":1:{s:1:\"o\";".repeat(40) + "N;" + &"}".repeat(40);
        assert_eq!(
            unserialize(nested.as_bytes()),
            Err(UnserializeError::TooDeep)
        );
    }

    #[test]
    fn limits() {
        let deep = "a:1:{i:0;".repeat(40) + "N;" + &"}".repeat(40);
        assert_eq!(unserialize(deep.as_bytes()), Err(UnserializeError::TooDeep));
        assert_eq!(
            unserialize(b"a:999999999:{}"),
            Err(UnserializeError::TooMany)
        );
        assert!(unserialize(b"s:99999999999999999999:\"x\";").is_err());
    }

    #[test]
    fn maybe() {
        assert_eq!(maybe_unserialize("plain"), PhpValue::Str(b"plain".to_vec()));
        assert_eq!(maybe_unserialize("i:5;"), PhpValue::Int(5));
        assert!(is_serialized("a:0:{}"));
        assert!(!is_serialized("a:0:"));
    }
}
