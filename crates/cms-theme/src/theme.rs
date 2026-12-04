//! Loading a theme directory and rendering its templates.
//!
//! ```text
//! themes/<id>/
//!   theme.toml            id, name, version, description, menus, [assets]
//!   tokens.json           design tokens → CSS variables (E06-06)
//!   assets/theme.css      base stylesheet, served after the variables as one
//!                         hashed file (`/_theme/theme.<hash>.css`)
//!   assets/islands/*.js   island scripts named in `[assets] islands` (E06-08)
//!   layouts/<name>.jinja  document shells; receive `regions`, `slots`, `seo`,
//!                         `site`, `stylesheet`, `csp_nonce`
//!   sections/<type>.jinja section templates with `{#- schema … -#}` front-matter
//!   blocks/<type>.jinja   blocks a section may contain (front-matter: settings)
//!   snippets/<name>.jinja partials: `{% include "snippet:<name>" %}`
//!   templates/<name>.json JSON templates: ordered section lists
//!   email/                optional email template overrides (E09b-02)
//! ```
//!
//! Everything is parsed, compiled and validated once at load, so a broken theme
//! fails `cms serve` at startup rather than on a request.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, bail};
use axum::body::Bytes;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use cms_core::public::{Asset, ThemeInfo};
use minijinja::value::Serde;
use minijinja::{AutoEscape, Environment, ErrorKind, UndefinedBehavior, Value};
use serde::Deserialize;
use serde_json::{Map, Value as Json};
use sha2::{Digest, Sha256, Sha384};

use crate::overrides::{self, OverridesFile};
use crate::queries::{self, ContextArgs, Plan};
use crate::section::{
    BlockInstance, JsonTemplate, Region, SectionInstance, SectionSchema, resolve_settings,
    resolve_values, split_front_matter,
};
use crate::tokens;

/// Fuel per section (and per layout) render: S4's budget, ample for real sections.
pub const SECTION_FUEL: u64 = 50_000;
pub const RECURSION_LIMIT: usize = 64;

/// Templates every theme must provide.
const REQUIRED: [&str; 5] = ["home", "archive", "404", "article", "page"];

/// Largest island script (E06-08): islands are small enhancements.
const MAX_ISLAND_BYTES: usize = 64 * 1024;

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ThemeMeta {
    /// `[a-z0-9-]+`; defaults to the directory name. Kept in the file so a
    /// theme loaded from a release (`releases/<sha>/theme/`) knows its id.
    pub id: Option<String>,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub license: Option<String>,
    /// Menu locations: id → label shown in the admin (E04-09), e.g.
    /// `[menus] primary = "Main navigation"`.
    #[serde(default)]
    pub menus: BTreeMap<String, String>,
    #[serde(default)]
    pub assets: AssetDecl,
}

/// `[assets]` in `theme.toml`: declarative assets (E06-07).
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct AssetDecl {
    /// Island scripts under `assets/`, e.g. `["islands/nav.js"]`: ES modules
    /// loaded at the end of `<body>` from a hashed, same-origin URL with an
    /// integrity hash. The only scripts a theme can put on a page.
    #[serde(default)]
    pub islands: Vec<String>,
}

/// A section instance with its settings resolved at load.
#[derive(Debug, Clone)]
pub struct PlannedSection {
    pub id: String,
    /// The section's `data-cms-id` ([`cms_id`]): what visual overrides and
    /// the editor's picker address.
    pub cms_id: String,
    pub kind: String,
    pub region: Region,
    pub settings: Map<String, Json>,
    pub blocks: Vec<BlockInstance>,
    /// `richtext` settings rendered to sanitised HTML: the template sees these
    /// in place of the documents.
    pub html: BTreeMap<String, String>,
    /// For a page's own section (E04-04): a hash of its settings and blocks,
    /// added to its fragment key so pages with different settings never share
    /// a fragment.
    pub content_key: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Template {
    pub layout: String,
    pub sections: Vec<PlannedSection>,
}

pub struct Theme {
    pub meta: ThemeMeta,
    /// The theme id (`meta.id`, else the directory name).
    pub id: String,
    dir: PathBuf,
    env: Environment<'static>,
    schemas: HashMap<String, SectionSchema>,
    templates: HashMap<String, Template>,
    /// Served under `/_theme/`: the stylesheet and the islands, by hashed name.
    assets: HashMap<String, Asset>,
    /// `/_theme/theme.<hash>.css`.
    stylesheet: String,
    /// The `<script type="module" …>` tags of the theme's islands.
    islands: String,
    /// Section types whose template reads `page` (or may, through an
    /// include): their fragments are cached per page (E15-05).
    page_dependent: HashMap<String, bool>,
    /// Section types whose template reads `csp_nonce` (or may): never
    /// fragment-cached.
    nonce_dependent: HashMap<String, bool>,
    /// Block schemas, by type.
    blocks: HashMap<String, SectionSchema>,
    /// Colour-token names (`color-token` settings name one).
    colors: BTreeSet<String>,
    /// `tokens.json` as loaded (the editor's tokens drawer).
    tokens: Json,
    /// Every token variable name (`space-4`, `color-accent`).
    token_names: BTreeSet<String>,
    /// `breakpoint` tokens, narrowest first (E16a-02).
    breakpoints: Vec<(String, String)>,
    /// `overrides.json` (empty when the theme has none).
    overrides: OverridesFile,
    /// The JSON templates as written, by name (the editor edits these).
    sources: BTreeMap<String, Json>,
}

/// Files a draft may replace when loading a theme ([`Theme::load_with`]):
/// declared data only, never template source (C7).
pub fn is_draft_file(rel: &str) -> bool {
    rel == "tokens.json"
        || rel == "overrides.json"
        || rel
            .strip_prefix("templates/")
            .and_then(|n| n.strip_suffix(".json"))
            .is_some_and(|n| {
                !n.is_empty()
                    && n.len() <= 64
                    && n.chars().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.')
                    })
                    && !n.starts_with('.')
            })
}

