//! Validation and conversion of API field values into column binds.
//!
//! The API speaks field names (`featured_image`); the table speaks columns
//! (`featured_image_id`). Every value is checked here first; database CHECK and FK
//! constraints are the backstop.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate};
use cms_schema::model::{Field, FieldType, ObjectType, Storage, storage};
use serde_json::{Map, Value};
use uuid::Uuid;

/// A value bound into SQL. Scalars are bound as text and cast in SQL, so one code
/// path covers every column type.
#[derive(Debug, Clone, PartialEq)]
pub enum Bind {
    Text {
        value: Option<String>,
        cast: &'static str,
    },
    Json(Option<Value>),
}

/// A validated write, ready to turn into SQL.
#[derive(Debug, Default)]
pub struct Prepared {
    /// (column, bind) for column-backed fields.
    pub columns: Vec<(String, Bind)>,
    /// `json` fields, merged into `ext`.
    pub ext: Map<String, Value>,
    /// (field, taxonomy, term ids) for `terms` fields.
    pub terms: Vec<(String, String, Vec<Uuid>)>,
}

/// Keys the API returns but clients may not write. They're ignored on input, so the
/// admin can send back what it read.
pub const READ_ONLY_KEYS: [&str; 9] = [
    "id",
    "type",
    "created_at",
    "updated_at",
    "path",
    "url",
    "locale",
    "translation_group",
    "version",
];

/// System keys clients may write alongside fields.
pub const SYSTEM_KEYS: [&str; 3] = ["status", "published_at", "author_id"];

