//! T0 plugin importers (M8, E16c-03 to E16c-07; `docs/migration/plugins.md`
//! §6): deterministic importers for the data popular plugins keep, read from
//! the site's SQL dump (and WXR). Each produces what the rest of the import
//! needs, plus an account of every source item: **mapped** (it has a home
//! here) or **reported** (it hasn't, and why). DoD 8.1 is that every fixture
//! item is one or the other.
//!
//! - [`cpt_acf`]: CPT UI post types and taxonomies → object types; ACF field
//!   groups → fields on them, and mapping-plan rules for their values.
//! - [`seo`]: Yoast and Rank Math → SEO fields and settings.
//! - [`redirection`]: Redirection → redirect rules.
//! - [`cf7`]: Contact Form 7 + Flamingo → forms and submissions.

pub mod apply;
pub mod cf7;
pub mod cpt_acf;
pub mod redirection;
pub mod seo;

use std::collections::BTreeMap;
use std::path::Path;

use cms_wp::dump::Dump;
use serde::{Deserialize, Serialize};

use crate::import::plan::{Action, FieldAction, MappingPlan, Origin};
use crate::types::TypeRegistry;

/// One source item's fate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// `cpt-ui`, `acf`, `yoast`, `rank-math`, `redirection`, `cf7`, `flamingo`.
    pub plugin: String,
    /// What it is: `post type event`, `field group Event details`, …
    pub source: String,
    /// `mapped` or `reported`.
    pub status: Status,
    /// Where it went, or why it didn't.
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Mapped,
    Reported,
}

impl Item {
    pub fn mapped(
        plugin: &'static str,
        source: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            plugin: plugin.to_string(),
            source: source.into(),
            status: Status::Mapped,
            detail: detail.into(),
        }
    }

    pub fn reported(
        plugin: &'static str,
        source: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            plugin: plugin.to_string(),
            source: source.into(),
            status: Status::Reported,
            detail: detail.into(),
        }
    }
}

/// A PHP-serialised value as JSON (`None` when it isn't one, or holds an
/// object, which is never unserialised).
pub fn php_json(v: &str) -> Option<serde_json::Value> {
    cms_wp::php::unserialize(v.trim().as_bytes())
        .ok()
        .map(|p| p.to_json())
}

/// Source text as template text that renders as itself: every `{` becomes an
/// expression printing it, so `{{`, `{%` and `{#` in imported text never
/// become template code (only the placeholders an importer writes do).
pub fn template_literal(s: &str) -> String {
    s.replace('{', "{{ \"{\" }}")
}

/// The dump tables the importers read.
pub const TABLES: &[&str] = &[
    "posts",
    "postmeta",
    "options",
    "terms",
    "term_taxonomy",
    "term_relationships",
    "redirection_items",
    "redirection_groups",
];

/// Everything the T0 importers found in a dump, kept beside a migration as
/// [`FILE`] (the dump itself is cut down to the accounts).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Found {
    /// CPT UI's types and taxonomies as schema files (`schemas/site.x.toml`).
    pub schemas: BTreeMap<String, String>,
    /// WordPress post type → object type, taxonomy → taxonomy.
    pub types: BTreeMap<String, String>,
    pub taxonomies: BTreeMap<String, String>,
    /// ACF values, as mapping-plan rules.
    pub fields: Vec<crate::import::plan::FieldRule>,
    pub seo: seo::Seo,
    pub redirects: Vec<redirection::Redirect>,
    pub forms: Vec<cf7::Form>,
    pub submissions: Vec<cf7::Submission>,
    /// Every source item, mapped or reported (DoD 8.1).
    pub items: Vec<Item>,
}

/// The file beside a migration.
pub const FILE: &str = "plugins.json";