/// Where a page's section-list body goes in its template: in place of the
/// section with this id (else at the end of the `main` region).
pub const PAGE_BODY_SECTION: &str = "body";

/// Prefix of a page's own sections' ids in the rendered page, so they can't
/// collide with the template's (`page-intro`).
pub const PAGE_SECTION_PREFIX: &str = "page-";

/// The HTML of each layout region, in section order.
#[derive(Debug, Default)]
pub struct Regions {
    pub header: String,
    pub main: String,
    pub footer: String,
}

/// Slot contributions (E06-07) already rendered: the theme's islands plus the
/// modules' typed entries ([`cms_core::theme_slots`]).
#[derive(Debug, Default, Clone)]
pub struct Slots {
    pub head: String,
    pub body_end: String,
}

impl Theme {
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        Self::load_with(dir, &BTreeMap::new(), cms_core::public::ASSET_PREFIX)
    }

    /// Loads the theme at `dir` with some of its declared-data files replaced
    /// by `overlay` (path relative to the theme → contents; see
    /// [`is_draft_file`]), serving its assets under `asset_prefix`. The
    /// visual editor previews drafts this way (E16a-03) without writing them
    /// anywhere.
    pub fn load_with(
        dir: &Path,
        overlay: &BTreeMap<String, String>,
        asset_prefix: &str,
    ) -> anyhow::Result<Self> {
        if let Some(bad) = overlay.keys().find(|k| !is_draft_file(k)) {
            bail!(
                "{bad}: a draft can change tokens.json, overrides.json and templates/*.json only"
            );
        }
        let read = |rel: &str| -> anyhow::Result<String> {
            if let Some(text) = overlay.get(rel) {
                return Ok(text.clone());
            }
            let path = dir.join(rel);
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))
        };
        let meta: ThemeMeta = toml::from_str(&read("theme.toml")?).context("theme.toml")?;
        let id = match &meta.id {
            Some(id) => id.clone(),
            None => dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("theme")
                .to_string(),
        };
        if !is_theme_id(&id) {
            bail!("theme.toml: id {id:?} must match [a-z0-9-]+");
        }
        let tokens: Json = serde_json::from_str(&read("tokens.json")?).context("tokens.json")?;
        let token_names =
            tokens::variable_names(&tokens).map_err(|e| anyhow!("tokens.json: {e}"))?;
        let colors = tokens::color_names(&tokens);
        let mut css = tokens::to_css(&tokens).map_err(|e| anyhow!("tokens.json: {e}"))?;
        css.push_str(&tokens::utilities(&colors));
        // Themes with `tree` settings (converted ones, E16b-03) get the
        // spacing and size classes the tree snippet uses.
        if uses_trees(dir, overlay) {
            css.push_str(&crate::tree::utilities(&token_names));
        }
        css.push_str(&crate::media::focal_css());
        if dir.join("assets/theme.css").exists() {
            let base = read("assets/theme.css")?;
            if base.to_ascii_lowercase().contains("</style") {
                bail!("assets/theme.css must not contain `</style`");
            }
            css.push_str(&base);
        }
        tokens::check_var_refs(&css, &token_names).map_err(|e| anyhow!("assets/theme.css: {e}"))?;
        let breakpoints = overrides::breakpoints(&tokens).map_err(|e| anyhow!("{e}"))?;
        let overrides =
            if overlay.contains_key("overrides.json") || dir.join("overrides.json").exists() {
                overrides::parse(&read("overrides.json")?)
                    .map_err(|e| anyhow!("overrides.json: {e}"))?
            } else {
                OverridesFile::default()
            };
        css.push_str(
            &overrides::compile(&overrides, &token_names, &breakpoints)
                .map_err(|e| anyhow!("overrides.json: {e}"))?,
        );
        // Email templates (E09b-02): an override that uses an undefined
        // variable fails here, at release build, rather than when sending.
        let problems = cms_core::email::templates::check_theme(dir);
        if !problems.is_empty() {
            bail!("email templates: {}", problems.join("; "));
        }

        let mut assets = HashMap::new();
        // Theme fonts (E16b-05): `url("font:assets/fonts/x.woff2")` in the CSS
        // becomes the font's hashed, same-origin URL.
        let css = link_fonts(dir, &css, asset_prefix, &mut assets)
            .map_err(|e| anyhow!("assets/theme.css: {e}"))?;
        let css_name = format!("theme.{}.css", short_hash(css.as_bytes()));
        let stylesheet = format!("{asset_prefix}{css_name}");
        assets.insert(
            css_name,
            Asset {
                content_type: "text/css; charset=utf-8",
                bytes: Bytes::from(css),
            },
        );
        let mut islands = String::new();
        for rel in &meta.assets.islands {
            let (name, asset, integrity) =
                load_island(dir, rel).map_err(|e| anyhow!("[assets] islands {rel:?}: {e}"))?;
            islands.push_str(&format!(
                "<script type=\"module\" src=\"{asset_prefix}{name}\" integrity=\"{integrity}\"></script>\n",
            ));
            assets.insert(name, asset);
        }

        let mut env = new_env();
        let mut schemas = HashMap::new();
        let mut page_dependent = HashMap::new();
        let mut nonce_dependent = HashMap::new();
        for (name, src) in files(&dir.join("sections"), "jinja")? {
            let (schema, body) = split_front_matter(&src).map_err(|e| anyhow!("{name}: {e}"))?;
            env.add_template_owned(format!("section:{name}"), body.to_string())
                .with_context(|| format!("sections/{name}.jinja"))?;
            let reads_page = crate::fragments::reads_page(&env, &format!("section:{name}"), body);
            page_dependent.insert(name.clone(), reads_page);
            let reads_nonce = crate::fragments::reads_nonce(&env, &format!("section:{name}"), body);
            nonce_dependent.insert(name.clone(), reads_nonce);
            schemas.insert(name, schema);
        }
        let mut blocks = HashMap::new();
        for (name, src) in optional_files(&dir.join("blocks"), "jinja")? {
            let (schema, body) =
                split_front_matter(&src).map_err(|e| anyhow!("blocks/{name}.jinja: {e}"))?;
            if !schema.queries.is_empty() || !schema.blocks.allowed.is_empty() {
                bail!(
                    "blocks/{name}.jinja: blocks declare settings only (no queries or nested blocks)"
                );
            }
            env.add_template_owned(format!("block:{name}"), body.to_string())
                .with_context(|| format!("blocks/{name}.jinja"))?;
            blocks.insert(name, schema);
        }
        for (name, src) in optional_files(&dir.join("snippets"), "jinja")? {
            env.add_template_owned(format!("snippet:{name}"), src)
                .with_context(|| format!("snippets/{name}.jinja"))?;
        }
        for (name, schema) in &schemas {
            if let Some(b) = schema
                .blocks
                .allowed
                .iter()
                .find(|b| !blocks.contains_key(*b))
            {
                bail!(
                    "sections/{name}.jinja: allows block {b:?}, but there is no blocks/{b}.jinja"
                );
            }
        }
        let mut layouts = Vec::new();
        for (name, src) in files(&dir.join("layouts"), "jinja")? {
            // Slots are how modules reach the page (E06-07): a layout that
            // drops them would silently lose their contributions.
            for needed in ["slots.head", "slots.body_end", "stylesheet"] {
                if !src.contains(needed) {
                    bail!("layouts/{name}.jinja must render {{{{ {needed} }}}}");
                }
            }
            env.add_template_owned(format!("layout:{name}"), src)
                .with_context(|| format!("layouts/{name}.jinja"))?;
            layouts.push(name);
        }

        let ctx = PlanContext {
            schemas: &schemas,
            blocks: &blocks,
            layouts: &layouts,
            colors: &colors,
        };
        let mut templates = HashMap::new();
        let mut sources = BTreeMap::new();
        let mut template_files: BTreeMap<String, String> =
            files(&dir.join("templates"), "json")?.into_iter().collect();
        for (rel, text) in overlay {
            if let Some(name) = rel
                .strip_prefix("templates/")
                .and_then(|n| n.strip_suffix(".json"))
            {
                template_files.insert(name.to_string(), text.clone());
            }
        }
        for (name, src) in template_files {
            let value: Json =
                serde_json::from_str(&src).with_context(|| format!("templates/{name}.json"))?;
            let raw: JsonTemplate = serde_json::from_value(value.clone())
                .with_context(|| format!("templates/{name}.json"))?;
            let tpl = plan(&name, &raw, &ctx).map_err(|e| anyhow!("templates/{name}.json: {e}"))?;
            templates.insert(name.clone(), tpl);
            sources.insert(name, value);
        }
        for name in REQUIRED {
            if !templates.contains_key(name) {
                bail!("missing templates/{name}.json");
            }
        }
        Ok(Self {
            meta,
            id,
            dir: dir.to_path_buf(),
            env,
            schemas,
            templates,
            assets,
            stylesheet,
            islands,
            page_dependent,
            nonce_dependent,
            blocks,
            colors,
            tokens,
            token_names,
            breakpoints,
            overrides,
            sources,
        })
    }

    /// `tokens.json` as loaded.
    pub fn tokens(&self) -> &Json {
        &self.tokens
    }

    /// Every token variable name (`space-4`, `color-accent`).
    pub fn token_names(&self) -> &BTreeSet<String> {
        &self.token_names
    }

    /// The `breakpoint` tokens, narrowest first.
    pub fn breakpoints(&self) -> &[(String, String)] {
        &self.breakpoints
    }

    /// `overrides.json` (empty when the theme has none).
    pub fn overrides(&self) -> &OverridesFile {
        &self.overrides
    }

    /// The JSON templates as written, by name.
    pub fn template_sources(&self) -> &BTreeMap<String, Json> {
        &self.sources
    }

    /// Every `data-cms-id` the theme's templates render (sections and their
    /// blocks; page sections aren't the theme's).
    pub fn cms_ids(&self) -> BTreeSet<String> {
        self.templates
            .values()
            .flat_map(|t| &t.sections)
            .flat_map(|s| {
                std::iter::once(s.cms_id.clone()).chain(s.blocks.iter().map(|b| b.cms_id.clone()))
            })
            .collect()
    }

    /// Overrides whose id no template renders (kept, flagged in the editor).
    pub fn orphaned_overrides(&self) -> Vec<String> {
        overrides::orphans(&self.overrides, &self.cms_ids())
    }

    /// The theme directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every section and block type with its settings, for the visual
    /// editor: `{sections: [{type, name, description, region, pages,
    /// settings, blocks: {allowed, max}}], blocks: [{type, name, settings}]}`.
    pub fn editor_types(&self) -> Json {
        let settings = |schema: &SectionSchema| -> Vec<Json> {
            schema
                .settings
                .iter()
                .map(|(key, def)| {
                    serde_json::json!({
                        "key": key,
                        "type": def.kind,
                        "label": def.label.clone().unwrap_or_else(|| key.replace('_', " ")),
                        "default": def.default,
                        "min": def.min,
                        "max": def.max,
                        "options": def.options,
                    })
                })
                .collect()
        };
        let mut sections: Vec<Json> = self
            .schemas
            .iter()
            .map(|(kind, schema)| {
                serde_json::json!({
                    "type": kind,
                    "name": schema.name,
                    "description": schema.description,
                    "region": schema.region,
                    "pages": schema.for_pages(),
                    "settings": settings(schema),
                    "blocks": { "allowed": schema.blocks.allowed, "max": schema.blocks.max },
                })
            })
            .collect();
        sections.sort_by(|a, b| a["type"].as_str().cmp(&b["type"].as_str()));
        let mut blocks: Vec<Json> = self
            .blocks
            .iter()
            .map(|(kind, schema)| {
                serde_json::json!({
                    "type": kind,
                    "name": schema.name,
                    "description": schema.description,
                    "settings": settings(schema),
                })
            })
            .collect();
        blocks.sort_by(|a, b| a["type"].as_str().cmp(&b["type"].as_str()));
        serde_json::json!({ "sections": sections, "blocks": blocks })
    }

    /// The theme's identity for the admin and email (E06-10).
    pub fn info(&self) -> ThemeInfo {
        ThemeInfo {
            id: self.id.clone(),
            name: self.meta.name.clone(),
            version: self.meta.version.clone(),
            description: self.meta.description.clone(),
            dir: Some(self.dir.clone()),
        }
    }

    /// A file served under `/_theme/`.
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.get(name)
    }

    /// `/_theme/theme.<hash>.css`: changes whenever a token or the CSS does.
    pub fn stylesheet(&self) -> &str {
        &self.stylesheet
    }

    /// The theme's island `<script>` tags (they go in the `body_end` slot).
    pub fn islands(&self) -> &str {
        &self.islands
    }

    pub fn template(&self, name: &str) -> Option<&Template> {
        self.templates.get(name)
    }

    pub fn schema(&self, kind: &str) -> Option<&SectionSchema> {
        self.schemas.get(kind)
    }

    /// Whether sections of `kind` read the per-request `page` value (unknown
    /// kinds: assume they do).
    pub fn reads_page(&self, kind: &str) -> bool {
        self.page_dependent.get(kind).copied().unwrap_or(true)
    }

    /// Whether sections of `kind` read the per-request CSP nonce (unknown
    /// kinds: assume they do). Such sections are never fragment-cached.
    pub fn reads_nonce(&self, kind: &str) -> bool {
        self.nonce_dependent.get(kind).copied().unwrap_or(true)
    }

    /// Overrides the per-render fuel budget (tests).
    pub fn set_fuel(&mut self, fuel: Option<u64>) {
        self.env.set_fuel(fuel);
    }

    /// Template choices for items of a type: `"default"`, then `<base>.<variant>`
    /// templates, where `<base>` is the type id's last segment (`core.page` → `page`).
    pub fn variants(&self, type_id: &str) -> Vec<String> {
        let base = base_name(type_id);
        let prefix = format!("{base}.");
        let mut names: Vec<String> = self
            .templates
            .keys()
            .filter_map(|k| k.strip_prefix(&prefix).map(str::to_string))
            .collect();
        names.sort();
        names.insert(0, "default".into());
        names
    }

    /// The template for an item of `type_id` that chose `variant`, falling back to
    /// the type's base template, then `page`.
    pub fn template_name_for(&self, type_id: &str, variant: Option<&str>) -> String {
        let base = base_name(type_id);
        if let Some(v) = variant.filter(|v| !v.is_empty() && *v != "default") {
            let name = format!("{base}.{v}");
            if self.templates.contains_key(&name) {
                return name;
            }
        }
        if self.templates.contains_key(base) {
            base.to_string()
        } else {
            "page".to_string()
        }
    }

    /// Validates one of a page's own sections (E04-04) against this theme:
    /// a type pages may use, settings and blocks that fit its schema. Returns
    /// the planned section (no rich-text HTML yet) under its page id.
    fn plan_page_section(
        &self,
        raw: &SectionInstance,
        owner: &str,
    ) -> Result<PlannedSection, String> {
        let schema = self
            .schemas
            .get(&raw.kind)
            .ok_or_else(|| format!("this theme has no {:?} section", raw.kind))?;
        if !schema.for_pages() {
            return Err(format!("{} sections can't be used on a page", schema.name));
        }
        let settings = resolve_settings(raw, schema, &self.colors)
            .map_err(|e| format!("{}: {e}", schema.name))?;
        for (alias, decl) in &schema.queries {
            queries::validate(decl, &settings)
                .map_err(|e| format!("{}: query {alias:?}: {e}", schema.name))?;
        }
        let cms_id = format!("page:{owner}/{}", raw.id);
        let mut blocks = Vec::with_capacity(raw.blocks.len());
        for b in &raw.blocks {
            let def = self
                .blocks
                .get(&b.kind)
                .ok_or_else(|| format!("{}: unknown block type {:?}", schema.name, b.kind))?;
            let settings = resolve_values(
                &format!("{} block {:?}", schema.name, b.id),
                &b.settings,
                &def.settings,
                &self.colors,
            )?;
            blocks.push(BlockInstance {
                id: b.id.clone(),
                kind: b.kind.clone(),
                settings,
                cms_id: format!("{cms_id}/{}", b.id),
            });
        }
        let content_key = {
            let mut h = Sha256::new();
            h.update(serde_json::to_vec(&(&raw.kind, &settings, &blocks)).unwrap_or_default());
            hex16(&h.finalize())
        };
        Ok(PlannedSection {
            id: format!("{PAGE_SECTION_PREFIX}{}", raw.id),
            cms_id,
            kind: raw.kind.clone(),
            region: Region::Main,
            settings,
            blocks,
            html: BTreeMap::new(),
            content_key: Some(content_key),
        })
    }

    /// Checks a page's section-list body (E04-04) against this theme: every
    /// section must plan. The first problem is the error.
    pub fn validate_page_sections(&self, sections: &Json) -> Result<(), String> {
        let raw: Vec<SectionInstance> = match sections {
            Json::Null => return Ok(()),
            v => serde_json::from_value(v.clone()).map_err(|e| e.to_string())?,
        };
        for (i, s) in raw.iter().enumerate() {
            self.plan_page_section(s, "-")
                .map_err(|e| format!("Section {}: {e}", i + 1))?;
        }
        Ok(())
    }

    /// `tpl` with a page's own sections in place of its `body` section (or
    /// at the end of `main` when it has none). A section that no longer fits
    /// the theme (after a theme switch) is left out and logged, so the page
    /// still renders. `owner` is the page's id (its sections' `cms_id`s are
    /// `page:<owner>/<id>`). `richtext(section_id, key, doc)` renders
    /// rich-text settings (cached by the caller).
    pub fn page_template(
        &self,
        tpl: &Template,
        sections: &Json,
        owner: &str,
        richtext: impl Fn(&str, &str, &Json) -> String,
    ) -> Template {
        let raw: Vec<SectionInstance> = match serde_json::from_value(sections.clone()) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "a page's sections don't parse; rendering the template");
                return tpl.clone();
            }
        };
        let mut own = Vec::with_capacity(raw.len());
        for s in &raw {
            match self.plan_page_section(s, owner) {
                Ok(mut planned) => {
                    if let Some(schema) = self.schemas.get(&planned.kind) {
                        planned.html = richtext_settings(schema, &planned.settings, |key, doc| {
                            richtext(&s.id, key, doc)
                        });
                    }
                    own.push(planned);
                }
                Err(e) => {
                    tracing::warn!(section = %s.id, kind = %s.kind, error = %e, "page section skipped")
                }
            }
        }
        let mut sections = Vec::with_capacity(tpl.sections.len() + own.len());
        let mut placed = false;
        for s in &tpl.sections {
            if !placed && s.id == PAGE_BODY_SECTION {
                sections.append(&mut own);
                placed = true;
            } else {
                sections.push(s.clone());
            }
        }
        if !placed {
            let at = sections
                .iter()
                .rposition(|s| s.region == Region::Main)
                .map_or(sections.len(), |i| i + 1);
            sections.splice(at..at, own);
        }
        Template {
            layout: tpl.layout.clone(),
            sections,
        }
    }

    /// The section types a page may use, for the admin's section editor.
    pub fn page_section_types(&self) -> Json {
        let mut items: Vec<Json> = self
            .schemas
            .iter()
            .filter(|(_, schema)| schema.for_pages())
            .map(|(kind, schema)| {
                let settings: Vec<Json> = schema
                    .settings
                    .iter()
                    .map(|(key, def)| {
                        serde_json::json!({
                            "key": key,
                            "type": def.kind,
                            "label": def.label.clone().unwrap_or_else(|| key.replace('_', " ")),
                            "default": def.default,
                            "min": def.min,
                            "max": def.max,
                            "options": def.options,
                        })
                    })
                    .collect();
                serde_json::json!({
                    "type": kind,
                    "name": schema.name,
                    "description": schema.description,
                    "settings": settings,
                })
            })
            .collect();
        items.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        serde_json::json!({ "items": items, "colors": self.colors })
    }

    /// Plans the declared queries of every section in `tpl` for this request.
    pub fn plan_queries(&self, tpl: &Template, ctx: &ContextArgs) -> Result<Plan, String> {
        let mut plan = Plan::default();
        for s in &tpl.sections {
            let schema = self
                .schemas
                .get(&s.kind)
                .ok_or_else(|| format!("unknown section {}", s.kind))?;
            let mut resolved = Vec::new();
            for (alias, decl) in &schema.queries {
                resolved.push((alias.clone(), queries::resolve(decl, &s.settings, ctx)?));
            }
            plan.add_section(resolved);
        }
        Ok(plan)
    }

    /// Renders each section with its own fuel budget. A failing section is
    /// replaced by an HTML comment and logged; the page still renders.
    pub fn render_sections(
        &self,
        tpl: &Template,
        plan: &Plan,
        results: &[Json],
        page: &Value,
        site: &Value,
        csp_nonce: &str,
    ) -> Regions {
        let mut regions = Regions::default();
        for (s, aliases) in tpl.sections.iter().zip(&plan.per_section) {
            let html =
                self.render_section(s, aliases, results, page, site, &Value::from(()), csp_nonce);
            let target = match s.region {
                Region::Header => &mut regions.header,
                Region::Main => &mut regions.main,
                Region::Footer => &mut regions.footer,
            };
            target.push_str(&html);
            target.push('\n');
        }
        regions
    }

    /// Renders one section. `viewer` is what the section may know about the
    /// visitor (see [`crate::fragments::viewer_value`]). A failing section is
    /// an HTML comment, logged.
    #[allow(clippy::too_many_arguments)]
    pub fn render_section(
        &self,
        s: &PlannedSection,
        aliases: &BTreeMap<String, usize>,
        results: &[Json],
        page: &Value,
        site: &Value,
        viewer: &Value,
        csp_nonce: &str,
    ) -> String {
        let queries: BTreeMap<String, Value> = aliases
            .iter()
            .map(|(alias, idx)| {
                let v = results.get(*idx).cloned().unwrap_or(Json::Null);
                (alias.clone(), Value::from(Serde(v)))
            })
            .collect();
        // Rich-text settings reach the template as safe HTML strings, and
        // so does the sanitised text of tree settings.
        let schema = self.schemas.get(&s.kind);
        let is_tree = |k: &str| {
            schema
                .and_then(|sc| sc.settings.get(k))
                .is_some_and(|d| d.kind == "tree")
        };
        let settings: BTreeMap<String, Value> = s
            .settings
            .iter()
            .map(|(k, v)| match s.html.get(k) {
                Some(html) => (k.clone(), Value::from_safe_string(html.clone())),
                None if is_tree(k) => (k.clone(), tree_value(v)),
                None => (k.clone(), Value::from(Serde(v.clone()))),
            })
            .collect();
        let blocks: Vec<BTreeMap<&str, Value>> = s
            .blocks
            .iter()
            .map(|b| {
                BTreeMap::from([
                    ("id", Value::from(b.id.clone())),
                    ("type", Value::from(b.kind.clone())),
                    ("cms_id", id_value(&b.cms_id)),
                    ("settings", Value::from(Serde(&b.settings))),
                ])
            })
            .collect();
        let section = Value::from(BTreeMap::from([
            ("id", Value::from(s.id.clone())),
            ("type", Value::from(s.kind.clone())),
            ("cms_id", id_value(&s.cms_id)),
            ("settings", Value::from(settings)),
            ("blocks", Value::from(blocks)),
        ]));
        let ctx = minijinja::context! {
            section => section,
            queries => Value::from(queries),
            page => page.clone(),
            site => site.clone(),
            viewer => viewer.clone(),
            csp_nonce => csp_nonce,
        };
        match self
            .env
            .get_template(&format!("section:{}", s.kind))
            .and_then(|t| t.render(ctx))
        {
            Ok(html) => html,
            Err(e) => {
                let reason = match e.kind() {
                    ErrorKind::OutOfFuel => "out of fuel",
                    ErrorKind::UndefinedError => "undefined value",
                    _ => "template error",
                };
                tracing::warn!(section = %s.id, kind = %s.kind, error = %error_chain(&e), "section failed to render");
                // The id comes from the theme's own JSON template, not from content.
                format!("<!-- section {} failed: {reason} -->", comment_safe(&s.id))
            }
        }
    }

    /// Renders the document shell around the regions.
    #[allow(clippy::too_many_arguments)]
    pub fn render_layout(
        &self,
        layout: &str,
        regions: Regions,
        slots: &Slots,
        page: &Value,
        site: &Value,
        seo: &Value,
        csp_nonce: &str,
    ) -> Result<String, minijinja::Error> {
        let ctx = minijinja::context! {
            regions => minijinja::context! {
                header => Value::from_safe_string(regions.header),
                main => Value::from_safe_string(regions.main),
                footer => Value::from_safe_string(regions.footer),
            },
            slots => minijinja::context! {
                head => Value::from_safe_string(slots.head.clone()),
                body_end => Value::from_safe_string(slots.body_end.clone()),
            },
            // Built by the theme loader from a hex hash: nothing to escape.
            stylesheet => Value::from_safe_string(self.stylesheet.clone()),
            page => page.clone(),
            site => site.clone(),
            seo => seo.clone(),
            csp_nonce => csp_nonce,
        };
        self.env
            .get_template(&format!("layout:{layout}"))?
            .render(ctx)
    }
}

