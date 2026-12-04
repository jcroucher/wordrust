//! Section files: a minijinja template with `{#- schema … -#}` TOML front-matter
//! declaring its settings, data queries, cacheability and page region.
//! Ported from the S4 spike (`spikes/s4-render/sections`).

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Map, Value as Json};

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Cacheability {
    Public,
    PerRole,
    PerUser,
    /// Default, so a forgotten declaration is never wrongly shared.
    #[default]
    None,
}

/// Where the layout places a section's HTML.
#[derive(Deserialize, serde::Serialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Region {
    Header,
    #[default]
    Main,
    Footer,
}

/// A declared data query. Argument values are literals, or references:
/// `{ setting = "count" }` (a section setting) or `{ context = "term_id" }`
/// (a per-request value, see [`crate::queries::ContextArgs`]).
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct QueryDecl {
    pub name: String,
    #[serde(default)]
    pub args: BTreeMap<String, toml::Value>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SettingDef {
    #[serde(rename = "type")]
    pub kind: String,
    pub label: Option<String>,
    pub default: Option<toml::Value>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub options: Option<Vec<String>>,
}

#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct BlocksDef {
    #[serde(default)]
    pub allowed: Vec<String>,
    pub max: Option<usize>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SectionSchema {
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub cache: Cacheability,
    #[serde(default)]
    pub region: Region,
    #[serde(default)]
    pub queries: BTreeMap<String, QueryDecl>,
    #[serde(default)]
    pub settings: BTreeMap<String, SettingDef>,
    #[serde(default)]
    pub blocks: BlocksDef,
    /// Whether editors may add this section to a page's section-list body
    /// (E04-04). Only `main`-region sections can be; default true.
    #[serde(default = "yes")]
    pub pages: bool,
    /// Settings renamed by a later version: old key → new key. The
    /// override-survival contract (E16a-10) accepts a removed setting only
    /// when it is migrated here.
    #[serde(default)]
    pub migrate: BTreeMap<String, String>,
}

fn yes() -> bool {
    true
}

impl SectionSchema {
    /// Whether a page's section-list body may use this section.
    pub fn for_pages(&self) -> bool {
        self.pages && self.region == Region::Main
    }
}

/// A JSON template: an ordered section list.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct JsonTemplate {
    #[serde(default = "default_layout")]
    pub layout: String,
    pub sections: Vec<SectionInstance>,
}

fn default_layout() -> String {
    "default".into()
}

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct SectionInstance {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub settings: Map<String, Json>,
    #[serde(default)]
    pub blocks: Vec<BlockInstance>,
}

#[derive(Deserialize, serde::Serialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct BlockInstance {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub settings: Map<String, Json>,
    /// `<section cms_id>/<block id>`, set when the section is planned
    /// (never read from a template file).
    #[serde(default, skip_deserializing)]
    pub cms_id: String,
}

/// Splits `{#- schema … -#}` front-matter from the template body.
pub fn split_front_matter(src: &str) -> Result<(SectionSchema, &str), String> {
    let rest = src
        .trim_start()
        .strip_prefix("{#- schema")
        .ok_or("missing `{#- schema` front-matter")?;
    let end = rest.find("-#}").ok_or("unterminated schema front-matter")?;
    let schema: SectionSchema = toml::from_str(&rest[..end]).map_err(|e| e.to_string())?;
    Ok((schema, &rest[end + 3..]))
}

/// Applies defaults and validates a section instance's settings against its
/// schema. Unknown keys, wrong types and out-of-range values fail.
pub fn resolve_settings(
    s: &SectionInstance,
    schema: &SectionSchema,
    colors: &BTreeSet<String>,
) -> Result<Map<String, Json>, String> {
    let bad = |key: &str, reason: &str| format!("section {:?}: setting {key:?}: {reason}", s.id);
    let out = resolve_values(
        &format!("section {:?}", s.id),
        &s.settings,
        &schema.settings,
        colors,
    )?;
    if let Some(max) = schema.blocks.max
        && s.blocks.len() > max
    {
        return Err(bad(
            "blocks",
            &format!("{} blocks, at most {max}", s.blocks.len()),
        ));
    }
    if let Some(b) = s
        .blocks
        .iter()
        .find(|b| !schema.blocks.allowed.contains(&b.kind))
    {
        return Err(bad("blocks", &format!("block type {} not allowed", b.kind)));
    }
    Ok(out)
}

