//! S4a spike (E00-11): minijinja sections with TOML schema front-matter, JSON
//! templates as ordered section lists, and declared queries prefetched once per page.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use minijinja::value::Serde;
use minijinja::{AutoEscape, Environment, ErrorKind, UndefinedBehavior, Value};
use serde::Deserialize;
use serde_json::{Map, Value as Json};

/// Fuel per section render. Sized so the 5-section home page uses well under 10%.
pub const SECTION_FUEL: u64 = 50_000;
pub const RECURSION_LIMIT: usize = 64;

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

#[derive(Deserialize, Debug, Clone)]
pub struct QueryDecl {
    pub name: String,
    #[serde(default)]
    pub args: BTreeMap<String, toml::Value>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct SettingDef {
    #[serde(rename = "type")]
    pub kind: String,
    pub default: Option<toml::Value>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub options: Option<Vec<String>>,
}

#[derive(Deserialize, Debug, Clone, Default)]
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
    pub queries: BTreeMap<String, QueryDecl>,
    #[serde(default)]
    pub settings: BTreeMap<String, SettingDef>,
    #[serde(default)]
    pub blocks: BlocksDef,
    #[serde(default)]
    pub slots: BTreeMap<String, toml::Value>,
    #[serde(default)]
    pub presets: Vec<toml::Value>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct JsonTemplate {
    pub layout: Option<String>,
    pub sections: Vec<SectionInstance>,
}

#[derive(Deserialize, Debug, Clone)]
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
pub struct BlockInstance {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub settings: Map<String, Json>,
}

/// A declared query with its arguments resolved. Equal queries are executed once.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ResolvedQuery {
    pub name: String,
    /// Canonical JSON of the args (BTreeMap order), used as the dedupe key.
    pub args: String,
}

/// Core's query layer. One call per page with every distinct declared query.
pub trait QueryExecutor {
    fn execute_batch(&self, queries: &[ResolvedQuery]) -> Vec<Json>;
}

#[derive(Debug, PartialEq)]
pub enum RenderError {
    UnknownSection {
        section: String,
        kind: String,
    },
    InvalidSetting {
        section: String,
        key: String,
        reason: String,
    },
    OutOfFuel {
        section: String,
    },
    Undefined {
        section: String,
        detail: String,
    },
    Template {
        section: String,
        detail: String,
    },
}

#[derive(Debug)]
pub struct RenderedSection {
    pub id: String,
    pub cache: Cacheability,
    pub html: String,
}

pub struct Theme {
    env: Environment<'static>,
    schemas: HashMap<String, SectionSchema>,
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

fn richtext_filter(v: Value) -> Result<Value, minijinja::Error> {
    let json = serde_json::to_value(&v)
        .map_err(|e| minijinja::Error::new(ErrorKind::InvalidOperation, e.to_string()))?;
    let node: cms_richtext::Node = serde_json::from_value(json).map_err(|e| {
        minijinja::Error::new(
            ErrorKind::InvalidOperation,
            format!("invalid richtext: {e}"),
        )
    })?;
    Ok(Value::from_safe_string(cms_richtext::render(&node)))
}

/// Validates the scheme and attribute-escapes, returning a safe string so the
/// HTML auto-escaper does not turn `/` into `&#x2f;`.
fn url_filter(v: String) -> Value {
    let allowed = v.starts_with('/')
        || v.starts_with('#')
        || v.starts_with("https://")
        || v.starts_with("http://")
        || v.starts_with("mailto:");
    let v = if allowed { v } else { String::from("#") };
    Value::from_safe_string(
        v.replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
            .replace('>', "&gt;"),
    )
}

impl Theme {
    pub fn new() -> Self {
        let mut env = Environment::new();
        env.set_fuel(Some(SECTION_FUEL));
        env.set_recursion_limit(RECURSION_LIMIT);
        env.set_undefined_behavior(UndefinedBehavior::Strict);
        env.set_auto_escape_callback(|_| AutoEscape::Html);
        env.add_filter("richtext", richtext_filter);
        env.add_filter("url", url_filter);
        Self {
            env,
            schemas: HashMap::new(),
        }
    }