/// A `cms_id` for a template. Ids are built from section and block ids
/// (`[a-z0-9-]`), template names and page uuids, so they are passed as safe
/// strings (auto-escape would write `/` as `&#x2f;`); anything else is
/// escaped as usual.
fn id_value(id: &str) -> Value {
    if id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
    {
        Value::from_safe_string(id.to_string())
    } else {
        Value::from(id.to_string())
    }
}

/// Whether any section or block of the theme at `dir` declares a `tree`
/// setting (templates in `overlay` can't declare settings).
fn uses_trees(dir: &Path, _overlay: &BTreeMap<String, String>) -> bool {
    ["sections", "blocks"].iter().any(|kind| {
        optional_files(&dir.join(kind), "jinja")
            .unwrap_or_default()
            .iter()
            .any(|(_, src)| {
                split_front_matter(src)
                    .is_ok_and(|(schema, _)| schema.settings.values().any(|d| d.kind == "tree"))
            })
    })
}

/// A tree setting for a template: its sanitised text (`html`, `cite`,
/// `items`) as safe strings, everything else as plain values.
fn tree_value(v: &Json) -> Value {
    match v {
        Json::Array(items) => Value::from(items.iter().map(tree_value).collect::<Vec<_>>()),
        Json::Object(map) => {
            let out: BTreeMap<String, Value> = map
                .iter()
                .map(|(k, v)| {
                    let value = match (k.as_str(), v) {
                        ("html" | "cite", Json::String(s)) => Value::from_safe_string(s.clone()),
                        ("items", Json::Array(list)) => Value::from(
                            list.iter()
                                .map(|i| {
                                    Value::from_safe_string(
                                        i.as_str().unwrap_or_default().to_string(),
                                    )
                                })
                                .collect::<Vec<_>>(),
                        ),
                        _ => tree_value(v),
                    };
                    (k.clone(), value)
                })
                .collect();
            Value::from(out)
        }
        other => Value::from(Serde(other.clone())),
    }
}

