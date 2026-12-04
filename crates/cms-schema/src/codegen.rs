//! `cms codegen`: emits the site's `site-types` crate (data-model.md §11.1,
//! E03-05): one struct, patch struct, field enums and typed filter fields per
//! object type, against the real `cms-sdk` (`cms_sdk::types`, re-exported as
//! `sdk`). `examples/site-types` is this module's output for the example
//! events module (a test keeps them identical).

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

/// Free text for a `///` line. A line break would end the comment and let the
/// rest of a schema's description be compiled as Rust, so control characters
/// (and bidirectional overrides) become spaces.
fn doc_text(s: &str) -> String {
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
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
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
        FieldType::Media => "sdk::Ref<sdk::Media>".into(),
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
    if ns == CORE {
        // Core types aren't generated (`core.user` has its own field type);
        // a reference to one is an untyped id [I: until core types are emitted].
        "()".to_string()
    } else if ns == from.namespace() {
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
    match ty.description.as_deref().map(doc_text) {
        Some(d) if !d.is_empty() => {
            writeln!(out, "/// `{}` v{} ({class}). {d}", ty.id, ty.version).unwrap()
        }
        _ => writeln!(out, "/// `{}` v{} ({class}).", ty.id, ty.version).unwrap(),
    }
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

/// Where `site-types` finds `cms-sdk`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// The `path` of the `cms-sdk` dependency, as cargo sees it where the crate
    /// is built: relative to the crate (`../../crates/cms-sdk` in this repo's
    /// `examples/`) or absolute (`/opt/wordrust/crates/cms-sdk` in the sandbox).
    pub sdk_path: String,
}

/// The namespace whose types the platform provides; `site-types` never emits it.
const CORE: &str = "core";

/// The types `site-types` covers: the site's own (not `core.*`), without taxonomies.
fn emitted(types: &[ObjectType]) -> BTreeMap<&str, Vec<&ObjectType>> {
    let mut by_ns: BTreeMap<&str, Vec<&ObjectType>> = BTreeMap::new();
    for t in types
        .iter()
        .filter(|t| !t.is_taxonomy() && t.namespace() != CORE)
    {
        by_ns.entry(t.namespace()).or_default().push(t);
    }
    by_ns
}

/// The crate's files (path relative to the crate root → text). Pure and
/// deterministic: the same types and options always give the same bytes.
///
/// The crate depends on the real `cms-sdk` and re-exports its value types as
/// `sdk`, so generated code and module code share one `Ref`, `Status`, codec.
pub fn files(types: &[ObjectType], options: &Options) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    let by_ns = emitted(types);
    let mut lib = String::from(
        "//! Generated by `cms codegen`. Do not edit.\n#![allow(clippy::all)]\n\npub use cms_sdk::types as sdk;\n",
    );
    for ns in by_ns.keys() {
        writeln!(lib, "pub mod {};", rust_ident(ns)).unwrap();
    }
    files.insert("src/lib.rs".to_string(), lib);
    for (ns, tys) in &by_ns {
        let mut src = String::from(
            "//! Generated by `cms codegen`. Do not edit.\n#![allow(deprecated)]\nuse crate::sdk;\nuse serde::{Deserialize, Serialize};\n\n",
        );
        for t in tys {
            emit_type(&mut src, t);
        }
        // One trailing newline, as rustfmt leaves it.
        while src.ends_with("\n\n") {
            src.pop();
        }
        files.insert(format!("src/{ns}.rs"), src);
    }
    files.insert(
        "Cargo.toml".to_string(),
        format!(
            r#"# Generated by `cms codegen`. Do not edit.
[package]
name = "site-types"
version = "0.1.0"
edition = "2024"
publish = false
description = "Generated by `cms codegen`: typed structs for the site's object types."

[dependencies]
cms-sdk = {{ path = {} }}
serde = {{ version = "1", features = ["derive"] }}
"#,
            toml_string(&options.sdk_path)
        ),
    );
    files
}

/// A TOML basic string.
fn toml_string(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

/// Writes the crate to `out` (creating it) and returns its files (for
/// snapshots). Files whose bytes are unchanged aren't rewritten, so cargo's
/// fingerprints stay warm; generated `src/*.rs` files of namespaces that no
/// longer exist are removed.
pub fn generate(
    types: &[ObjectType],
    out: &Path,
    options: &Options,
) -> std::io::Result<BTreeMap<String, String>> {
    let files = files(types, options);
    for (rel, text) in &files {
        let p = out.join(rel);
        std::fs::create_dir_all(p.parent().unwrap())?;
        if std::fs::read_to_string(&p).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&p, text)?;
        }
    }
    for stale in stale_files(out, &files)? {
        std::fs::remove_file(out.join(stale))?;
    }
    Ok(files)
}

/// Generated `src/*.rs` files under `out` that `files` no longer contains.
pub fn stale_files(out: &Path, files: &BTreeMap<String, String>) -> std::io::Result<Vec<String>> {
    let mut stale = Vec::new();
    let Ok(entries) = std::fs::read_dir(out.join("src")) else {
        return Ok(stale);
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let rel = format!("src/{name}");
        if name.ends_with(".rs")
            && !files.contains_key(&rel)
            && e.file_type()?.is_file()
            && std::fs::read_to_string(e.path())
                .is_ok_and(|t| t.starts_with("//! Generated by `cms codegen`."))
        {
            stale.push(rel);
        }
    }
    stale.sort();
    Ok(stale)
}

#[cfg(test)]
mod doc_text_tests {
    use super::doc_text;

    #[test]
    fn descriptions_cannot_leave_their_doc_comment() {
        let evil = "Events.\npub fn injected() {}\r\n// \u{202e}x\u{2028}y";
        let d = doc_text(evil);
        assert!(!d.contains(['\n', '\r', '\u{202e}', '\u{2028}']), "{d}");
        assert_eq!(doc_text("  An   event\tlisting. "), "An event listing.");
    }
}