    pub fn add_section(&mut self, kind: &str, src: &str) -> Result<(), String> {
        let (schema, body) = split_front_matter(src)?;
        self.env
            .add_template_owned(kind.to_string(), body.to_string())
            .map_err(|e| e.to_string())?;
        self.schemas.insert(kind.to_string(), schema);
        Ok(())
    }

    pub fn load_dir(dir: &Path) -> Result<Self, String> {
        let mut theme = Self::new();
        for entry in std::fs::read_dir(dir.join("sections")).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().is_some_and(|x| x == "jinja") {
                let kind = path.file_stem().unwrap().to_string_lossy().to_string();
                let src = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
                theme
                    .add_section(&kind, &src)
                    .map_err(|e| format!("{kind}: {e}"))?;
            }
        }
        Ok(theme)
    }

    /// Overrides the per-render fuel budget (bench and tests).
    pub fn set_fuel(&mut self, fuel: Option<u64>) {
        self.env.set_fuel(fuel);
    }

    pub fn schema(&self, kind: &str) -> Option<&SectionSchema> {
        self.schemas.get(kind)
    }

    /// Applies defaults and validates settings against the schema. Unknown keys fail.
    fn resolve_settings(
        &self,
        s: &SectionInstance,
        schema: &SectionSchema,
    ) -> Result<Map<String, Json>, RenderError> {
        let bad = |key: &str, reason: String| RenderError::InvalidSetting {
            section: s.id.clone(),
            key: key.into(),
            reason,
        };
        if let Some(key) = s
            .settings
            .keys()
            .find(|k| !schema.settings.contains_key(*k))
        {
            return Err(bad(key, "unknown setting".into()));
        }
        let mut out = Map::new();
        for (key, def) in &schema.settings {
            let value = match s.settings.get(key) {
                Some(v) => v.clone(),
                None => def
                    .default
                    .as_ref()
                    .map(|d| serde_json::to_value(d).unwrap())
                    .unwrap_or(Json::Null),
            };
            match def.kind.as_str() {
                "range" | "int" => {
                    let n = value
                        .as_i64()
                        .ok_or_else(|| bad(key, "expected integer".into()))?;
                    if def.min.is_some_and(|m| n < m) || def.max.is_some_and(|m| n > m) {
                        return Err(bad(key, format!("{n} out of range")));
                    }
                }
                "select" => {
                    let v = value.as_str().unwrap_or_default();
                    if !def
                        .options
                        .as_ref()
                        .is_some_and(|o| o.iter().any(|x| x == v))
                    {
                        return Err(bad(key, format!("{v:?} not an option")));
                    }
                }
                "text" => {
                    let v = value
                        .as_str()
                        .ok_or_else(|| bad(key, "expected text".into()))?;
                    if def.max.is_some_and(|m| v.chars().count() as i64 > m) {
                        return Err(bad(key, "too long".into()));
                    }
                }
                _ => {}
            }
            out.insert(key.clone(), value);
        }
        if let Some(max) = schema.blocks.max {
            if s.blocks.len() > max {
                return Err(bad(
                    "blocks",
                    format!("{} blocks, max {max}", s.blocks.len()),
                ));
            }
        }
        if let Some(b) = s
            .blocks
            .iter()
            .find(|b| !schema.blocks.allowed.contains(&b.kind))
        {
            return Err(bad("blocks", format!("block type {} not allowed", b.kind)));
        }
        Ok(out)
    }

    fn resolve_queries(
        s: &SectionInstance,
        schema: &SectionSchema,
        settings: &Map<String, Json>,
    ) -> Result<Vec<(String, ResolvedQuery)>, RenderError> {
        let mut out = Vec::new();
        for (alias, decl) in &schema.queries {
            let mut args = BTreeMap::new();
            for (k, v) in &decl.args {
                let resolved = match v
                    .as_table()
                    .and_then(|t| t.get("setting"))
                    .and_then(|s| s.as_str())
                {
                    Some(setting) => settings.get(setting).cloned().ok_or_else(|| {
                        RenderError::InvalidSetting {
                            section: s.id.clone(),
                            key: setting.into(),
                            reason: format!("query arg {k} references a missing setting"),
                        }
                    })?,
                    None => serde_json::to_value(v).unwrap(),
                };
                args.insert(k.clone(), resolved);
            }
            out.push((
                alias.clone(),
                ResolvedQuery {
                    name: decl.name.clone(),
                    args: serde_json::to_string(&args).unwrap(),
                },
            ));
        }
        Ok(out)
    }

