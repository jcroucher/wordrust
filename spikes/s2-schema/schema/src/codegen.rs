//! `cms codegen` prototype: emits a `site-types` crate (data-model.md §11.1).
//! `cms-sdk` doesn't exist yet, so the crate carries a tiny `sdk` module with the
//! types the real SDK will provide (`Ref<T>`, `Field<T, V>`, `DateTime`, codec).

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use crate::model::{Class, Field, FieldType, ObjectType};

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

fn rust_ident(s: &str) -> String {
    const KEYWORDS: [&str; 12] = [
        "type", "ref", "match", "move", "self", "use", "mod", "fn", "impl", "struct", "enum",
        "where",
    ];
    if KEYWORDS.contains(&s) {
        format!("r#{s}")
    } else {
        s.to_string()
    }
}

fn rust_type(ty: &ObjectType, name: &str, f: &Field) -> String {
    let base = match f.ty {
        FieldType::Text | FieldType::Email | FieldType::Url => "String".to_string(),
        FieldType::Slug => "sdk::Slug".into(),
        FieldType::Richtext => "sdk::RichText".into(),
        FieldType::Int => if f.big { "i64" } else { "i32" }.into(),
        FieldType::Bool => return "bool".into(),
        FieldType::Date => "sdk::Date".into(),
        FieldType::Datetime => "sdk::DateTime".into(),
        FieldType::Uuid => "sdk::ObjectId".into(),
        FieldType::Enum => format!("{}{}", pascal(ty.name()), pascal(name)),
        FieldType::Ref => format!("sdk::Ref<{}>", type_path(ty, f.to.as_deref().unwrap())),
        FieldType::User => "sdk::Ref<sdk::User>".into(),
        FieldType::Refs => {
            return format!("Vec<sdk::Ref<{}>>", type_path(ty, f.to.as_deref().unwrap()));
        }
        FieldType::Terms => return "Vec<sdk::TermRef>".into(),
        FieldType::Json => "sdk::Json".into(),
    };
    // Same rule as the DDL: a slug with `from` is filled by core, so it's never NULL.
    if f.required || (f.ty == FieldType::Slug && f.from.is_some()) {
        base
    } else {
        format!("Option<{base}>")
    }
}

/// Path to another type's struct from inside `ty`'s namespace module.
fn type_path(from: &ObjectType, id: &str) -> String {
    let (ns, name) = id.split_once('.').unwrap();
    if ns == from.namespace() {
        pascal(name)
    } else {
        format!("crate::{}::{}", rust_ident(ns), pascal(name))
    }
}