/// A template error with its causes (an include's error is the cause of
/// the include's).
fn error_chain(e: &minijinja::Error) -> String {
    let mut out = format!("{e:#}");
    if let Some(detail) = e.detail() {
        out.push_str(&format!(" ({detail})"));
    }
    let mut source = std::error::Error::source(e);
    while let Some(cause) = source {
        match cause.downcast_ref::<minijinja::Error>() {
            Some(inner) => {
                out.push_str(&format!(": {inner}"));
                if let Some(detail) = inner.detail() {
                    out.push_str(&format!(" ({detail})"));
                }
            }
            None => out.push_str(&format!(": {cause}")),
        }
        source = cause.source();
    }
    out
}

/// `core.page` → `page`.
fn base_name(type_id: &str) -> &str {
    type_id.rsplit('.').next().unwrap_or(type_id)
}

fn comment_safe(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

struct PlanContext<'a> {
    schemas: &'a HashMap<String, SectionSchema>,
    blocks: &'a HashMap<String, SectionSchema>,
    layouts: &'a [String],
    colors: &'a BTreeSet<String>,
}

/// The `data-cms-id` of section `id` in template `template`: header and
/// footer sections are parts, shared by every template that has them
/// (`part/<id>`); the rest are the template's own (`<template>/<id>`).
pub fn cms_id(template: &str, region: Region, id: &str) -> String {
    match region {
        Region::Header | Region::Footer => format!("part/{id}"),
        Region::Main => format!("{template}/{id}"),
    }
}