    /// Renders a page: validate all sections, prefetch every distinct declared query in one
    /// batch, then render each section with its own fuel budget.
    pub fn render_page(
        &self,
        tpl: &JsonTemplate,
        exec: &dyn QueryExecutor,
    ) -> Result<Vec<RenderedSection>, RenderError> {
        let mut planned = Vec::with_capacity(tpl.sections.len());
        let mut distinct: Vec<ResolvedQuery> = Vec::new();
        for s in &tpl.sections {
            let schema = self
                .schemas
                .get(&s.kind)
                .ok_or_else(|| RenderError::UnknownSection {
                    section: s.id.clone(),
                    kind: s.kind.clone(),
                })?;
            let settings = self.resolve_settings(s, schema)?;
            let queries = Self::resolve_queries(s, schema, &settings)?;
            for (_, q) in &queries {
                if !distinct.contains(q) {
                    distinct.push(q.clone());
                }
            }
            planned.push((s, schema, settings, queries));
        }
        let results = if distinct.is_empty() {
            Vec::new()
        } else {
            exec.execute_batch(&distinct)
        };

        let mut out = Vec::with_capacity(planned.len());
        for (s, schema, settings, queries) in planned {
            let mut qctx = Map::new();
            for (alias, q) in queries {
                let idx = distinct.iter().position(|d| *d == q).unwrap();
                qctx.insert(alias, results[idx].clone());
            }
            let ctx = serde_json::json!({
                "section": { "id": s.id, "type": s.kind, "cms_id": s.id, "settings": settings, "blocks": s.blocks },
                "queries": qctx,
            });
            let tmpl = self
                .env
                .get_template(&s.kind)
                .map_err(|e| RenderError::Template {
                    section: s.id.clone(),
                    detail: e.to_string(),
                })?;
            let html = tmpl
                .render(Value::from(Serde(&ctx)))
                .map_err(|e| match e.kind() {
                    ErrorKind::OutOfFuel => RenderError::OutOfFuel {
                        section: s.id.clone(),
                    },
                    ErrorKind::UndefinedError => RenderError::Undefined {
                        section: s.id.clone(),
                        detail: e.to_string(),
                    },
                    _ => RenderError::Template {
                        section: s.id.clone(),
                        detail: format!("{e:#}"),
                    },
                })?;
            out.push(RenderedSection {
                id: s.id.clone(),
                cache: schema.cache,
                html,
            });
        }
        Ok(out)
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::new()
    }
}

/// Test/bench executor: canned results, counts batches and queries.
#[derive(Default)]
pub struct FakeExecutor {
    pub batches: std::cell::Cell<usize>,
    pub queries: std::cell::Cell<usize>,
}

impl QueryExecutor for FakeExecutor {
    fn execute_batch(&self, queries: &[ResolvedQuery]) -> Vec<Json> {
        self.batches.set(self.batches.get() + 1);
        self.queries.set(self.queries.get() + queries.len());
        queries
            .iter()
            .map(|q| {
                let args: Json = serde_json::from_str(&q.args).unwrap();
                let limit = args["limit"].as_u64().unwrap_or(3) as usize;
                let items: Vec<Json> = match q.name.as_str() {
                    "events.upcoming@1" => (1..=limit)
                        .map(|i| serde_json::json!({ "title": format!("Event {i} & friends"), "url": format!("/events/e-{i}"), "starts_at": format!("2026-11-0{i}T19:00:00Z"), "venue": if i % 2 == 0 { Json::Null } else { Json::from("Main hall") } }))
                        .collect(),
                    "content.latest@1" => (1..=limit)
                        .map(|i| serde_json::json!({ "title": format!("Article {i}"), "url": format!("/news/a-{i}"), "excerpt": "Short <b>excerpt</b>." }))
                        .collect(),
                    _ => Vec::new(),
                };
                serde_json::json!({ "items": items, "next_cursor": null })
            })
            .collect()
    }
}

pub fn concat(sections: &[RenderedSection]) -> String {
    sections
        .iter()
        .map(|s| s.html.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