/// Applies defaults and validates `values` against setting definitions.
/// `what` names the owner in errors (`section "hero"`, `block "b1"`).
/// `color-token` values must name a colour token (E06-06).
pub fn resolve_values(
    what: &str,
    values: &Map<String, Json>,
    defs: &BTreeMap<String, SettingDef>,
    colors: &BTreeSet<String>,
) -> Result<Map<String, Json>, String> {
    let bad = |key: &str, reason: &str| format!("{what}: setting {key:?}: {reason}");
    if let Some(key) = values.keys().find(|k| !defs.contains_key(*k)) {
        return Err(bad(key, "unknown setting"));
    }
    let mut out = Map::new();
    for (key, def) in defs {
        let value = match values.get(key) {
            Some(v) => v.clone(),
            None => match &def.default {
                Some(d) => serde_json::to_value(d).map_err(|e| bad(key, &e.to_string()))?,
                None => Json::Null,
            },
        };
        match def.kind.as_str() {
            "range" | "int" => {
                let n = value
                    .as_i64()
                    .ok_or_else(|| bad(key, "expected an integer"))?;
                if def.min.is_some_and(|m| n < m) || def.max.is_some_and(|m| n > m) {
                    return Err(bad(key, &format!("{n} is out of range")));
                }
            }
            "select" => {
                let v = value.as_str().unwrap_or_default();
                if !def
                    .options
                    .as_ref()
                    .is_some_and(|o| o.iter().any(|x| x == v))
                {
                    return Err(bad(key, &format!("{v:?} is not an option")));
                }
            }
            "text" => {
                let v = value.as_str().ok_or_else(|| bad(key, "expected text"))?;
                if def
                    .max
                    .is_some_and(|m| i64::try_from(v.chars().count()).unwrap_or(i64::MAX) > m)
                {
                    return Err(bad(key, "too long"));
                }
            }
            "bool" => {
                if !value.is_boolean() {
                    return Err(bad(key, "expected true or false"));
                }
            }
            "url" => {
                let v = value.as_str().ok_or_else(|| bad(key, "expected a URL"))?;
                if !crate::safe_url(v) || v.starts_with('#') {
                    return Err(bad(
                        key,
                        "use a site path (/about) or an http(s) or mailto URL",
                    ));
                }
            }
            "richtext" => {
                // A Tiptap document (or nothing). Templates get it as cached,
                // sanitised HTML, never the AST.
                if !value.is_null() && value.get("type").and_then(Json::as_str) != Some("doc") {
                    return Err(bad(key, "expected a rich-text document"));
                }
            }
            "tree" => {
                // A block tree (E16b-03): checked and its text sanitised.
                let normalized =
                    crate::tree::normalize(&value, colors).map_err(|e| bad(key, &e))?;
                out.insert(key.clone(), normalized);
                continue;
            }
            "color-token" => {
                let v = value
                    .as_str()
                    .ok_or_else(|| bad(key, "expected a colour token name"))?;
                if !colors.contains(v) {
                    return Err(bad(
                        key,
                        &format!("unknown token reference {v:?} (not in tokens.json color.light)"),
                    ));
                }
            }
            other => return Err(bad(key, &format!("unknown setting type {other:?}"))),
        }
        out.insert(key.clone(), value);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"{#- schema
name = "List"
region = "main"
[settings]
count = { type = "range", min = 1, max = 5, default = 3 }
heading = { type = "text", default = "Hi", max = 4 }
style = { type = "select", options = ["a", "b"], default = "a" }
-#}
<p>{{ section.settings.count }}</p>"#;

    fn instance(settings: Json) -> SectionInstance {
        serde_json::from_value(serde_json::json!({"id": "s", "type": "list", "settings": settings}))
            .unwrap()
    }

    #[test]
    fn richtext_settings_take_a_document_or_nothing() {
        let (schema, _) = split_front_matter(
            "{#- schema\nname = \"X\"\n[settings]\nbody = { type = \"richtext\" }\n-#}\n",
        )
        .unwrap();
        let none = BTreeSet::new();
        let ok = resolve_settings(&instance(serde_json::json!({})), &schema, &none).unwrap();
        assert!(ok["body"].is_null());
        let doc = serde_json::json!({"type": "doc", "content": []});
        assert!(
            resolve_settings(&instance(serde_json::json!({"body": doc})), &schema, &none).is_ok()
        );
        assert!(
            resolve_settings(
                &instance(serde_json::json!({"body": "<p>x</p>"})),
                &schema,
                &none
            )
            .is_err()
        );
        assert!(schema.for_pages());
    }

    #[test]
    fn front_matter_splits() {
        let (schema, body) = split_front_matter(SRC).unwrap();
        assert_eq!(schema.name, "List");
        assert_eq!(schema.region, Region::Main);
        assert_eq!(schema.cache, Cacheability::None);
        assert!(body.contains("<p>"));
        assert!(split_front_matter("<p>no schema</p>").is_err());
    }

    #[test]
    fn color_token_settings_must_name_a_token() {
        let (schema, _) = split_front_matter(
            "{#- schema\nname = \"X\"\n[settings]\nbg = { type = \"color-token\", default = \"surface\" }\n-#}\n",
        )
        .unwrap();
        let colors: BTreeSet<String> = ["surface".to_string(), "accent".to_string()].into();
        let ok = resolve_settings(&instance(serde_json::json!({})), &schema, &colors).unwrap();
        assert_eq!(ok["bg"], "surface");
        let err = resolve_settings(
            &instance(serde_json::json!({"bg": "nope"})),
            &schema,
            &colors,
        )
        .unwrap_err();
        assert!(err.contains("unknown token reference \"nope\""), "{err}");
        // The default is checked too.
        assert!(
            resolve_settings(&instance(serde_json::json!({})), &schema, &BTreeSet::new()).is_err()
        );
    }

    #[test]
    fn settings_default_and_validate() {
        let (schema, _) = split_front_matter(SRC).unwrap();
        let ok = resolve_settings(
            &instance(serde_json::json!({"count": 5})),
            &schema,
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(ok["count"], 5);
        assert_eq!(ok["heading"], "Hi");
        for bad in [
            serde_json::json!({"count": 9}),
            serde_json::json!({"count": "x"}),
            serde_json::json!({"heading": "too long"}),
            serde_json::json!({"style": "c"}),
            serde_json::json!({"nope": 1}),
        ] {
            assert!(
                resolve_settings(&instance(bad.clone()), &schema, &BTreeSet::new()).is_err(),
                "{bad}"
            );
        }
    }
}