fn emit_type(out: &mut String, ty: &ObjectType) {
    let s = pascal(ty.name());
    let class = match ty.class {
        Class::Editorial => "editorial",
        Class::Record => "record",
    };
    let live: Vec<(&String, &Field)> = ty.fields.iter().collect();
    writeln!(
        out,
        "/// `{}` v{} ({class}). {}",
        ty.id,
        ty.version,
        ty.description.as_deref().unwrap_or("")
    )
    .unwrap();
    writeln!(
        out,
        "#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]"
    )
    .unwrap();
    writeln!(out, "pub struct {s} {{").unwrap();
    writeln!(out, "    pub id: sdk::ObjectId,").unwrap();
    if ty.class == Class::Editorial {
        writeln!(out, "    pub status: sdk::Status,\n    pub locale: String,").unwrap();
    }
    writeln!(out, "    pub version: u32,").unwrap();
    for (name, f) in &live {
        if f.is_deprecated() {
            writeln!(
                out,
                "    #[deprecated(note = \"deprecated in `{}`\")]",
                ty.id
            )
            .unwrap();
        }
        if !f.required || matches!(f.ty, FieldType::Terms | FieldType::Refs) {
            writeln!(out, "    #[serde(default)]").unwrap();
        }
        writeln!(
            out,
            "    pub {}: {},",
            rust_ident(name),
            rust_type(ty, name, f)
        )
        .unwrap();
    }
    writeln!(out, "}}\n").unwrap();

    writeln!(out, "impl sdk::Object for {s} {{\n    const TYPE_ID: &'static str = \"{}\";\n    const VERSION: u32 = {};\n}}\n", ty.id, ty.version).unwrap();

    writeln!(out, "/// Partial update: only `Some` fields are written.").unwrap();
    writeln!(
        out,
        "#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]"
    )
    .unwrap();
    writeln!(out, "pub struct {s}Patch {{").unwrap();
    for (name, f) in &live {
        if f.is_deprecated() {
            continue;
        }
        let inner = rust_type(ty, name, f);
        let inner = inner
            .strip_prefix("Option<")
            .and_then(|r| r.strip_suffix('>'))
            .map(str::to_string)
            .unwrap_or(inner);
        writeln!(
            out,
            "    #[serde(default, skip_serializing_if = \"Option::is_none\")]"
        )
        .unwrap();
        writeln!(out, "    pub {}: Option<{inner}>,", rust_ident(name)).unwrap();
    }
    writeln!(out, "}}\n").unwrap();

    for (name, f) in &live {
        if f.ty == FieldType::Enum {
            let e = format!("{s}{}", pascal(name));
            writeln!(
                out,
                "#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]"
            )
            .unwrap();
            writeln!(out, "pub enum {e} {{").unwrap();
            for (i, o) in f.options.iter().enumerate() {
                if i == 0 {
                    writeln!(out, "    #[default]").unwrap();
                }
                writeln!(out, "    #[serde(rename = \"{o}\")]\n    {},", pascal(o)).unwrap();
            }
            writeln!(out, "}}\n").unwrap();
        }
    }

    // Field constants for compile-time-checked filters: `event::starts_at.gte(..)`.
    writeln!(out, "#[allow(non_upper_case_globals, unused_imports)]\npub mod {} {{\n    use super::*;\n    use crate::sdk::Field;", rust_ident(ty.name())).unwrap();
    if ty.class == Class::Editorial {
        writeln!(
            out,
            "    pub const status: Field<{s}, sdk::Status> = Field::new(\"status\");"
        )
        .unwrap();
    }
    for (name, f) in &live {
        if matches!(f.ty, FieldType::Json | FieldType::Terms | FieldType::Refs) {
            continue;
        }
        let v = rust_type(ty, name, f);
        let v = v
            .strip_prefix("Option<")
            .and_then(|r| r.strip_suffix('>'))
            .map(str::to_string)
            .unwrap_or(v);
        if f.is_deprecated() {
            writeln!(out, "    #[deprecated]").unwrap();
        }
        writeln!(
            out,
            "    pub const {name}: Field<{s}, {v}> = Field::new(\"{name}\");"
        )
        .unwrap();
    }
    writeln!(out, "}}\n").unwrap();
}