/// Validates a JSON template against the section and block schemas and
/// resolves settings.
fn plan(name: &str, raw: &JsonTemplate, ctx: &PlanContext) -> Result<Template, String> {
    if !ctx.layouts.contains(&raw.layout) {
        return Err(format!("unknown layout {:?}", raw.layout));
    }
    let mut seen = Vec::new();
    let mut sections = Vec::with_capacity(raw.sections.len());
    for s in &raw.sections {
        if seen.contains(&s.id) {
            return Err(format!("duplicate section id {:?}", s.id));
        }
        seen.push(s.id.clone());
        let schema = ctx
            .schemas
            .get(&s.kind)
            .ok_or_else(|| format!("section {:?}: unknown section type {:?}", s.id, s.kind))?;
        let settings = resolve_settings(s, schema, ctx.colors)?;
        for (alias, decl) in &schema.queries {
            queries::validate(decl, &settings)
                .map_err(|e| format!("section {:?}: query {alias:?}: {e}", s.id))?;
        }
        let section_id = cms_id(name, schema.region, &s.id);
        let mut blocks = Vec::with_capacity(s.blocks.len());
        for b in &s.blocks {
            // `resolve_settings` already checked the type is allowed, and load
            // checked every allowed type has a file.
            let def = ctx
                .blocks
                .get(&b.kind)
                .ok_or_else(|| format!("section {:?}: unknown block type {:?}", s.id, b.kind))?;
            let settings = resolve_values(
                &format!("section {:?} block {:?}", s.id, b.id),
                &b.settings,
                &def.settings,
                ctx.colors,
            )?;
            blocks.push(BlockInstance {
                id: b.id.clone(),
                kind: b.kind.clone(),
                settings,
                cms_id: format!("{section_id}/{}", b.id),
            });
        }
        let html = richtext_settings(schema, &settings, |_, doc| cms_richtext::render(doc));
        sections.push(PlannedSection {
            id: s.id.clone(),
            cms_id: section_id,
            kind: s.kind.clone(),
            region: schema.region,
            settings,
            blocks,
            html,
            content_key: None,
        });
    }
    Ok(Template {
        layout: raw.layout.clone(),
        sections,
    })
}