/// Validates `input` against the type's fields. `creating` enforces `required` on
/// absent fields; updates are partial. Errors are keyed by field name.
pub fn prepare(
    ty: &ObjectType,
    input: &Map<String, Value>,
    creating: bool,
) -> Result<Prepared, BTreeMap<String, String>> {
    let mut errors = BTreeMap::new();
    let mut out = Prepared::default();
    // A renamed field's old name is an alias of the new one (data-model §13.2).
    let aliased;
    let input = if ty.aliases.keys().any(|old| input.contains_key(old)) {
        let mut map = input.clone();
        for (old, new) in &ty.aliases {
            if let Some(v) = map.remove(old) {
                if map.contains_key(new) {
                    errors.insert(
                        old.clone(),
                        format!("`{old}` was renamed to `{new}`; send only `{new}`."),
                    );
                } else {
                    map.insert(new.clone(), v);
                }
            }
        }
        aliased = map;
        &aliased
    } else {
        input
    };
    for key in input.keys() {
        if !ty.fields.contains_key(key)
            && !READ_ONLY_KEYS.contains(&key.as_str())
            && !SYSTEM_KEYS.contains(&key.as_str())
        {
            errors.insert(key.clone(), "Unknown field.".into());
        }
    }
    for (name, f) in &ty.fields {
        let value = match input.get(name) {
            Some(v) => v,
            None => {
                // A slug with `from` is derived by the service, so it may be absent.
                let derived = f.ty == FieldType::Slug && f.from.is_some();
                if creating && f.required && !derived {
                    errors.insert(name.clone(), "Required.".into());
                }
                continue;
            }
        };
        if let Err(msg) = check(f, value) {
            errors.insert(name.clone(), msg);
            continue;
        }
        match storage(ty, name, f) {
            Storage::Column { column, sql_type } => {
                out.columns.push((column, bind(f, value, sql_type)))
            }
            Storage::Fk { column, .. } => out.columns.push((
                column,
                Bind::Text {
                    value: value.as_str().map(str::to_string),
                    cast: "uuid",
                },
            )),
            Storage::Terms => {
                let ids = value
                    .as_array()
                    .map(|a| a.iter().filter_map(|v| v.as_str()?.parse().ok()).collect())
                    .unwrap_or_default();
                let taxonomy = f.taxonomy.clone().unwrap_or_default();
                out.terms.push((name.clone(), taxonomy, ids));
            }
            Storage::Ext => {
                out.ext.insert(name.clone(), value.clone());
            }
            Storage::Join { .. } => {
                errors.insert(
                    name.clone(),
                    "Multi-reference fields aren't supported yet.".into(),
                );
            }
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

fn bind(f: &Field, value: &Value, sql_type: &'static str) -> Bind {
    if f.ty == FieldType::Richtext {
        return Bind::Json((!value.is_null()).then(|| value.clone()));
    }
    let text = match value {
        Value::Null => None,
        Value::String(s) if s.is_empty() && !f.required => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    };
    Bind::Text {
        value: text,
        cast: sql_type,
    }
}

/// Checks one value against its field definition.
pub fn check(f: &Field, value: &Value) -> Result<(), String> {
    if value.is_null() || value.as_str() == Some("") && !matches!(f.ty, FieldType::Richtext) {
        return if f.required && !(f.ty == FieldType::Slug && f.from.is_some()) {
            Err("Required.".into())
        } else {
            Ok(())
        };
    }
    match f.ty {
        FieldType::Text | FieldType::Email | FieldType::Url | FieldType::Enum | FieldType::Slug => {
            let s = value.as_str().ok_or("Expected text.")?;
            check_text(f, s)
        }
        FieldType::Richtext => match value.get("type").and_then(Value::as_str) {
            Some("doc") => Ok(()),
            _ => Err("Expected a rich-text document.".into()),
        },
        FieldType::Int => {
            let n = value.as_i64().ok_or("Expected a whole number.")?;
            if !f.big && i32::try_from(n).is_err() {
                return Err("Number is too large.".into());
            }
            if f.min.is_some_and(|min| n < min) {
                return Err(format!("Must be at least {}.", f.min.unwrap_or_default()));
            }
            if f.max.is_some_and(|max| n > max) {
                return Err(format!("Must be at most {}.", f.max.unwrap_or_default()));
            }
            Ok(())
        }
        FieldType::Bool => value
            .as_bool()
            .map(|_| ())
            .ok_or_else(|| "Expected true or false.".into()),
        FieldType::Date => {
            let s = value.as_str().ok_or("Expected a date.")?;
            NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .map(|_| ())
                .map_err(|_| "Expected a date like 2026-10-13.".into())
        }
        FieldType::Datetime => parse_datetime(value).map(|_| ()),
        FieldType::Uuid | FieldType::Ref | FieldType::User | FieldType::Media => {
            parse_uuid(value).map(|_| ())
        }
        FieldType::Terms | FieldType::Refs => {
            let items = value.as_array().ok_or("Expected a list of ids.")?;
            for item in items {
                parse_uuid(item)?;
            }
            Ok(())
        }
        FieldType::Json if cms_schema::admin::is_sections(f) => check_sections(value),
        FieldType::Json => Ok(()),
    }
}

/// Most sections a section-list body may hold.
pub const MAX_SECTIONS: usize = 50;

/// The shape of a section-list body (E04-04): `null`, or up to
/// [`MAX_SECTIONS`] `{id, type, settings?, blocks?}` with unique ids. Whether
/// each type and its settings fit the theme is the renderer's check
/// ([`crate::public::Renderer::validate_sections`]).
pub fn check_sections(value: &Value) -> Result<(), String> {
    if value.is_null() {
        return Ok(());
    }
    let items = value.as_array().ok_or("Expected a list of sections.")?;
    if items.len() > MAX_SECTIONS {
        return Err(format!("Use at most {MAX_SECTIONS} sections."));
    }
    let mut seen = std::collections::BTreeSet::new();
    for (i, item) in items.iter().enumerate() {
        let n = i + 1;
        let obj = item
            .as_object()
            .ok_or_else(|| format!("Section {n} isn't an object."))?;
        if let Some(key) = obj
            .keys()
            .find(|k| !["id", "type", "settings", "blocks"].contains(&k.as_str()))
        {
            return Err(format!("Section {n}: unknown key {key:?}."));
        }
        let id = obj.get("id").and_then(Value::as_str).unwrap_or_default();
        if !is_section_id(id) {
            return Err(format!(
                "Section {n}: give it an id of 1–64 lowercase letters, digits and dashes."
            ));
        }
        if !seen.insert(id) {
            return Err(format!("Section {n}: the id {id:?} is used twice."));
        }
        if obj
            .get("type")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(format!("Section {n}: it needs a type."));
        }
        if obj.get("settings").is_some_and(|s| !s.is_object()) {
            return Err(format!("Section {n}: settings must be an object."));
        }
        if obj.get("blocks").is_some_and(|b| !b.is_array()) {
            return Err(format!("Section {n}: blocks must be a list."));
        }
    }
    Ok(())
}

/// `[a-z0-9][a-z0-9-]{0,63}`: section ids end up in `data-cms-id` attributes.
pub fn is_section_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn check_text(f: &Field, s: &str) -> Result<(), String> {
    let len = s.chars().count();
    let max = usize::try_from(f.max.unwrap_or(255)).unwrap_or(usize::MAX);
    if matches!(f.ty, FieldType::Text) && len > max {
        return Err(format!("Use at most {max} characters."));
    }
    if let Some(min) = f.min.and_then(|m| usize::try_from(m).ok())
        && f.ty == FieldType::Text
        && len < min
    {
        return Err(format!("Use at least {min} characters."));
    }
    match f.ty {
        FieldType::Slug if !crate::slug::is_valid(s) => {
            Err("Use lowercase letters, numbers and single hyphens.".into())
        }
        FieldType::Enum if !f.options.iter().any(|o| o == s) => {
            Err(format!("Choose one of: {}.", f.options.join(", ")))
        }
        FieldType::Email if !s.contains('@') || s.contains(char::is_whitespace) => {
            Err("Enter a valid email address.".into())
        }
        FieldType::Url => {
            let schemes: Vec<&str> = if f.schemes.is_empty() {
                vec!["https", "http"]
            } else {
                f.schemes.iter().map(String::as_str).collect()
            };
            let ok = schemes.iter().any(|sc| s.starts_with(&format!("{sc}://")));
            if !ok || s.len() > 2048 {
                Err(format!(
                    "Enter a URL starting with {}://.",
                    schemes.join(":// or ")
                ))
            } else {
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

pub fn parse_uuid(value: &Value) -> Result<Uuid, String> {
    value
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "Expected an id.".into())
}

pub fn parse_datetime(value: &Value) -> Result<DateTime<chrono::Utc>, String> {
    value
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.to_utc())
        .ok_or_else(|| "Expected a date and time like 2026-10-13T09:30:00Z.".into())
}

/// Plain text of a Tiptap document, for search. Text nodes are joined with spaces
/// at block boundaries.
pub fn richtext_plain_text(doc: &Value, out: &mut String) {
    if let Some(text) = doc.get("text").and_then(Value::as_str) {
        out.push_str(text);
    }
    if let Some(children) = doc.get("content").and_then(Value::as_array) {
        for child in children {
            richtext_plain_text(child, out);
        }
        if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn article() -> ObjectType {
        cms_schema::load::parse(
            "t.toml",
            r#"
id = "core.article"
version = 1
class = "editorial"
label = { one = "Post", many = "Posts" }
permissions = { read = "public:published", write = "content.manage" }
[fields]
title = { type = "text", required = true, max = 10 }
slug = { type = "slug", from = "title", unique = true }
count = { type = "int", min = 0 }
body = { type = "richtext" }
extra = { type = "json" }
"#,
        )
        .unwrap()
    }

    #[test]
    fn section_lists_are_shape_checked() {
        let ok = json!([
            {"id": "intro", "type": "hero", "settings": {"heading": "Hi"}},
            {"id": "s-2", "type": "text"}
        ]);
        assert_eq!(check_sections(&ok), Ok(()));
        assert_eq!(check_sections(&Value::Null), Ok(()));
        for (bad, msg) in [
            (json!({"id": "a"}), "Expected a list"),
            (json!(["x"]), "isn't an object"),
            (json!([{"id": "A b", "type": "hero"}]), "give it an id"),
            (
                json!([{"id": "a", "type": "hero"}, {"id": "a", "type": "text"}]),
                "used twice",
            ),
            (json!([{"id": "a"}]), "needs a type"),
            (
                json!([{"id": "a", "type": "hero", "settings": []}]),
                "settings must be",
            ),
            (
                json!([{"id": "a", "type": "hero", "html": "<x>"}]),
                "unknown key",
            ),
        ] {
            let err = check_sections(&bad).unwrap_err();
            assert!(err.contains(msg), "{bad}: {err}");
        }
        let many: Vec<Value> = (0..=MAX_SECTIONS)
            .map(|i| json!({"id": format!("s{i}"), "type": "text"}))
            .collect();
        assert!(check_sections(&Value::Array(many)).is_err());
    }

    #[test]
    fn a_renamed_fields_old_name_is_an_alias() {
        let ty = cms_schema::load::parse(
            "t.toml",
            r#"
id = "site.note"
version = 3
class = "editorial"
label = { one = "Note", many = "Notes" }
permissions = { read = "public:published", write = "editor" }
aliases = { mood = "feeling" }
[fields]
title = { type = "text", required = true, max = 10 }
feeling = { type = "text", max = 40, renamed_from = "mood" }
"#,
        )
        .unwrap();
        let input = json!({"title": "a", "mood": "calm"});
        let p = prepare(&ty, input.as_object().unwrap(), true).unwrap();
        let both = json!({"title": "a", "mood": "calm", "feeling": "calm"});
        let errs = prepare(&ty, both.as_object().unwrap(), true).unwrap_err();
        assert!(errs["mood"].contains("renamed to `feeling`"), "{errs:?}");
        let new = json!({"title": "a", "feeling": "calm"});
        let q = prepare(&ty, new.as_object().unwrap(), true).unwrap();
        assert_eq!(
            format!("{:?}", p.columns),
            format!("{:?}", q.columns),
            "same as writing `feeling`"
        );
    }

    #[test]
    fn create_requires_required_fields_but_not_derived_slug() {
        let errs = prepare(&article(), &Map::new(), true).unwrap_err();
        assert_eq!(errs.keys().collect::<Vec<_>>(), ["title"]);
    }

    #[test]
    fn values_are_checked() {
        let input = json!({
            "title": "far too long a title",
            "slug": "Bad Slug",
            "count": -1,
            "body": {"type": "paragraph"},
            "nope": 1,
            "id": "ignored",
        });
        let errs = prepare(&article(), input.as_object().unwrap(), false).unwrap_err();
        assert_eq!(
            errs.keys().map(String::as_str).collect::<Vec<_>>(),
            ["body", "count", "nope", "slug", "title"]
        );
    }

    #[test]
    fn binds_and_ext() {
        let input = json!({
            "title": "Hi",
            "count": 3,
            "body": {"type": "doc", "content": []},
            "extra": {"a": 1},
        });
        let p = prepare(&article(), input.as_object().unwrap(), true).unwrap();
        assert!(p.columns.contains(&(
            "count".into(),
            Bind::Text {
                value: Some("3".into()),
                cast: "integer"
            }
        )));
        assert_eq!(p.ext["extra"], json!({"a": 1}));
    }

    #[test]
    fn plain_text() {
        let doc = json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Hello"}]},
            {"type": "paragraph", "content": [{"type": "text", "text": "world"}]},
        ]});
        let mut s = String::new();
        richtext_plain_text(&doc, &mut s);
        assert_eq!(s.trim(), "Hello world");
    }
}
