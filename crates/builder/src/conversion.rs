//! A WordPress plugin conversion's side of the builder (E16c-12,
//! `docs/migration/plugins.md` §1, §4, §7): the change request's link to its
//! `plugin_conversions` row, what the scaffold writes for it (the licence
//! and origin in `module.toml`, the goldens, `CONVERSION.md`), and the
//! clean-room check for spec-only conversions.

use serde_json::Value;
use sqlx::PgPool;

/// The conversion a change request carries out.
#[derive(Debug, Clone)]
pub struct Conversion {
    pub name: String,
    pub version: Option<String>,
    /// `source-informed` or `spec-only`.
    pub mode: String,
    /// The `origin` the module carries: `{kind, source, mode, licence, attribution?}`.
    pub origin: Value,
    /// File name → golden (normalised), `setup.json`, `waivers.json`.
    pub goldens: Value,
    pub licence: Value,
    pub inventory: Value,
    pub tier: Value,
    pub header: Value,
    /// The plugin zip.
    pub bytes: Vec<u8>,
}

impl Conversion {
    pub fn source_informed(&self) -> bool {
        self.mode == "source-informed"
    }

    /// The module's licence.
    pub fn licence(&self) -> &str {
        self.origin["licence"]
            .as_str()
            .unwrap_or("GPL-2.0-or-later")
    }
}

pub async fn for_cr(pool: &PgPool, cr: &str) -> anyhow::Result<Option<Conversion>> {
    #[allow(clippy::type_complexity)]
    let row: Option<(
        String,
        Option<String>,
        Option<String>,
        Option<Value>,
        Value,
        Value,
        Value,
        Value,
        Value,
        Vec<u8>,
    )> = sqlx::query_as(
        "SELECT name, version, decision, origin, goldens, licence, inventory, tier, header, bytes
           FROM plugin_conversions WHERE change_request = $1
          ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(cr)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(
        |(name, version, decision, origin, goldens, licence, inventory, tier, header, bytes)| {
            let mode = decision.filter(|d| d == "source-informed" || d == "spec-only")?;
            Some(Conversion {
                name,
                version,
                mode,
                origin: origin.unwrap_or(Value::Null),
                goldens,
                licence,
                inventory,
                tier,
                header,
                bytes,
            })
        },
    ))
}

fn bullet(items: impl IntoIterator<Item = String>) -> String {
    let lines: Vec<String> = items.into_iter().map(|i| format!("- {i}")).collect();
    if lines.is_empty() {
        "- None.".into()
    } else {
        lines.join("\n")
    }
}