/// Renders a section's `richtext` settings with `render(key, doc)`.
fn richtext_settings(
    schema: &SectionSchema,
    settings: &Map<String, Json>,
    render: impl Fn(&str, &Json) -> String,
) -> BTreeMap<String, String> {
    schema
        .settings
        .iter()
        .filter(|(_, def)| def.kind == "richtext")
        .map(|(key, _)| {
            let html = match settings.get(key) {
                Some(doc) if !doc.is_null() => render(key, doc),
                _ => String::new(),
            };
            (key.clone(), html)
        })
        .collect()
}

fn is_theme_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The first 16 hex characters of the SHA-256: enough to bust caches.
fn short_hash(bytes: &[u8]) -> String {
    hex16(&Sha256::digest(bytes))
}

fn hex16(digest: &[u8]) -> String {
    let mut out = String::with_capacity(16);
    for b in &digest[..8] {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Largest font file a theme may serve.
const MAX_FONT_BYTES: usize = 2 * 1024 * 1024;

/// Replaces each `url("font:<path>")` in `css` with the hashed URL of that
/// file (under `assets/fonts/`, `.woff2` or `.woff`, a plain file) and adds
/// it to `assets`.
fn link_fonts(
    dir: &Path,
    css: &str,
    asset_prefix: &str,
    assets: &mut HashMap<String, Asset>,
) -> anyhow::Result<String> {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(i) = rest.find("url(\"font:") {
        out.push_str(&rest[..i]);
        let after = &rest[i + "url(\"font:".len()..];
        let end = after
            .find("\")")
            .ok_or_else(|| anyhow!("unterminated url(\"font:…"))?;
        let rel = &after[..end];
        let path = Path::new(rel);
        let plain = !path.is_absolute()
            && path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            && rel.starts_with("assets/fonts/");
        let (ext, content_type) = match path.extension().and_then(|e| e.to_str()) {
            Some("woff2") => ("woff2", "font/woff2"),
            Some("woff") => ("woff", "font/woff"),
            _ => bail!("font {rel:?}: use a .woff2 or .woff file under assets/fonts/"),
        };
        if !plain {
            bail!("font {rel:?}: give a path under assets/fonts/");
        }
        let full = dir.join(path);
        let meta = fs::symlink_metadata(&full).with_context(|| format!("font {rel}"))?;
        if !meta.is_file() || meta.len() as usize > MAX_FONT_BYTES {
            bail!("font {rel}: not a plain file of at most {MAX_FONT_BYTES} bytes");
        }
        let bytes = fs::read(&full).with_context(|| format!("font {rel}"))?;
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("font")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect::<String>();
        let name = format!("{stem}.{}.{ext}", short_hash(&bytes));
        out.push_str(&format!("url(\"{asset_prefix}{name}\")"));
        assets.insert(
            name,
            Asset {
                content_type,
                bytes: Bytes::from(bytes),
            },
        );
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Loads `assets/<rel>` as an island: its hashed name, the asset and its SRI.
fn load_island(dir: &Path, rel: &str) -> anyhow::Result<(String, Asset, String)> {
    let path = Path::new(rel);
    if path.is_absolute()
        || path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        || path.extension().is_none_or(|e| e != "js")
    {
        bail!("give a .js path inside assets/");
    }
    let full = dir.join("assets").join(path);
    let bytes = fs::read(&full).with_context(|| format!("reading {}", full.display()))?;
    if bytes.len() > MAX_ISLAND_BYTES {
        bail!(
            "{} bytes; islands may be at most {MAX_ISLAND_BYTES}",
            bytes.len()
        );
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| {
            s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .ok_or_else(|| anyhow!("use letters, digits, - and _ in island file names"))?;
    let name = format!("{stem}.{}.js", short_hash(&bytes));
    let integrity = format!("sha384-{}", B64.encode(Sha384::digest(&bytes)));
    Ok((
        name,
        Asset {
            content_type: "text/javascript; charset=utf-8",
            bytes: Bytes::from(bytes),
        },
        integrity,
    ))
}

/// [`files`], or nothing when `dir` doesn't exist.
fn optional_files(dir: &Path, ext: &str) -> anyhow::Result<Vec<(String, String)>> {
    if dir.is_dir() {
        files(dir, ext)
    } else {
        Ok(Vec::new())
    }
}

/// `(stem, contents)` for every `*.<ext>` file in `dir`, sorted by name.
fn files(dir: &Path, ext: &str) -> anyhow::Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    let entries = fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))?;
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|x| x == ext) {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or_else(|| anyhow!("bad file name {}", path.display()))?
                .to_string();
            let src =
                fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
            out.push((stem, src));
        }
    }
    out.sort();
    Ok(out)
}

fn new_env() -> Environment<'static> {
    let mut env = Environment::new();
    env.set_fuel(Some(SECTION_FUEL));
    env.set_recursion_limit(RECURSION_LIMIT);
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_auto_escape_callback(|_| AutoEscape::Html);
    env.add_filter("url", url_filter);
    env.add_filter("date", date_filter);
    env.add_function("picture", crate::media::picture);
    env.add_function("tree", tree_function);
    env
}

