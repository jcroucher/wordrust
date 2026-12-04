//! TOML -> JSON -> JSON Schema validation -> typed model -> semantic checks.
//! Every error carries a path: `<file>: /fields/venue/to: …`.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::Value;

use crate::model::{FieldType, ObjectType, column_name};

/// Route placeholders core fills itself: date parts of `published_at`, and `path`
/// (the parent chain plus slug, for types with a `parent` ref to themselves).
pub const SYSTEM_PLACEHOLDERS: [&str; 4] = ["yyyy", "mm", "dd", "path"];

pub const JSON_SCHEMA: &str = include_str!("../cms-object-type.schema.json");

#[derive(Debug, Clone, PartialEq)]
pub struct SchemaError {
    pub file: String,
    /// JSON Pointer into the schema document, e.g. `/fields/venue/to`.
    pub path: String,
    pub message: String,
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = if self.path.is_empty() {
            "/"
        } else {
            &self.path
        };
        write!(f, "{}: {}: {}", self.file, path, self.message)
    }
}

fn validator() -> &'static jsonschema::Validator {
    static V: OnceLock<jsonschema::Validator> = OnceLock::new();
    V.get_or_init(|| {
        let schema: Value = serde_json::from_str(JSON_SCHEMA).expect("schema json");
        jsonschema::validator_for(&schema).expect("valid JSON Schema")
    })
}

fn err(file: &str, path: impl Into<String>, message: impl Into<String>) -> SchemaError {
    SchemaError {
        file: file.into(),
        path: path.into(),
        message: message.into(),
    }
}

/// Parse and validate one schema file's text. Cross-type checks run in [`load_set`].
pub fn parse(file: &str, text: &str) -> Result<ObjectType, Vec<SchemaError>> {
    let doc: toml::Table =
        toml::from_str(text).map_err(|e| vec![err(file, "", format!("TOML: {}", e.message()))])?;
    let json = serde_json::to_value(&doc).map_err(|e| vec![err(file, "", e.to_string())])?;
    parse_value(file, json)
}

/// Like [`parse`], for a schema already in JSON form: the authoring format,
/// or a serialised [`ObjectType`] (as `object_types.schema` stores it; null
/// members are dropped first). Same validation as a schema file, so an export
/// bundle's types go through the same checks as a release's (E09c-02).
pub fn parse_value(file: &str, mut json: Value) -> Result<ObjectType, Vec<SchemaError>> {
    strip_nulls(&mut json);
    let mut errors: Vec<SchemaError> = validator()
        .iter_errors(&json)
        .map(|e| err(file, e.instance_path().to_string(), e.to_string()))
        .collect();
    // `if/then` branches report every failing keyword; keep the most specific (longest path) first.
    errors.sort_by(|a, b| {
        b.path
            .len()
            .cmp(&a.path.len())
            .then(a.message.cmp(&b.message))
    });
    errors.dedup();
    if !errors.is_empty() {
        return Err(errors);
    }
    let ty: ObjectType =
        serde_json::from_value(json).map_err(|e| vec![err(file, "", e.to_string())])?;
    let errors = local_checks(file, &ty);
    if errors.is_empty() {
        Ok(ty)
    } else {
        Err(errors)
    }
}

/// Checks the JSON Schema cannot express but that need only this file (data-model.md §4).
pub const SYSTEM_COLUMNS: [&str; 14] = [
    "id",
    "status",
    "locale",
    "translation_group",
    "author_id",
    "created_at",
    "updated_at",
    "published_at",
    "version",
    "search",
    "search_text",
    "ext",
    "deleted_at",
    "idempotency_key",
];