fn names(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["name"].as_str().map(str::to_string))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// `CONVERSION.md` (§7): what the conversion is, from the intake. The goldens
/// score is the checks gate's (`goldens` step) and is on the card.
pub fn conversion_md(c: &Conversion, module: &str, change_request: &str) -> String {
    let inv = &c.inventory;
    let gaps: Vec<String> = inv["hooks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|h| h["class"]["class"] == "gap")
        .map(|h| {
            format!(
                "`{}`: {}",
                h["name"].as_str().unwrap_or("?"),
                h["class"]["reason"].as_str().unwrap_or("")
            )
        })
        .collect();
    let goldens = c.goldens.as_object().map_or(0, |g| {
        g.keys()
            .filter(|k| !matches!(k.as_str(), "setup.json" | "waivers.json"))
            .count()
    });
    let waivers: Vec<String> = c.goldens["waivers.json"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| format!("`{k}`: {}", v.as_str().unwrap_or("")))
        .collect();
    let mut md = format!(
        "# Conversion report: {} {}\n\n\
         The `{module}` module converts the WordPress plugin {} ({}), change request {change_request}.\n\n\
         - **Mode:** {} ({})\n\
         - **Plugin licence:** {}{}\n\
         - **Module licence:** {}{}\n\
         - **Tier:** {} ({})\n\
         - **Goldens:** {goldens} recorded from WordPress; the score is the checks gate's `goldens` step.\n",
        c.name,
        c.version.as_deref().unwrap_or(""),
        c.name,
        c.version.as_deref().unwrap_or("unknown version"),
        c.mode,
        if c.source_informed() {
            "the plugin's code informed the module"
        } else {
            "clean room: the module was written without the plugin's code"
        },
        c.licence["spdx"].as_str().unwrap_or("unknown"),
        if c.licence["conflict"] == true {
            " (conflicting evidence)"
        } else {
            ""
        },
        c.licence(),
        c.origin["attribution"]
            .as_str()
            .map(|a| format!(", attribution: {a}"))
            .unwrap_or_default(),
        c.tier["tier"].as_str().unwrap_or("?"),
        c.tier["reasons"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("; "),
    );
    md.push_str("\n## Feature inventory\n\n");
    for (label, key) in [
        ("Shortcodes", "shortcodes"),
        ("Blocks", "blocks"),
        ("Post types", "post_types"),
        ("Options", "options"),
        ("Tables", "tables"),
        ("REST routes", "rest_routes"),
        ("Cron", "cron"),
        ("Admin pages", "admin_pages"),
    ] {
        let n = names(&inv[key]);
        if !n.is_empty() {
            md.push_str(&format!("- {label}: {}\n", n.join(", ")));
        }
    }
    md.push_str(&format!(
        "- Hooks: {}\n",
        inv["hooks"].as_array().map_or(0, Vec::len)
    ));
    md.push_str("\n## Data migration\n\nThe plugin's options and tables above, where the module keeps them, come over with the site's migration; anything else is listed here by the agent.\n");
    md.push_str(&format!(
        "\n## Hooks not mapped faithfully\n\n{}\n",
        bullet(gaps)
    ));
    md.push_str(&format!(
        "\n## External services and secrets\n\n{}\n",
        bullet(names(&inv["remote"]).into_iter().map(|h| format!(
            "{h}: a declared http-egress host with the site's own key, if the module calls it"
        )))
    ));
    md.push_str(&format!(
        "\n## Removed by policy\n\n{}\n",
        bullet(
            names(&inv["licence_code"])
                .into_iter()
                .map(|n| format!("{n}: licence-key or update code, never reimplemented"))
                .chain(
                    c.header["update_uri"]
                        .as_str()
                        .map(|u| format!("Update URI {u}: the vendor's update server")),
                )
        )
    ));
    md.push_str("\n## Capability diff\n\nIn the approved plan and the module's `module.toml`.\n");
    md.push_str(
        "\n## Risks\n\nSee the hooks not mapped faithfully, and any golden waived below.\n",
    );
    md.push_str("\n## Manual steps\n\nNone known; the agent adds any it finds.\n");
    md.push_str(&format!("\n## Waivers\n\n{}\n", bullet(waivers)));
    if !c.source_informed() {
        md.push_str("\n## Clean-room evidence (spec-only mode)\n\nThe agent had no tool that reads the plugin's code, and its brief held only the plugin's public description and the names other data depends on. The checks gate's `conversion` step fails if a line of the plugin's code appears in the change. A model's training data may still include the plugin's code [I].\n");
    }
    md
}

/// Lines of `changed` (path → text) found verbatim in the plugin's PHP:
/// trimmed lines of at least [`MIN_COPIED`] characters, ignoring ones that
/// are only interoperability names or punctuation.
pub fn copied_lines(plugin_zip: &[u8], changed: &[(String, String)]) -> Vec<(String, String)> {
    let Ok(plugin) = cms_plugconv::archive::read(plugin_zip) else {
        return Vec::new();
    };
    let source: std::collections::HashSet<String> = plugin
        .php()
        .flat_map(|(_, src)| {
            src.lines()
                .map(str::trim)
                .filter(|l| l.chars().count() >= MIN_COPIED)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect();
    let mut out = Vec::new();
    for (path, text) in changed {
        for line in text.lines().map(str::trim) {
            if line.chars().count() >= MIN_COPIED && source.contains(line) {
                out.push((path.clone(), line.to_string()));
            }
        }
    }
    out
}

/// The `conversion` step: a module the change adds or changes carries
/// `CONVERSION.md`; and a spec-only conversion contains no line of the
/// plugin's code (`copied_lines`).
pub fn step(
    c: &Conversion,
    worktree: &std::path::Path,
    changed: &std::collections::BTreeSet<String>,
) -> crate::checks::StepReport {
    use crate::checks::{Diagnostic, StepReport, StepStatus};
    let mut diagnostics = Vec::new();
    let modules: std::collections::BTreeSet<&str> = changed
        .iter()
        .filter_map(|p| p.strip_prefix("modules/")?.split('/').next())
        .collect();
    if modules.is_empty() {
        diagnostics.push(Diagnostic {
            level: "error".into(),
            message: "The conversion changes no module yet.".into(),
            ..Diagnostic::default()
        });
    }
    for m in &modules {
        if !worktree
            .join("modules")
            .join(m)
            .join("CONVERSION.md")
            .is_file()
        {
            diagnostics.push(Diagnostic {
                level: "error".into(),
                message: format!("modules/{m} has no CONVERSION.md (the builder writes it when the plan's module is scaffolded)."),
                ..Diagnostic::default()
            });
        }
    }
    if !c.source_informed() {
        let texts: Vec<(String, String)> = changed
            .iter()
            .filter_map(|p| Some((p.clone(), std::fs::read_to_string(worktree.join(p)).ok()?)))
            .collect();
        for (path, line) in copied_lines(&c.bytes, &texts) {
            diagnostics.push(Diagnostic {
                level: "error".into(),
                message: format!("{path} has a line of the plugin's code, which a spec-only conversion can't: {line}"),
                ..Diagnostic::default()
            });
        }
    }
    let failed = !diagnostics.is_empty();
    StepReport {
        name: "conversion".into(),
        module: None,
        status: if failed {
            StepStatus::Failed
        } else {
            StepStatus::Passed
        },
        duration_ms: 0,
        summary: if failed {
            format!("{} problem(s) with the conversion.", diagnostics.len())
        } else if c.source_informed() {
            "The conversion's report is there.".into()
        } else {
            "The conversion's report is there, and no line of the plugin's code is in the change (spec-only).".into()
        },
        diagnostics,
        log: String::new(),
    }
}

/// Shortest line counted as copied.
pub const MIN_COPIED: usize = 40;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn zip(files: &[(&str, &str)]) -> Vec<u8> {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            for (n, b) in files {
                w.start_file(*n, zip::write::SimpleFileOptions::default())
                    .unwrap();
                w.write_all(b.as_bytes()).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn copied_lines_are_found() {
        let z = zip(&[(
            "p/p.php",
            "<?php\n/* Plugin Name: P */\n$parts['title'] .= ' (Press)'; // a distinctive line of code\nreturn;\n",
        )]);
        let changed = vec![
            ("modules/p/src/lib.rs".to_string(), "fn x() {}\n    $parts['title'] .= ' (Press)'; // a distinctive line of code\nreturn;\n".to_string()),
        ];
        let found = copied_lines(&z, &changed);
        assert_eq!(found.len(), 1, "short lines (`return;`) don't count");
        assert_eq!(found[0].0, "modules/p/src/lib.rs");
    }

    #[test]
    fn the_report_says_how_it_was_made() {
        let c = Conversion {
            name: "Pro Widgets".into(),
            version: Some("3.1.0".into()),
            mode: "spec-only".into(),
            origin: json!({ "kind": "wp-conversion", "mode": "spec-only", "licence": "Apache-2.0" }),
            goldens: json!({ "a.json": {}, "setup.json": {}, "waivers.json": { "a": "admin HTML" } }),
            licence: json!({ "spdx": "LicenseRef-Proprietary", "conflict": true }),
            inventory: json!({ "hooks": [{ "name": "posts_where", "class": { "class": "gap", "reason": "raw SQL" } }], "licence_code": [{ "name": "plugins_api" }], "remote": [{ "name": "api.example" }] }),
            tier: json!({ "tier": "T2", "reasons": ["remote services (1)"] }),
            header: json!({ "update_uri": "https://updates.example" }),
            bytes: vec![],
        };
        let md = conversion_md(&c, "pro_widgets", "cr_1");
        for s in [
            "# Conversion report: Pro Widgets 3.1.0",
            "**Mode:** spec-only (clean room",
            "**Module licence:** Apache-2.0",
            "`posts_where`: raw SQL",
            "plugins_api: licence-key or update code",
            "Update URI https://updates.example",
            "`a`: admin HTML",
            "Clean-room evidence",
            "**Goldens:** 1 recorded",
        ] {
            assert!(md.contains(s), "{s}\n{md}");
        }
    }
}
