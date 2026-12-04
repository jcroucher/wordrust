//! The import report stored in `import_runs.report` and shown by the admin.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Report {
    /// Named counts: `posts`, `pages`, `attachments`, `categories`, `tags`,
    /// `authors`, `users_created`, `redirects`, `created`, `updated`,
    /// `unchanged`, `kept_edited`, `skipped`, `media_failures`, `needs_review`.
    pub counts: BTreeMap<String, u64>,
    /// Imported items that need a look (unsupported content, notes).
    pub items: Vec<ItemReport>,
    pub skipped: Vec<Skipped>,
    pub media_failures: Vec<MediaFailure>,
    pub redirects: Vec<RedirectEntry>,
    pub users_created: Vec<UserCreated>,
    /// Items deleted on the old site since an earlier import (delta imports):
    /// moved to the trash here, or kept because they were edited here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<Skipped>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ItemReport {
    pub wp_id: u64,
    pub wp_type: String,
    pub title: String,
    pub target_type: String,
    pub target_id: Uuid,
    /// Its address on the old site (path and query), when the export had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub warnings: Vec<ItemWarning>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ItemWarning {
    /// `unsupported_block`, `unsupported_shortcode`, `unsupported_html`, `dropped`, `note`.
    pub kind: String,
    pub name: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Skipped {
    pub wp_id: u64,
    pub title: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MediaFailure {
    pub url: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RedirectEntry {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UserCreated {
    pub email: String,
    pub display_name: String,
    pub needs_reset: bool,
}

impl Report {
    pub fn bump(&mut self, key: &str) {
        self.add(key, 1);
    }

    pub fn add(&mut self, key: &str, n: u64) {
        *self.counts.entry(key.to_string()).or_default() += n;
    }

    pub fn count(&self, key: &str) -> u64 {
        self.counts.get(key).copied().unwrap_or(0)
    }

    pub fn skip(&mut self, wp_id: u64, title: &str, reason: impl Into<String>) {
        self.bump("skipped");
        self.skipped.push(Skipped {
            wp_id,
            title: title.to_string(),
            reason: reason.into(),
        });
    }

    pub fn media_failure(&mut self, url: &str, reason: impl Into<String>) {
        self.bump("media_failures");
        self.media_failures.push(MediaFailure {
            url: url.to_string(),
            reason: reason.into(),
        });
    }
}

/// A plain-language line for a conversion warning.
pub fn describe(w: &cms_wp::Warning) -> ItemWarning {
    use cms_wp::WarningKind as K;
    let (kind, message) = match w.kind {
        K::UnsupportedBlock => (
            "unsupported_block",
            format!("Block “{}” has no editor equivalent; kept as HTML.", w.name),
        ),
        K::UnsupportedShortcode => (
            "unsupported_shortcode",
            format!("Shortcode [{}] isn't supported; kept as HTML.", w.name),
        ),
        K::UnsupportedHtml => (
            "unsupported_html",
            format!("HTML element <{}> kept as HTML.", w.name),
        ),
        K::Dropped => ("dropped", format!("Removed: {}.", w.name)),
        K::Note => ("note", w.name.clone()),
    };
    ItemWarning {
        kind: kind.to_string(),
        name: w.name.clone(),
        message,
    }
}

/// A note from the importer itself (not the content converter).
pub fn note(message: impl Into<String>) -> ItemWarning {
    let message = message.into();
    ItemWarning {
        kind: "note".into(),
        name: message.clone(),
        message,
    }
}