fn local_checks(file: &str, ty: &ObjectType) -> Vec<SchemaError> {
    let mut errors = Vec::new();
    // Kept out of the JSON Schema: `not` produces unreadable messages there.
    for name in ty
        .fields
        .keys()
        .filter(|n| SYSTEM_COLUMNS.contains(&n.as_str()))
    {
        errors.push(err(
            file,
            format!("/fields/{name}"),
            format!("`{name}` is a system column; choose another field name"),
        ));
    }
    if ty.class == crate::model::Class::Record {
        for (key, present) in [
            ("routes", !ty.routes.is_empty()),
            ("revisions", ty.revisions.is_some()),
            ("taxonomy", ty.taxonomy.is_some()),
        ] {
            if present {
                errors.push(err(
                    file,
                    format!("/{key}"),
                    format!("`{key}` is only allowed on editorial types"),
                ));
            }
        }
    }
    for (name, f) in &ty.fields {
        let p = format!("/fields/{name}");
        if let Some(from) = &f.from
            && !ty.fields.contains_key(from)
        {
            errors.push(err(
                file,
                format!("{p}/from"),
                format!("unknown field `{from}`"),
            ));
        }
        for (i, rule) in f.rules.iter().enumerate() {
            let (rname, arg) = rule.split_once(':').unwrap_or((rule.as_str(), ""));
            match rname {
                "gte" | "gt" | "lte" | "lt" | "ne" | "required_with" | "unique_with" => {
                    if !ty.fields.contains_key(arg) {
                        errors.push(err(
                            file,
                            format!("{p}/rules/{i}"),
                            format!("rule `{rule}` names unknown field `{arg}`"),
                        ));
                    }
                }
                "regex" | "in" | "required_if" | "future" | "past" => {}
                _ => errors.push(err(
                    file,
                    format!("{p}/rules/{i}"),
                    format!("unknown rule `{rname}`"),
                )),
            }
        }
        if f.ty == FieldType::Json && (f.index || f.unique) {
            errors.push(err(
                file,
                &p,
                "json fields live in `ext` and can't take `index`/`unique`",
            ));
        }
        if f.on_delete == Some(crate::model::OnDelete::SetNull) && f.required {
            errors.push(err(
                file,
                format!("{p}/on_delete"),
                "`set_null` needs an optional field",
            ));
        }
    }
    for (key, lists) in [("indexes", &ty.indexes), ("unique", &ty.unique)] {
        for (i, cols) in lists.iter().enumerate() {
            for (j, c) in cols.iter().enumerate() {
                if column_name(ty, c).is_none() {
                    errors.push(err(
                        file,
                        format!("/{key}/{i}/{j}"),
                        format!("`{c}` is not a column-backed field"),
                    ));
                }
            }
        }
    }
    for (route, pattern) in &ty.routes {
        for ph in pattern
            .split('{')
            .skip(1)
            .filter_map(|s| s.split('}').next())
        {
            let field = ph.split(':').next().unwrap_or(ph);
            if !ty.fields.contains_key(field) && !SYSTEM_PLACEHOLDERS.contains(&field) {
                errors.push(err(
                    file,
                    format!("/routes/{route}"),
                    format!("placeholder `{{{ph}}}` names unknown field"),
                ));
            }
        }
    }
    errors
}

/// A set of types loaded together, with cross-type checks.
#[derive(Debug, Clone)]
pub struct TypeSet {
    pub types: Vec<ObjectType>,
    pub files: HashMap<String, PathBuf>,
}

/// Loads every `*.toml` under `dir` (recursively) and checks references between them.
pub fn load_dir(dir: &Path) -> Result<TypeSet, Vec<SchemaError>> {
    let mut paths = Vec::new();
    collect(dir, &mut paths);
    paths.sort();
    let sources: Vec<(String, String)> = paths
        .iter()
        .map(|p| {
            (
                p.strip_prefix(dir).unwrap_or(p).display().to_string(),
                std::fs::read_to_string(p).unwrap(),
            )
        })
        .collect();
    let mut set = load_set(&sources)?;
    for (name, path) in sources.iter().map(|(n, _)| n).zip(&paths) {
        set.files.insert(name.clone(), path.clone());
    }
    Ok(set)
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|e| e == "toml") {
            out.push(p);
        }
    }
}

/// `sources` = (file label, text). Returns types in dependency order (FK targets first).
pub fn load_set(sources: &[(String, String)]) -> Result<TypeSet, Vec<SchemaError>> {
    let parsed = sources
        .iter()
        .map(|(file, text)| (file.clone(), parse(file, text)))
        .collect();
    check_set(parsed)
}

/// [`load_set`] for schemas in JSON form ([`parse_value`]).
pub fn load_values(sources: Vec<(String, Value)>) -> Result<TypeSet, Vec<SchemaError>> {
    let parsed = sources
        .into_iter()
        .map(|(file, json)| {
            let r = parse_value(&file, json);
            (file, r)
        })
        .collect();
    check_set(parsed)
}

