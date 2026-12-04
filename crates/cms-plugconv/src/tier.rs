//! The proposed compatibility tier (`docs/migration/plugins.md` §5).
//!
//! - **T0**: a deterministic importer exists for its data.
//! - **T3**: page builders, commerce, multilingual and other large plugins.
//! - **T2**: behaviour beyond hooks and shortcodes: custom tables, REST
//!   routes, cron, email or remote services.
//! - **T1**: otherwise: hooks, shortcodes, blocks, and settings screens
//!   (settings become typed module settings) [I: the representative T1
//!   plugins, such as Table of Contents Plus, have a settings page, so a
//!   settings screen alone doesn't make a plugin T2].

use serde::Serialize;

use crate::archive::Plugin;
use crate::header::Header;
use crate::inventory::Inventory;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proposal {
    pub tier: &'static str,
    pub reasons: Vec<String>,
    /// For T0: the importer that brings its data over.
    pub importer: Option<&'static str>,
}

/// Plugins a T0 importer handles, by folder slug.
const T0: &[(&str, &str)] = &[
    ("advanced-custom-fields", "ACF (E16c-03)"),
    ("advanced-custom-fields-pro", "ACF (E16c-03)"),
    ("custom-post-type-ui", "CPT UI (E16c-03)"),
    ("wordpress-seo", "Yoast SEO (E16c-04)"),
    ("seo-by-rank-math", "Rank Math (E16c-04)"),
    ("redirection", "Redirection (E16c-05)"),
    ("contact-form-7", "Contact Form 7 (E16c-07)"),
    ("flamingo", "Flamingo (E16c-07)"),
];

/// Large or structural plugins: native modules, not conversions.
const T3: &[&str] = &[
    "woocommerce",
    "elementor",
    "elementor-pro",
    "beaver-builder-lite-version",
    "divi-builder",
    "sitepress-multilingual-cms",
    "polylang",
    "the-events-calendar",
    "buddypress",
    "bbpress",
    "learndash",
    "memberpress",
    "wpforms-lite",
    "gravityforms",
];

/// More than this much PHP is a T3 [I].
const LARGE_LINES: usize = 50_000;

pub fn propose(header: &Header, plugin: &Plugin, inv: &Inventory) -> Proposal {
    let slug = plugin
        .folder
        .clone()
        .or_else(|| header.text_domain.clone())
        .unwrap_or_default();
    if let Some((_, importer)) = T0.iter().find(|(s, _)| *s == slug) {
        return Proposal {
            tier: "T0",
            reasons: vec![format!("its data has an importer: {importer}")],
            importer: Some(importer),
        };
    }
    let mut reasons = Vec::new();
    if T3.contains(&slug.as_str()) {
        reasons.push(format!(
            "{slug} is a large or structural plugin: a native module, not a conversion"
        ));
    }
    if inv.php_lines > LARGE_LINES {
        reasons.push(format!("{} lines of PHP", inv.php_lines));
    }
    if inv.tables.len() > 5 {
        reasons.push(format!("{} custom tables", inv.tables.len()));
    }
    if !reasons.is_empty() {
        return Proposal {
            tier: "T3",
            reasons,
            importer: None,
        };
    }
    for (n, what) in [
        (inv.tables.len(), "custom tables"),
        (inv.rest_routes.len(), "REST routes"),
        (inv.cron.len(), "scheduled jobs"),
        (inv.mail.len(), "email"),
        (inv.remote.len(), "remote services"),
    ] {
        if n > 0 {
            reasons.push(format!("{what} ({n})"));
        }
    }
    if !reasons.is_empty() {
        return Proposal {
            tier: "T2",
            reasons,
            importer: None,
        };
    }
    let mut why = Vec::new();
    if !inv.hooks.is_empty() {
        why.push(format!("{} hooks", inv.hooks.len()));
    }
    if !inv.shortcodes.is_empty() {
        why.push(format!("{} shortcodes", inv.shortcodes.len()));
    }
    if !inv.blocks.is_empty() {
        why.push(format!("{} blocks", inv.blocks.len()));
    }
    if !inv.admin_pages.is_empty() {
        why.push("a settings screen (typed module settings)".into());
    }
    Proposal {
        tier: "T1",
        reasons: why,
        importer: None,
    }
}