const SDK: &str = r#"//! Stand-in for the types `cms-sdk` will provide (S2 prototype only).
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
pub enum Status { #[default] Draft, Pending, Private, Scheduled, Published, Archived, Trash }

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct User { pub id: ObjectId }

pub trait Object { const TYPE_ID: &'static str; const VERSION: u32; }

/// Typed reference to another object (serialised as its id).
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct Ref<T> { pub id: ObjectId, #[serde(skip)] _t: PhantomData<fn() -> T> }
impl<T> Ref<T> { pub fn new(id: impl Into<ObjectId>) -> Self { Self { id: id.into(), _t: PhantomData } } }
impl<T> Clone for Ref<T> { fn clone(&self) -> Self { Self::new(self.id.clone()) } }
impl<T> Default for Ref<T> { fn default() -> Self { Self::new(String::new()) } }
impl<T> PartialEq for Ref<T> { fn eq(&self, o: &Self) -> bool { self.id == o.id } }
impl<T> core::fmt::Debug for Ref<T> { fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result { write!(f, "Ref({})", self.id) } }

/// A queryable field of `T` with value type `V`. Filters type-check at compile time.
pub struct Field<T, V> { pub name: &'static str, _p: PhantomData<fn() -> (T, V)> }
impl<T, V> Field<T, V> {
    pub const fn new(name: &'static str) -> Self { Self { name, _p: PhantomData } }
    pub fn eq(&self, v: V) -> Filter<V> { Filter { field: self.name, op: "eq", value: v } }
    pub fn gte(&self, v: V) -> Filter<V> { Filter { field: self.name, op: "gte", value: v } }
}
#[derive(Debug, Serialize)]
pub struct Filter<V> { pub field: &'static str, pub op: &'static str, pub value: V }

/// The payload codec decided in S1: CBOR via minicbor-serde.
pub fn encode<T: Serialize>(v: &T) -> Vec<u8> { minicbor_serde::to_vec(v).expect("encode") }
pub fn decode<T: for<'de> Deserialize<'de>>(b: &[u8]) -> Result<T, String> { minicbor_serde::from_slice(b).map_err(|e| e.to_string()) }
"#;

/// Writes the crate to `out` and returns the generated `lib.rs` + namespace files (for snapshots).
pub fn generate(types: &[ObjectType], out: &Path) -> std::io::Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    let mut by_ns: BTreeMap<&str, Vec<&ObjectType>> = BTreeMap::new();
    for t in types.iter().filter(|t| !t.is_taxonomy()) {
        by_ns.entry(t.namespace()).or_default().push(t);
    }
    let mut lib = String::from(
        "//! Generated by `cms codegen`. Do not edit.\n#![allow(clippy::all)]\n\npub mod sdk;\n",
    );
    for ns in by_ns.keys() {
        writeln!(lib, "pub mod {};", rust_ident(ns)).unwrap();
    }
    lib.push_str(TEST);
    files.insert("src/lib.rs".to_string(), lib);
    files.insert("src/sdk.rs".to_string(), SDK.to_string());
    for (ns, tys) in &by_ns {
        let mut src = String::from(
            "//! Generated by `cms codegen`. Do not edit.\n#![allow(deprecated)]\nuse crate::sdk;\nuse serde::{Deserialize, Serialize};\n\n",
        );
        for t in tys {
            emit_type(&mut src, t);
        }
        files.insert(format!("src/{ns}.rs"), src);
    }
    files.insert(
        "Cargo.toml".to_string(),
        r#"[package]
name = "site-types"
version = "0.0.0"
edition = "2024"
publish = false

[workspace]

[dependencies]
serde = { version = "=1.0.229", features = ["derive"] }
serde_json = { version = "=1.0.154", default-features = false, features = ["alloc"] }
minicbor-serde = { version = "=0.7.1", features = ["alloc"] }
"#
        .to_string(),
    );
    for (rel, text) in &files {
        let p = out.join(rel);
        std::fs::create_dir_all(p.parent().unwrap())?;
        if std::fs::read_to_string(&p).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&p, text)?;
        }
    }
    Ok(files)
}

const TEST: &str = r#"
#[cfg(test)]
mod tests {
    #[test]
    fn cbor_round_trip_and_typed_filter() {
        let mut e = crate::events::Event::default();
        e.title = "Meetup".into();
        e.venue = Some(crate::sdk::Ref::new("v1"));
        e.tags = vec!["t1".into()];
        let back: crate::events::Event = crate::sdk::decode(&crate::sdk::encode(&e)).unwrap();
        assert_eq!(back, e);
        let f = crate::events::event::starts_at.gte(1_760_000_000_000);
        assert_eq!(f.field, "starts_at");
        let v = crate::events::event::venue.eq(crate::sdk::Ref::new("v1"));
        assert_eq!(v.value.id, "v1");
    }
}
"#;
