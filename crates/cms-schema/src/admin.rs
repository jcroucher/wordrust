//! Field metadata for the generated admin (E03-06): the `GET /api/v1/types`
//! document and `cms codegen-ts`, which emits the same metadata plus one
//! TypeScript interface per type for the admin to type-check against. Both
//! come from [`describe`], so the runtime document and the committed TS file
//! can't drift apart.

use std::fmt::Write;

use serde_json::{Value, json};

use crate::model::{Field, FieldType, ObjectType};

/// The admin widget for a field. Long text (`max` over 300) is a textarea,
/// matching the edit form's existing rule.
pub fn widget(f: &Field) -> &'static str {
    match f.ty {
        FieldType::Text if f.max.unwrap_or(0) > 300 => "textarea",
        FieldType::Text | FieldType::Uuid => "text",
        FieldType::Slug => "slug",
        FieldType::Richtext => "richtext",
        FieldType::Int => "number",
        FieldType::Bool => "checkbox",
        FieldType::Date => "date",
        FieldType::Datetime => "datetime",
        FieldType::Enum => "select",
        FieldType::Email => "email",
        FieldType::Url => "url",
        FieldType::Ref | FieldType::User => "ref",
        FieldType::Refs => "refs",
        FieldType::Media => "media",
        FieldType::Terms => "terms",
        FieldType::Json if is_sections(f) => "sections",
        FieldType::Json => "json",
    }
}

/// Whether `f` is a section-list body (`type = "json"`, `widget = "sections"`,
/// E04-04): an ordered list of theme sections, edited with the section editor
/// and rendered in place of the template's `body` section.
pub fn is_sections(f: &Field) -> bool {
    f.ty == FieldType::Json && f.other.get("widget").and_then(|w| w.as_str()) == Some("sections")
}

/// Fields the admin sees: not hidden, not deprecated, in schema order.
pub fn visible_fields(t: &ObjectType) -> impl Iterator<Item = (&String, &Field)> {
    t.fields
        .iter()
        .filter(|(_, f)| !f.hidden && !f.is_deprecated())
}

fn describe_field(name: &str, f: &Field) -> Value {
    let mut v = json!({
        "name": name,
        "type": f.ty,
        "required": f.required,
        "widget": widget(f),
    });
    let obj = v.as_object_mut().expect("object literal");
    // The admin treats media as a reference to the `core.media` pseudo-type.
    if f.ty == FieldType::Media {
        obj.insert("type".into(), json!("ref"));
        obj.insert("to".into(), json!("core.media"));
    }
    if let Some(max) = f.max {
        obj.insert("max".into(), json!(max));
    }
    if let Some(min) = f.min {
        obj.insert("min".into(), json!(min));
    }
    if let Some(to) = &f.to {
        obj.insert("to".into(), json!(to));
    }
    if let Some(tax) = &f.taxonomy {
        obj.insert("taxonomy".into(), json!(tax));
    }
    if !f.options.is_empty() {
        obj.insert("options".into(), json!(f.options));
    }
    if !f.rules.is_empty() {
        obj.insert("rules".into(), json!(f.rules));
    }
    for key in ["label", "help"] {
        if let Some(text) = f.other.get(key) {
            obj.insert(key.into(), text.clone());
        }
    }
    v
}

/// One entry of the `GET /api/v1/types` document.
pub fn describe(t: &ObjectType) -> Value {
    let fields: Vec<Value> = visible_fields(t)
        .map(|(name, f)| describe_field(name, f))
        .collect();
    json!({
        "id": t.id,
        "label": t.label,
        "description": t.description,
        "kind": if t.is_taxonomy() { "taxonomy" } else { "content" },
        "hierarchical": t.taxonomy.as_ref().map(|x| x.hierarchical),
        "route": t.routes.get("public"),
        "admin": t.admin,
        "fields": fields,
    })
}

