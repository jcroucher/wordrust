//! The plugin header: `Plugin Name:`, `Version:`, `License:`, … in the
//! first comment of the main file (WordPress reads the first 8 KB).

use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Header {
    pub name: String,
    pub version: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub plugin_uri: Option<String>,
    pub licence: Option<String>,
    pub licence_uri: Option<String>,
    pub requires_php: Option<String>,
    pub requires_wp: Option<String>,
    pub requires_plugins: Vec<String>,
    pub text_domain: Option<String>,
    /// `Update URI:`: a third-party update server (flagged by the gate).
    pub update_uri: Option<String>,
}

/// The header of `src`, if it has a `Plugin Name`.
pub fn parse(src: &str) -> Option<Header> {
    let head = src.get(..src.len().min(8192)).unwrap_or(src);
    let field = |key: &str| -> Option<String> {
        head.lines().find_map(|l| {
            let l = l.trim().trim_start_matches(['*', '#', '/']).trim();
            let (k, v) = l.split_once(':')?;
            (k.trim().eq_ignore_ascii_case(key))
                .then(|| v.trim().trim_end_matches("*/").trim().to_string())
                .filter(|v| !v.is_empty())
        })
    };
    let name = field("Plugin Name")?;
    Some(Header {
        name,
        version: field("Version"),
        description: field("Description"),
        author: field("Author"),
        plugin_uri: field("Plugin URI"),
        licence: field("License").or_else(|| field("Licence")),
        licence_uri: field("License URI").or_else(|| field("Licence URI")),
        requires_php: field("Requires PHP"),
        requires_wp: field("Requires at least"),
        requires_plugins: field("Requires Plugins")
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        text_domain: field("Text Domain"),
        update_uri: field("Update URI"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_fields() {
        let h = parse("<?php\n/**\n * Plugin Name: Hello\n * Version: 1.7.2\n * License: GPLv2 or later\n * Requires Plugins: woocommerce, acf\n * Update URI: https://updates.example.com\n */").unwrap();
        assert_eq!(h.name, "Hello");
        assert_eq!(h.version.as_deref(), Some("1.7.2"));
        assert_eq!(h.licence.as_deref(), Some("GPLv2 or later"));
        assert_eq!(h.requires_plugins, ["woocommerce", "acf"]);
        assert_eq!(h.update_uri.as_deref(), Some("https://updates.example.com"));
        assert!(parse("<?php echo 1;").is_none());
    }
}