/// `tree(section.settings.content, menus)`: a `tree` setting as HTML
/// ([`crate::tree::render`]), with the site and page from the template's
/// context. The tree was validated and its text sanitised when the theme
/// loaded.
fn tree_function(
    state: &minijinja::State,
    content: Value,
    menus: Option<Value>,
) -> Result<Value, minijinja::Error> {
    let to_json = |v: Option<Value>| -> Json {
        v.and_then(|v| serde_json::to_value(&v).ok())
            .unwrap_or(Json::Null)
    };
    let tree = to_json(Some(content));
    let site = to_json(state.lookup("site"));
    let page = to_json(state.lookup("page"));
    let section = to_json(state.lookup("section"));
    let menus = to_json(menus);
    let cx = crate::tree::RenderCtx {
        site_title: site["title"].as_str().unwrap_or_default(),
        tagline: site["tagline"].as_str().unwrap_or_default(),
        page_path: page["path"].as_str().unwrap_or("/"),
        menus: &menus,
        section_id: section["id"].as_str().unwrap_or("tree"),
    };
    Ok(Value::from_safe_string(crate::tree::render(&tree, &cx)))
}

/// Allows only site-relative, fragment, http(s) and mailto URLs, and
/// attribute-escapes the result (returned safe, so `/` isn't entity-encoded).
fn url_filter(v: String) -> Value {
    let allowed = crate::safe_url(&v)
        || (v.starts_with('?')
            && !v
                .chars()
                .any(|c| c == '\\' || c.is_whitespace() || c.is_control()));
    let v = if allowed { v } else { String::from("#") };
    Value::from_safe_string(
        v.replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('\'', "&#39;")
            .replace('<', "&lt;")
            .replace('>', "&gt;"),
    )
}

