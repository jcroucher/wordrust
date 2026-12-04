//! CPT UI and ACF (E16c-03, `docs/migration/plugins.md` §6.1–6.2).
//!
//! - **CPT UI** (`cptui_post_types`, `cptui_taxonomies` options): each post
//!   type becomes an object type `site.<name>` (`schemas/site.<name>.toml`),
//!   with fields from its `supports`, a public route from its rewrite slug
//!   when it is public, and a terms field per taxonomy; each taxonomy becomes
//!   `site.<name>`.
//! - **ACF** (`acf-field-group` and `acf-field` posts): a group whose
//!   location is `post_type == X` (any number of OR'd rules of that form)
//!   adds its fields to X's type. Types converted from CPT UI get real
//!   fields (types per §6.1); core types take no new fields, so values go to
//!   the item's `ext` tail. Values come through the mapping plan's field
//!   rules; ACF's pointer rows (`_name` → `field_…`) are skipped.
//!
//! Everything not expressible is reported: other location rules, password
//! fields, repeaters and flexible content (ACF Pro), decimal numbers (kept as
//! text), and references to types that aren't converted.

use std::collections::{BTreeMap, BTreeSet};

use cms_wp::dump::Dump;
use cms_wp::inventory::FieldKind;
use serde_json::Value;

use super::{Item, php_json};
use crate::import::plan::{FieldAction, FieldRule, Origin};

/// What CPT UI and ACF give the import.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CptAcf {
    /// `schemas/site.<name>.toml` → its TOML.
    pub schemas: BTreeMap<String, String>,
    /// WordPress post type → object type.
    pub types: BTreeMap<String, String>,
    /// WordPress taxonomy → taxonomy.
    pub taxonomies: BTreeMap<String, String>,
    /// Field rules for the mapping plan (origin `plugin`).
    pub fields: Vec<FieldRule>,
    pub items: Vec<Item>,
}

/// `my-type` → `my_type` (type and field names allow `[a-z0-9_]`).
pub fn name(s: &str) -> String {
    let mut out: String = s
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if !out.starts_with(|c: char| c.is_ascii_lowercase()) {
        out.insert(0, 'x');
    }
    out.chars().take(47).collect()
}