fn pascal(s: &str) -> String {
    s.split(['_', '-', '.'])
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

/// A JSON string literal is a valid TS string literal.
fn ts_str(s: &str) -> String {
    serde_json::to_string(s).expect("string serialises")
}

/// Free text for a `/** */` line: no line breaks, bidi overrides or `*/`.
fn comment_text(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            let bidi = matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
            if c.is_control() || bidi || c == '\u{2028}' || c == '\u{2029}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("*/", "* /")
}

/// A property key: bare when it's a plain identifier, quoted otherwise.
fn ts_key(name: &str) -> String {
    let plain = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain {
        name.to_string()
    } else {
        ts_str(name)
    }
}

/// The value type the REST API reads and writes for a field.
fn ts_value(f: &Field) -> String {
    match f.ty {
        FieldType::Enum if !f.options.is_empty() => f
            .options
            .iter()
            .map(|o| ts_str(o))
            .collect::<Vec<_>>()
            .join(" | "),
        FieldType::Text
        | FieldType::Slug
        | FieldType::Enum
        | FieldType::Email
        | FieldType::Url
        | FieldType::Uuid
        | FieldType::Date
        | FieldType::Datetime => "string".into(),
        // Object ids.
        FieldType::Ref | FieldType::User | FieldType::Media => "string".into(),
        FieldType::Refs | FieldType::Terms => "string[]".into(),
        FieldType::Richtext => "RichTextDoc".into(),
        FieldType::Int => "number".into(),
        FieldType::Bool => "boolean".into(),
        FieldType::Json if is_sections(f) => "PageSection[]".into(),
        FieldType::Json => "unknown".into(),
    }
}

/// Whether the API always returns a value (the same rule as the DDL's NOT NULL).
fn always_set(f: &Field) -> bool {
    f.required
        || matches!(f.ty, FieldType::Bool | FieldType::Refs | FieldType::Terms)
        || (f.ty == FieldType::Slug && f.from.is_some())
}

const PRELUDE: &str = r#"// Generated by `cms codegen-ts` from the object-type schemas (E03-06).
// Do not edit: change the schemas and re-run the generator.

/** A Tiptap JSON document, as stored in `richtext` fields. */
export interface RichTextDoc {
  type: 'doc'
  content?: unknown[]
}

/** One section of a section-list body (`widget = "sections"`, E04-04). */
export interface PageSection {
  id: string
  type: string
  settings?: Record<string, unknown>
  blocks?: { id: string; type: string; settings?: Record<string, unknown> }[]
}

export type FieldType =
  | 'text'
  | 'slug'
  | 'richtext'
  | 'int'
  | 'bool'
  | 'date'
  | 'datetime'
  | 'enum'
  | 'email'
  | 'url'
  | 'uuid'
  | 'ref'
  | 'refs'
  | 'user'
  | 'terms'
  | 'json'

export type Widget =
  | 'text'
  | 'textarea'
  | 'slug'
  | 'richtext'
  | 'number'
  | 'checkbox'
  | 'date'
  | 'datetime'
  | 'select'
  | 'email'
  | 'url'
  | 'ref'
  | 'refs'
  | 'media'
  | 'terms'
  | 'json'
  | 'sections'

/** Admin metadata for one field: label, widget and validation rules. */
export interface FieldMeta {
  name: string
  type: FieldType
  required: boolean
  widget: Widget
  label?: string
  help?: string
  max?: number
  min?: number
  to?: string
  taxonomy?: string
  options?: readonly string[]
  rules?: readonly string[]
}

/** Admin metadata for one type, the same shape as `GET /api/v1/types`. */
export interface TypeMeta {
  id: string
  label: { one: string; many: string }
  description: string | null
  kind: 'content' | 'taxonomy'
  hierarchical: boolean | null
  route: string | null
  admin: { list_columns?: string[] } | null
  fields: FieldMeta[]
}
"#;

/// The TypeScript module for `types`, sorted by id so the output only
/// changes when a schema does.
pub fn typescript(types: &[ObjectType]) -> String {
    let mut sorted: Vec<&ObjectType> = types.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));

    let mut out = String::from(PRELUDE);
    for t in &sorted {
        out.push('\n');
        let mut doc = format!("`{}`: {}.", t.id, comment_text(&t.label.one));
        if let Some(d) = &t.description {
            doc.push(' ');
            doc.push_str(&comment_text(d));
        }
        writeln!(out, "/** {doc} */").unwrap();
        writeln!(out, "export interface {}Fields {{", pascal(&t.id)).unwrap();
        for (name, f) in visible_fields(t) {
            let ty = ts_value(f);
            if always_set(f) {
                writeln!(out, "  {}: {ty}", ts_key(name)).unwrap();
            } else {
                writeln!(out, "  {}?: {ty} | null", ts_key(name)).unwrap();
            }
        }
        out.push_str("}\n");
    }

    out.push_str("\n/** Field values per type id. */\nexport interface TypeFields {\n");
    for t in &sorted {
        writeln!(out, "  {}: {}Fields", ts_str(&t.id), pascal(&t.id)).unwrap();
    }
    out.push_str("}\n\nexport type TypeId = keyof TypeFields\n");

    let meta: Vec<Value> = sorted.iter().map(|t| describe(t)).collect();
    let json = serde_json::to_string_pretty(&meta).expect("metadata serialises");
    write!(
        out,
        "\n/** Admin metadata for every type, sorted by id. */\nexport const TYPES: TypeMeta[] = {json}\n"
    )
    .unwrap();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_text_cannot_close_the_comment() {
        assert_eq!(comment_text("a */ b\nc\u{202e}"), "a * / b c");
    }

    #[test]
    fn odd_field_names_are_quoted() {
        assert_eq!(ts_key("title"), "title");
        assert_eq!(ts_key("2x"), "\"2x\"");
    }
}