/// Formats an RFC 3339 timestamp, e.g. `{{ item.published_at | date }}` →
/// "13 October 2026". An unparseable value renders as empty text.
fn date_filter(v: String, format: Option<String>) -> String {
    let fmt = format.as_deref().unwrap_or("%-d %B %Y");
    match chrono::DateTime::parse_from_rfc3339(&v) {
        Ok(d) => d.format(fmt).to_string(),
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_filter_blocks_scripts_and_protocol_relative() {
        assert_eq!(url_filter("javascript:alert(1)".into()).to_string(), "#");
        assert_eq!(url_filter("//evil.example".into()).to_string(), "#");
        assert_eq!(
            url_filter("/a?b=1&c=\"".into()).to_string(),
            "/a?b=1&amp;c=&quot;"
        );
        assert_eq!(
            url_filter("HTTPS://x.org".into()).to_string(),
            "HTTPS://x.org"
        );
    }

    #[test]
    fn date_filter_formats() {
        assert_eq!(
            date_filter("2026-10-13T09:00:00Z".into(), None),
            "13 October 2026"
        );
        assert_eq!(
            date_filter("2026-10-13T09:00:00+00:00".into(), Some("%Y".into())),
            "2026"
        );
        assert_eq!(date_filter("nope".into(), None), "");
    }

    #[test]
    fn cms_ids_name_the_template_part_or_page() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default");
        let theme = Theme::load(&dir).unwrap();
        let ids = |name: &str| -> Vec<String> {
            theme
                .template(name)
                .unwrap()
                .sections
                .iter()
                .map(|s| s.cms_id.clone())
                .collect()
        };
        assert_eq!(ids("home"), ["part/header", "home/posts", "part/footer"]);
        assert_eq!(
            ids("page.full-width"),
            [
                "part/header",
                "page.full-width/entry",
                "page.full-width/body",
                "part/footer"
            ]
        );
        let raw: SectionInstance = serde_json::from_value(serde_json::json!({
            "id": "intro", "type": "hero"
        }))
        .unwrap();
        let planned = theme.plan_page_section(&raw, "019a").unwrap();
        assert_eq!(planned.id, "page-intro");
        assert_eq!(planned.cms_id, "page:019a/intro");
        // Ids pass to templates unescaped; anything else is escaped.
        assert_eq!(id_value("part/footer/a").to_string(), "part/footer/a");
        assert!(!id_value("a\"b").is_safe());
    }

    #[test]
    fn default_theme_loads() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default");
        let theme = Theme::load(&dir).unwrap();
        assert_eq!(theme.variants("core.page"), ["default", "full-width"]);
        assert_eq!(theme.variants("core.article"), ["default"]);
        assert_eq!(
            theme.template_name_for("core.page", Some("full-width")),
            "page.full-width"
        );
        assert_eq!(
            theme.template_name_for("core.page", Some("missing")),
            "page"
        );
        assert_eq!(theme.template_name_for("core.article", None), "article");
        assert_eq!(theme.template_name_for("x.other", None), "page");
    }
}