/// Turns a serialised [`ObjectType`] back into authoring form: `None`s
/// (nulls) and the `#[serde(default)]` members at their defaults (`false`,
/// empty lists and maps) are dropped. `Option<bool>` members such as `pii`
/// keep an explicit `false`.
fn strip_nulls(v: &mut Value) {
    const DEFAULT_FALSE: &[&str] = &[
        "required",
        "unique",
        "index",
        "searchable",
        "hidden",
        "big",
        "ordered",
        "hierarchical",
    ];
    const DEFAULT_EMPTY: &[&str] = &[
        "rules", "options", "schemes", "routes", "indexes", "unique", "aliases",
    ];
    match v {
        Value::Object(map) => {
            map.retain(|k, v| {
                !(v.is_null()
                    || (DEFAULT_FALSE.contains(&k.as_str()) && v == &Value::Bool(false))
                    || (DEFAULT_EMPTY.contains(&k.as_str())
                        && (v.as_array().is_some_and(Vec::is_empty)
                            || v.as_object().is_some_and(serde_json::Map::is_empty))))
            });
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

type Parsed = Vec<(String, Result<ObjectType, Vec<SchemaError>>)>;

fn check_set(parsed: Parsed) -> Result<TypeSet, Vec<SchemaError>> {
    let mut errors = Vec::new();
    let mut types = Vec::new();
    let mut file_of = HashMap::new();
    for (file, result) in parsed {
        match result {
            Ok(t) => {
                file_of.insert(t.id.clone(), file);
                types.push(t);
            }
            Err(e) => errors.extend(e),
        }
    }
    let ids: HashMap<&str, &ObjectType> = types.iter().map(|t| (t.id.as_str(), t)).collect();
    for t in &types {
        let file = &file_of[&t.id];
        for (name, f) in &t.fields {
            let p = format!("/fields/{name}");
            if let Some(to) = &f.to {
                match ids.get(to.as_str()) {
                    None => {
                        errors.push(err(file, format!("{p}/to"), format!("unknown type `{to}`")))
                    }
                    Some(target) if target.is_taxonomy() => errors.push(err(
                        file,
                        format!("{p}/to"),
                        format!("`{to}` is a taxonomy; use `type = \"terms\"`"),
                    )),
                    _ => {}
                }
            }
            if let Some(tax) = &f.taxonomy {
                match ids.get(tax.as_str()) {
                    Some(target) if target.is_taxonomy() => {}
                    Some(_) => errors.push(err(
                        file,
                        format!("{p}/taxonomy"),
                        format!("`{tax}` is not a taxonomy"),
                    )),
                    None => errors.push(err(
                        file,
                        format!("{p}/taxonomy"),
                        format!("unknown taxonomy `{tax}`"),
                    )),
                }
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    order(&mut types).map_err(|cycle| {
        vec![err(
            "",
            "",
            format!("reference cycle between types: {cycle}"),
        )]
    })?;
    Ok(TypeSet {
        types,
        files: HashMap::new(),
    })
}

/// Topological order so FK targets are created first. Self-references are allowed.
fn order(types: &mut Vec<ObjectType>) -> Result<(), String> {
    let mut done: Vec<ObjectType> = Vec::new();
    let mut pending: Vec<ObjectType> = std::mem::take(types);
    while !pending.is_empty() {
        let before = pending.len();
        let (ready, rest): (Vec<_>, Vec<_>) = pending.into_iter().partition(|t| {
            t.fields
                .values()
                .filter_map(|f| f.to.as_deref())
                .all(|to| to == t.id || done.iter().any(|d| d.id == to))
        });
        if ready.is_empty() {
            return Err(rest
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>()
                .join(", "));
        }
        done.extend(ready);
        pending = rest;
        debug_assert!(pending.len() < before);
    }
    *types = done;
    Ok(())
}

#[cfg(test)]
mod value_tests {
    use super::*;

    /// A stored schema (`object_types.schema`, a serialised `ObjectType`)
    /// validates and reads back as the same type.
    #[test]
    fn serialised_types_round_trip_through_validation() {
        let dirs = [
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples"),
        ];
        let mut n = 0;
        for dir in dirs {
            let mut paths = Vec::new();
            if dir.is_dir() {
                collect(&dir, &mut paths);
            }
            for p in paths {
                if p.components().any(|c| c.as_os_str() == "target") {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                let Ok(ty) = parse("x", &text) else { continue };
                let json = serde_json::to_value(&ty).unwrap();
                let back =
                    parse_value("x", json).unwrap_or_else(|e| panic!("{}: {e:?}", p.display()));
                assert_eq!(back, ty, "{}", p.display());
                n += 1;
            }
        }
        assert!(n >= 4, "{n}");
        let mut bad = serde_json::to_value(parse("x", "id = \"a.b\"\nversion = 1\nclass = \"editorial\"\nlabel = { one = \"A\", many = \"As\" }\npermissions = { read = \"public\", write = \"editor\" }\n[fields]\ntitle = { type = \"text\" }\n").unwrap()).unwrap();
        bad["fields"]["x; DROP TABLE users"] = serde_json::json!({"type": "text"});
        assert!(parse_value("x", bad).is_err());
    }
}