fn s(v: &Value, key: &str) -> String {
    match &v[key] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn yes(v: &Value, key: &str) -> bool {
    matches!(&v[key], Value::Bool(true)) || matches!(v[key].as_str(), Some("true" | "1"))
}

/// A TOML string literal.
fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// Columns every object has: never field names.
const RESERVED: &[&str] = &cms_schema::load::SYSTEM_COLUMNS;

struct TypeDraft {
    id: String,
    label_one: String,
    label_many: String,
    description: String,
    public: bool,
    route: Option<String>,
    fields: Vec<(String, String)>,
    taxonomy: Option<bool>,
}

impl TypeDraft {
    fn toml(&self) -> String {
        let mut t = format!(
            "# Converted from CPT UI by the WordPress import (E16c-03).\nid = {}\nversion = 1\nclass = \"editorial\"\nlabel = {{ one = {}, many = {} }}\n",
            q(&self.id),
            q(&self.label_one),
            q(&self.label_many)
        );
        if !self.description.is_empty() {
            t.push_str(&format!("description = {}\n", q(&self.description)));
        }
        let read = if self.public {
            "public:published"
        } else {
            "content.manage"
        };
        let read = if self.taxonomy.is_some() && self.public {
            "public"
        } else {
            read
        };
        t.push_str(&format!(
            "permissions = {{ read = {}, write = \"content.manage\" }}\n",
            q(read)
        ));
        if let Some(r) = &self.route {
            t.push_str(&format!("routes = {{ public = {} }}\n", q(r)));
        }
        if let Some(h) = self.taxonomy {
            t.push_str(&format!("taxonomy = {{ hierarchical = {h} }}\n"));
        }
        t.push_str("\n[fields]\n");
        for (name, def) in &self.fields {
            t.push_str(&format!("{name} = {def}\n"));
        }
        t
    }

    fn has(&self, field: &str) -> bool {
        self.fields.iter().any(|(n, _)| n == field)
    }
}

/// Reads CPT UI and ACF from `dump`.
pub fn read(dump: &Dump) -> CptAcf {
    let mut out = CptAcf::default();
    let mut drafts: BTreeMap<String, TypeDraft> = BTreeMap::new();

    // ---- CPT UI ------------------------------------------------------------
    let taxonomies = dump
        .option("cptui_taxonomies")
        .and_then(php_json)
        .unwrap_or(Value::Null);
    let mut tax_for_type: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (slug, t) in taxonomies.as_object().into_iter().flatten() {
        let id = format!("site.{}", name(slug));
        for object in t["object_types"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            tax_for_type
                .entry(object.to_string())
                .or_default()
                .push(id.clone());
        }
        let draft = TypeDraft {
            id: id.clone(),
            label_one: non_empty(&s(t, "singular_label"), slug),
            label_many: non_empty(&s(t, "label"), slug),
            description: s(t, "description"),
            public: yes(t, "public"),
            route: None,
            fields: vec![(
                "description".into(),
                "{ type = \"text\", max = 2000 }".into(),
            )],
            taxonomy: Some(yes(t, "hierarchical")),
        };
        out.items.push(Item::mapped(
            "cpt-ui",
            format!("taxonomy {slug}"),
            format!("taxonomy {id}"),
        ));
        out.taxonomies.insert(slug.clone(), id.clone());
        drafts.insert(id, draft);
    }
    let post_types = dump
        .option("cptui_post_types")
        .and_then(php_json)
        .unwrap_or(Value::Null);
    for (slug, t) in post_types.as_object().into_iter().flatten() {
        let id = format!("site.{}", name(slug));
        let public = yes(t, "public");
        let hierarchical = yes(t, "hierarchical");
        let supports: BTreeSet<String> = t["supports"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        let mut fields: Vec<(String, String)> = Vec::new();
        if supports.contains("title") || supports.is_empty() {
            fields.push((
                "title".into(),
                "{ type = \"text\", required = true, max = 300, searchable = true }".into(),
            ));
            let unique = if hierarchical {
                "index = true"
            } else {
                "unique = true"
            };
            fields.push((
                "slug".into(),
                format!("{{ type = \"slug\", from = \"title\", {unique} }}"),
            ));
        }
        if supports.contains("editor") {
            fields.push((
                "body".into(),
                "{ type = \"richtext\", searchable = true }".into(),
            ));
        }
        if supports.contains("excerpt") {
            fields.push(("excerpt".into(), "{ type = \"text\", max = 5000 }".into()));
        }
        if supports.contains("thumbnail") {
            fields.push((
                "featured_image".into(),
                "{ type = \"media\", on_delete = \"set_null\" }".into(),
            ));
        }
        if hierarchical || supports.contains("page-attributes") {
            fields.push((
                "parent".into(),
                format!(
                    "{{ type = \"ref\", to = {}, on_delete = \"set_null\" }}",
                    q(&id)
                ),
            ));
            fields.push((
                "menu_order".into(),
                "{ type = \"int\", default = 0 }".into(),
            ));
        }
        for tax in tax_for_type.get(slug).into_iter().flatten() {
            let field = tax.trim_start_matches("site.").to_string();
            fields.push((
                field,
                format!("{{ type = \"terms\", taxonomy = {} }}", q(tax)),
            ));
        }
        let rewrite = non_empty(&s(t, "rewrite_slug"), slug);
        let route = public.then(|| {
            if hierarchical {
                format!("/{rewrite}/{{path}}")
            } else {
                format!("/{rewrite}/{{slug}}")
            }
        });
        for unsupported in supports.iter().filter(|s| {
            ["comments", "trackbacks", "custom-fields", "post-formats"].contains(&s.as_str())
        }) {
            out.items.push(Item::reported(
                "cpt-ui",
                format!("post type {slug}: supports {unsupported}"),
                match unsupported.as_str() {
                    "custom-fields" => {
                        "its meta comes through the field rules (ACF) or the ext tail"
                    }
                    "comments" | "trackbacks" => "comments aren't imported yet",
                    _ => "post formats have no counterpart",
                },
            ));
        }
        out.items.push(Item::mapped(
            "cpt-ui",
            format!("post type {slug}"),
            format!(
                "type {id}{}",
                route
                    .as_deref()
                    .map(|r| format!(" at {r}"))
                    .unwrap_or_default()
            ),
        ));
        out.types.insert(slug.clone(), id.clone());
        drafts.insert(
            id.clone(),
            TypeDraft {
                id,
                label_one: non_empty(&s(t, "singular_label"), slug),
                label_many: non_empty(&s(t, "label"), slug),
                description: s(t, "description"),
                public,
                route,
                fields,
                taxonomy: None,
            },
        );
    }

    // ---- ACF ------------------------------------------------------------------
    let posts = dump.rows("posts");
    let field_posts: Vec<&cms_wp::dump::Row> = posts
        .iter()
        .filter(|r| r["post_type"].as_deref() == Some("acf-field"))
        .collect();
    let children = |parent: &str| -> Vec<&cms_wp::dump::Row> {
        let mut v: Vec<&cms_wp::dump::Row> = field_posts
            .iter()
            .copied()
            .filter(|r| r["post_parent"].as_deref() == Some(parent))
            .collect();
        v.sort_by_key(|r| {
            r["menu_order"]
                .as_deref()
                .and_then(|m| m.parse::<i64>().ok())
                .unwrap_or(0)
        });
        v
    };
    for group in posts
        .iter()
        .filter(|r| r["post_type"].as_deref() == Some("acf-field-group"))
    {
        let title = group["post_title"].clone().unwrap_or_default();
        let settings = group["post_content"]
            .as_deref()
            .and_then(php_json)
            .unwrap_or(Value::Null);
        // Location: OR of AND groups; we take `post_type == X` groups.
        let mut targets: Vec<String> = Vec::new();
        let mut unsupported = Vec::new();
        for and in settings["location"].as_array().into_iter().flatten() {
            let rules: Vec<&Value> = and.as_array().into_iter().flatten().collect();
            match rules.as_slice() {
                [r] if r["param"] == "post_type" && r["operator"] == "==" => {
                    targets.push(r["value"].as_str().unwrap_or_default().to_string())
                }
                _ => unsupported.push(
                    rules
                        .iter()
                        .map(|r| {
                            format!("{} {} {}", s(r, "param"), s(r, "operator"), s(r, "value"))
                        })
                        .collect::<Vec<_>>()
                        .join(" and "),
                ),
            }
        }
        let id = group["ID"].clone().unwrap_or_default();
        let fields = children(&id);
        if !unsupported.is_empty() || targets.is_empty() {
            out.items.push(Item::reported(
                "acf",
                format!("field group {title}"),
                format!(
                    "its location ({}) can't be expressed as a type; its {} field(s) keep their values in the ext tail",
                    if unsupported.is_empty() { "none".into() } else { unsupported.join("; or ") },
                    fields.len()
                ),
            ));
            for f in &fields {
                out.items.push(Item::reported(
                    "acf",
                    format!("field {}", f["post_excerpt"].as_deref().unwrap_or_default()),
                    "in a field group with an unsupported location",
                ));
            }
            continue;
        }
        out.items.push(Item::mapped(
            "acf",
            format!("field group {title}"),
            format!("fields on {}", targets.join(", ")),
        ));
        for wp_type in &targets {
            let target = match wp_type.as_str() {
                "post" => Some("core.article".to_string()),
                "page" => Some("core.page".to_string()),
                other => out.types.get(other).cloned(),
            };
            for f in &fields {
                add_field(
                    &mut out,
                    &mut drafts,
                    &children,
                    wp_type,
                    target.as_deref(),
                    f,
                    "",
                );
            }
        }
    }

    for (id, draft) in drafts {
        out.schemas
            .insert(format!("schemas/{id}.toml"), draft.toml());
    }
    out
}

fn non_empty(v: &str, fallback: &str) -> String {
    if v.trim().is_empty() {
        fallback.to_string()
    } else {
        v.trim().to_string()
    }
}

/// One ACF field (and its sub-fields, for groups) onto `wp_type`'s target.
fn add_field<'a>(
    out: &mut CptAcf,
    drafts: &mut BTreeMap<String, TypeDraft>,
    children: &dyn Fn(&str) -> Vec<&'a cms_wp::dump::Row>,
    wp_type: &str,
    target: Option<&str>,
    f: &cms_wp::dump::Row,
    prefix: &str,
) {
    let raw_name = f["post_excerpt"].clone().unwrap_or_default();
    let meta_key = format!("{prefix}{raw_name}");
    let label = f["post_title"].clone().unwrap_or_default();
    let st = f["post_content"]
        .as_deref()
        .and_then(php_json)
        .unwrap_or(Value::Null);
    let kind = st["type"].as_str().unwrap_or("text").to_string();
    let source = format!("field {meta_key} ({kind}) on {wp_type}");
    let pointer = |out: &mut CptAcf| {
        out.fields.push(FieldRule {
            post_type: wp_type.to_string(),
            from: format!("_{meta_key}"),
            action: FieldAction::Skip,
            to: None,
            kind: FieldKind::Text,
            origin: Origin::Plugin,
            reason: Some("ACF's pointer to the field's definition.".into()),
            affected: 0,
        });
    };
    if kind == "group" {
        let id = f["ID"].clone().unwrap_or_default();
        let subs = children(&id);
        out.items.push(Item::mapped(
            "acf",
            source,
            format!(
                "{} sub-field(s), flattened as {meta_key}_<name>",
                subs.len()
            ),
        ));
        pointer(out);
        for sub in subs {
            add_field(
                out,
                drafts,
                children,
                wp_type,
                target,
                sub,
                &format!("{meta_key}_"),
            );
        }
        return;
    }
    if ["message", "tab", "accordion"].contains(&kind.as_str()) {
        out.items
            .push(Item::mapped("acf", source, "layout only: no data"));
        return;
    }
    let Some(target) = target else {
        out.items.push(Item::reported(
            "acf",
            source,
            format!("“{wp_type}” isn't converted, so its fields have nowhere to go"),
        ));
        return;
    };
    let skip = |out: &mut CptAcf, why: &str| {
        out.fields.push(FieldRule {
            post_type: wp_type.to_string(),
            from: meta_key.clone(),
            action: FieldAction::Skip,
            to: None,
            kind: FieldKind::Text,
            origin: Origin::Plugin,
            reason: Some(why.to_string()),
            affected: 0,
        });
    };
    if kind == "password" {
        out.items.push(Item::reported(
            "acf",
            source,
            "a password field: not imported",
        ));
        skip(out, "ACF password fields aren't imported.");
        pointer(out);
        return;
    }
    if ["repeater", "flexible_content", "clone"].contains(&kind.as_str()) {
        out.items.push(Item::reported(
            "acf",
            source,
            "ACF Pro layout fields: their rows stay in the ext tail as they are",
        ));
        return;
    }
    let mut field = name(&meta_key);
    if RESERVED.contains(&field.as_str()) {
        field = format!("acf_{field}");
    }
    let mut note = String::new();
    let (def, ext_kind) = field_def(&kind, &label, &st, out, &mut note);
    let is_core = target.starts_with("core.");
    if is_core {
        out.fields.push(FieldRule {
            post_type: wp_type.to_string(),
            from: meta_key.clone(),
            action: FieldAction::Ext,
            to: Some(field.clone()),
            kind: ext_kind,
            origin: Origin::Plugin,
            reason: Some(format!(
                "ACF field “{label}”: core types take no new fields, so it's kept in ext."
            )),
            affected: 0,
        });
        out.items.push(Item::mapped(
            "acf",
            source,
            format!("{target} ext.{field}{note}"),
        ));
    } else if let Some(draft) = drafts.get_mut(target) {
        if draft.has(&field) {
            field = format!("acf_{field}");
        }
        draft.fields.push((field.clone(), def));
        out.fields.push(FieldRule {
            post_type: wp_type.to_string(),
            from: meta_key.clone(),
            action: FieldAction::Field,
            to: Some(field.clone()),
            kind: ext_kind,
            origin: Origin::Plugin,
            reason: None,
            affected: 0,
        });
        out.items.push(Item::mapped(
            "acf",
            source,
            format!("{target}.{field}{note}"),
        ));
    }
    pointer(out);
}

/// The field definition (inline TOML) for an ACF field, and how its values
/// look for the ext tail. `note` says what was approximated.
fn field_def(
    kind: &str,
    label: &str,
    st: &Value,
    out: &CptAcf,
    note: &mut String,
) -> (String, FieldKind) {
    let label = format!("label = {}", q(label));
    let required = if st["required"] == 1 || st["required"] == "1" || st["required"] == true {
        ", required = true"
    } else {
        ""
    };
    let num = |k: &str| {
        st[k]
            .as_i64()
            .or_else(|| st[k].as_str().and_then(|v| v.parse::<i64>().ok()))
    };
    match kind {
        "text" | "textarea" => {
            let max = num("maxlength")
                .filter(|m| *m > 0)
                .map(|m| format!(", max = {m}"))
                .unwrap_or_default();
            let multi = if kind == "textarea" {
                ", multiline = true"
            } else {
                ""
            };
            (
                format!("{{ type = \"text\", {label}{required}{max}{multi} }}"),
                FieldKind::Text,
            )
        }
        "number" | "range" => {
            let step = st["step"]
                .as_str()
                .map(str::to_string)
                .or_else(|| st["step"].as_f64().map(|v| v.to_string()))
                .unwrap_or_default();
            if step.contains('.') && step.trim_end_matches('0') != "1." {
                note.push_str(" (decimals: kept as text, as there's no decimal field type)");
                (
                    format!("{{ type = \"text\", {label}{required}, max = 40 }}"),
                    FieldKind::Text,
                )
            } else {
                let min = num("min")
                    .map(|m| format!(", min = {m}"))
                    .unwrap_or_default();
                let max = num("max")
                    .map(|m| format!(", max = {m}"))
                    .unwrap_or_default();
                (
                    format!("{{ type = \"int\", {label}{required}{min}{max} }}"),
                    FieldKind::Int,
                )
            }
        }
        "email" => (
            format!("{{ type = \"email\", {label}{required} }}"),
            FieldKind::Text,
        ),
        "url" => (
            format!("{{ type = \"url\", {label}{required} }}"),
            FieldKind::Text,
        ),
        "wysiwyg" => (
            format!("{{ type = \"richtext\", {label}{required} }}"),
            FieldKind::Html,
        ),
        "image" | "file" => (
            format!("{{ type = \"media\", {label}, on_delete = \"set_null\" }}"),
            FieldKind::IdRef,
        ),
        "select" | "radio" | "button_group" if st["multiple"] != 1 && st["multiple"] != "1" => {
            let options: Vec<String> = st["choices"]
                .as_object()
                .map(|m| m.keys().map(|k| q(k)).collect())
                .unwrap_or_default();
            if options.is_empty() {
                (
                    format!("{{ type = \"text\", {label}{required} }}"),
                    FieldKind::Text,
                )
            } else {
                (
                    format!(
                        "{{ type = \"enum\", {label}{required}, options = [{}] }}",
                        options.join(", ")
                    ),
                    FieldKind::Text,
                )
            }
        }
        "true_false" => (
            format!("{{ type = \"bool\", {label}, default = false }}"),
            FieldKind::Bool,
        ),
        "date_picker" => (
            format!("{{ type = \"date\", {label}{required} }}"),
            FieldKind::Date,
        ),
        "date_time_picker" => (
            format!("{{ type = \"datetime\", {label}{required} }}"),
            FieldKind::Datetime,
        ),
        "time_picker" => (
            format!("{{ type = \"text\", {label}{required}, max = 8 }}"),
            FieldKind::Text,
        ),
        "color_picker" => (
            format!(
                "{{ type = \"text\", {label}{required}, max = 9, pattern = \"^#[0-9a-fA-F]{{3,8}}$\" }}"
            ),
            FieldKind::Text,
        ),
        "relationship" | "post_object" | "page_link" => {
            let single = kind == "post_object" && st["multiple"] != 1 && st["multiple"] != "1";
            let to: Vec<String> = st["post_type"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(|t| match t {
                    "post" => Some("core.article".to_string()),
                    "page" => Some("core.page".to_string()),
                    other => out.types.get(other).cloned(),
                })
                .collect();
            match to.as_slice() {
                [one] if single => (
                    format!(
                        "{{ type = \"ref\", {label}, to = {}, on_delete = \"set_null\" }}",
                        q(one)
                    ),
                    FieldKind::IdRef,
                ),
                // `refs` fields aren't writable yet (no join-table writes),
                // so several items stay a json list of their ids.
                [_] => {
                    note.push_str(" (several items: kept as a list of their WordPress ids until refs fields can be written)");
                    (
                        format!("{{ type = \"json\", {label} }}"),
                        FieldKind::Serialized,
                    )
                }
                _ => {
                    note.push_str(" (links to several types: kept as a list of ids)");
                    (
                        format!("{{ type = \"json\", {label} }}"),
                        FieldKind::Serialized,
                    )
                }
            }
        }
        // Checkbox and multiple select lists, links, maps, galleries, users,
        // taxonomy pickers and anything else: kept whole as JSON.
        _ => {
            if ![
                "checkbox",
                "select",
                "link",
                "google_map",
                "oembed",
                "gallery",
            ]
            .contains(&kind)
            {
                note.push_str(&format!(" ({kind}: kept as JSON)"));
            }
            (
                format!("{{ type = \"json\", {label} }}"),
                FieldKind::Serialized,
            )
        }
    }
}