impl Found {
    pub fn read(dump: &Dump) -> Self {
        let c = cpt_acf::read(dump);
        let mut seo = seo::read(dump);
        let r = redirection::read(dump);
        let f = cf7::read(dump);
        let mut items = c.items;
        items.append(&mut seo.report);
        items.extend(r.items);
        items.extend(f.items);
        Found {
            schemas: c.schemas,
            types: c.types,
            taxonomies: c.taxonomies,
            fields: c.fields,
            seo,
            redirects: r.rules,
            forms: f.forms,
            submissions: f.submissions,
            items,
        }
    }

    /// Reads the dump at `path` (only the tables the importers use).
    pub fn read_file(path: &Path) -> std::io::Result<Self> {
        let file = std::fs::File::open(path)?;
        let dump = cms_wp::dump::read_dump(std::io::BufReader::new(file), TABLES)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        Ok(Self::read(&dump))
    }

    /// The bundle saved beside a migration, if there is one.
    pub fn load(dir: &Path) -> Option<Self> {
        let bytes = std::fs::read(dir.join(FILE)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Counts per plugin: `{plugin: {mapped, reported}}`.
    pub fn summary(&self) -> BTreeMap<String, BTreeMap<&'static str, usize>> {
        let mut out: BTreeMap<String, BTreeMap<&'static str, usize>> = BTreeMap::new();
        for i in &self.items {
            let k = match i.status {
                Status::Mapped => "mapped",
                Status::Reported => "reported",
            };
            *out.entry(i.plugin.clone())
                .or_default()
                .entry(k)
                .or_default() += 1;
        }
        out
    }

    /// Schema files whose type isn't on the site yet: what the schema change
    /// request adds.
    pub fn missing_schemas(&self, types: &TypeRegistry) -> BTreeMap<String, String> {
        let present: std::collections::HashSet<&str> =
            types.all().iter().map(|t| t.id.as_str()).collect();
        self.schemas
            .iter()
            .filter(|(path, _)| {
                let id = path
                    .trim_start_matches("schemas/")
                    .trim_end_matches(".toml");
                !present.contains(id)
            })
            .map(|(p, t)| (p.clone(), t.clone()))
            .collect()
    }

    /// Folds the importers into a plan. A rule someone changed in the wizard
    /// stays as it is; otherwise:
    ///
    /// - a CPT UI post type or taxonomy imports into its type once the type is
    ///   on the site (until then it stays skipped, saying why);
    /// - ACF values follow the importer's rules, for types that import;
    /// - meta the SEO importer reads is the importer's.
    pub fn apply_to_plan(&self, plan: &mut MappingPlan, types: &TypeRegistry) {
        let exists = |id: &str| types.all().iter().any(|t| t.id == id);
        for (rules, map) in [
            (&mut plan.types, &self.types),
            (&mut plan.taxonomies, &self.taxonomies),
        ] {
            for r in rules.iter_mut().filter(|r| r.origin != Origin::User) {
                let Some(to) = map.get(&r.from) else { continue };
                if exists(to) {
                    r.action = Action::Import;
                    r.to = Some(to.clone());
                    r.origin = Origin::Plugin;
                    r.reason = None;
                    r.needs_review = false;
                } else {
                    r.reason = Some(format!(
                        "CPT UI defines it: approve the change request that adds {to}, then it imports."
                    ));
                }
            }
        }
        let importing: std::collections::HashSet<String> = plan
            .types
            .iter()
            .filter(|r| r.action == Action::Import)
            .map(|r| r.from.clone())
            .collect();
        for rule in self
            .fields
            .iter()
            .filter(|r| importing.contains(&r.post_type))
        {
            match plan
                .fields
                .iter_mut()
                .find(|r| r.post_type == rule.post_type && r.from == rule.from)
            {
                Some(r) if r.origin == Origin::User => {}
                Some(r) => *r = rule.clone(),
                None => plan.fields.push(rule.clone()),
            }
        }
        for r in plan
            .fields
            .iter_mut()
            .filter(|r| r.origin != Origin::User && self.seo.keys.contains(&r.from))
        {
            if r.action != FieldAction::Importer {
                r.action = FieldAction::Skip;
                r.origin = Origin::Plugin;
                r.reason = Some("the SEO importer reads it".into());
            }
        }
    }
}
