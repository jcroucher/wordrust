//! The compatibility report (E16b-06, `docs/migration/themes.md` §4),
//! written as `conversion-report.json` in the converted theme and shown on
//! the change request.
//!
//! A template is **mapped** when every top-level block became a native
//! section (§2.6), **partial** when it is mapped but something was
//! approximated or left out (its notes say what), and **unmapped** when any
//! block became sanitised HTML.

use serde::Serialize;
use serde_json::Value as Json;

use crate::templates::TemplateOut;

#[derive(Debug, Clone, Serialize, Default)]
pub struct Report {
    pub format: u32,
    /// `{name, version, licence, path}`: `path` is `block`, `render-capture`
    /// or `design-from-url`.
    pub source: Json,
    pub summary: Summary,
    pub templates: Vec<TemplateEntry>,
    /// Header, footer and other parts, converted once each.
    pub parts: Vec<PartEntry>,
    /// Menu locations the converted templates use.
    pub menus: Vec<String>,
    pub tokens: Tokens,
    pub patterns: Patterns,
    pub fonts: Vec<FontEntry>,
    /// Theme features that didn't come across, with what to do instead.
    pub not_migrated: Vec<String>,
    pub manual_steps: Vec<String>,
    pub notes: Vec<String>,
    /// Design-from-URL's safeguards, each with what it found (E16b-10).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub safety: Vec<crate::safety::Check>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Summary {
    pub templates: usize,
    pub mapped: usize,
    pub partial: usize,
    pub unmapped: usize,
    /// (mapped + partial) / templates, as a percentage: the DoD 7.1 figure.
    pub mapped_pct: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TemplateEntry {
    /// The WordPress template (`single`).
    pub source: String,
    /// The wordrust template (`article`).
    pub target: String,
    /// `mapped`, `partial` or `unmapped`.
    pub status: String,
    pub sections: Vec<String>,
    /// Sections that are sanitised HTML.
    pub legacy: Vec<String>,
    pub notes: Vec<String>,
}

impl TemplateEntry {
    pub fn new(source: &str, target: &str, t: &TemplateOut) -> Self {
        let status = if !t.legacy.is_empty() {
            "unmapped"
        } else if !t.notes.is_empty() {
            "partial"
        } else {
            "mapped"
        };
        Self {
            source: source.to_string(),
            target: target.to_string(),
            status: status.into(),
            sections: t.json["sections"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| {
                    format!(
                        "{} ({})",
                        s["id"].as_str().unwrap_or_default(),
                        s["type"].as_str().unwrap_or_default()
                    )
                })
                .collect(),
            legacy: t.legacy.clone(),
            notes: t.notes.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PartEntry {
    pub slug: String,
    /// `header`, `footer` or `other`.
    pub area: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Tokens {
    pub mapped: usize,
    pub unmapped: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Patterns {
    pub total: usize,
    pub evaluated: usize,
    /// Patterns whose PHP is outside the static evaluator: they need the
    /// Playground oracle.
    pub failed: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FontEntry {
    pub family: String,
    pub file: String,
    pub licence: String,
    /// `copied`, `needs your confirmation …`, `missing from the theme`.
    pub action: String,
}

impl Report {
    /// Fills in the summary.
    pub fn finish(&mut self) {
        self.format = 1;
        let count = |s: &str| self.templates.iter().filter(|t| t.status == s).count();
        let total = self.templates.len();
        let (mapped, partial, unmapped) = (count("mapped"), count("partial"), count("unmapped"));
        self.summary = Summary {
            templates: total,
            mapped,
            partial,
            unmapped,
            mapped_pct: if total == 0 {
                0.0
            } else {
                ((mapped + partial) as f64 * 1000.0 / total as f64).round() / 10.0
            },
        };
    }
}
