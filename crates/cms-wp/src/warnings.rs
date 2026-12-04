//! Conversion warnings, collected per item for the import report.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningKind {
    /// A block with no structured mapping; kept as `legacyHtml`.
    UnsupportedBlock,
    /// A shortcode with no mapping; kept as `legacyHtml`.
    UnsupportedShortcode,
    /// An HTML element with no structured mapping (table, iframe, …).
    UnsupportedHtml,
    /// Content that was removed (scripts, spacers, empty dynamic blocks).
    Dropped,
    /// Something a person should check, but nothing was lost.
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Warning {
    pub kind: WarningKind,
    /// Block name (`acme/pricing-table`), shortcode tag, HTML tag, or a message.
    pub name: String,
}

impl Warning {
    pub fn unsupported_block(name: &str) -> Self {
        Warning {
            kind: WarningKind::UnsupportedBlock,
            name: name.into(),
        }
    }
    pub fn unsupported_shortcode(tag: &str) -> Self {
        Warning {
            kind: WarningKind::UnsupportedShortcode,
            name: tag.into(),
        }
    }
    pub fn unsupported_html(tag: &str) -> Self {
        Warning {
            kind: WarningKind::UnsupportedHtml,
            name: tag.into(),
        }
    }
    pub fn dropped(what: &str) -> Self {
        Warning {
            kind: WarningKind::Dropped,
            name: what.into(),
        }
    }
    pub fn note(what: &str) -> Self {
        Warning {
            kind: WarningKind::Note,
            name: what.into(),
        }
    }
}

/// Warnings for one converted item, de-duplicated, in first-seen order.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Warnings(Vec<Warning>);

impl Warnings {
    pub fn push(&mut self, w: Warning) {
        if !self.0.contains(&w) {
            self.0.push(w);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = &Warning> {
        self.0.iter()
    }
    /// Unsupported blocks, shortcodes and HTML elements.
    pub fn unsupported(&self) -> impl Iterator<Item = &Warning> {
        self.0.iter().filter(|w| {
            matches!(
                w.kind,
                WarningKind::UnsupportedBlock
                    | WarningKind::UnsupportedShortcode
                    | WarningKind::UnsupportedHtml
            )
        })
    }
    pub fn into_vec(self) -> Vec<Warning> {
        self.0
    }
}
