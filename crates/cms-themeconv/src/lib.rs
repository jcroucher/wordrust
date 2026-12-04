//! WordPress theme conversion (M7, E16b; `docs/migration/themes.md`).
//!
//! [`convert_block_theme`] turns a block theme (`theme.json`,
//! `templates/*.html`, `parts/*.html`, `patterns/*.php`) into an ordinary
//! wordrust theme built from the converted-section library (`library/`),
//! with a compatibility report ([`report`]). Nothing in the source theme
//! runs: pattern PHP is evaluated statically ([`php`]), `functions.php` is
//! only reported.
//!
//! - [`tokens`]: `theme.json` → `tokens.json` and base CSS.
//! - [`templates`]: block templates and parts → JSON templates of sections.
//! - render-capture and design-from-URL: E16b-08 to E16b-10.

pub mod archive;
pub mod design;
pub mod extract;
pub mod generate;
pub mod php;
pub mod report;
pub mod safety;
pub mod templates;
pub mod tokens;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, bail};
use serde_json::{Value as Json, json};

use report::{FontEntry, Report, TemplateEntry};
use templates::Area;

/// The converted-section library every converted theme is built from.
pub const LIBRARY: &[(&str, &str)] = &[
    (
        "layouts/default.jinja",
        include_str!("../library/layouts/default.jinja"),
    ),
    (
        "snippets/head-meta.jinja",
        include_str!("../library/snippets/head-meta.jinja"),
    ),
    (
        "sections/wp-header.jinja",
        include_str!("../library/sections/wp-header.jinja"),
    ),
    (
        "sections/wp-footer.jinja",
        include_str!("../library/sections/wp-footer.jinja"),
    ),
    (
        "sections/wp-group.jinja",
        include_str!("../library/sections/wp-group.jinja"),
    ),
    (
        "sections/wp-query.jinja",
        include_str!("../library/sections/wp-query.jinja"),
    ),
    (
        "sections/wp-latest.jinja",
        include_str!("../library/sections/wp-latest.jinja"),
    ),
    (
        "sections/wp-search-results.jinja",
        include_str!("../library/sections/wp-search-results.jinja"),
    ),
    (
        "sections/wp-query-title.jinja",
        include_str!("../library/sections/wp-query-title.jinja"),
    ),
    (
        "sections/wp-term-description.jinja",
        include_str!("../library/sections/wp-term-description.jinja"),
    ),
    (
        "sections/wp-post-title.jinja",
        include_str!("../library/sections/wp-post-title.jinja"),
    ),
    (
        "sections/wp-post-featured-image.jinja",
        include_str!("../library/sections/wp-post-featured-image.jinja"),
    ),
    (
        "sections/wp-post-content.jinja",
        include_str!("../library/sections/wp-post-content.jinja"),
    ),
    (
        "sections/wp-post-meta.jinja",
        include_str!("../library/sections/wp-post-meta.jinja"),
    ),
    (
        "sections/wp-post-terms.jinja",
        include_str!("../library/sections/wp-post-terms.jinja"),
    ),
    (
        "sections/wp-post-navigation.jinja",
        include_str!("../library/sections/wp-post-navigation.jinja"),
    ),
    (
        "sections/wp-comments.jinja",
        include_str!("../library/sections/wp-comments.jinja"),
    ),
];

/// The library's base stylesheet (generated styles follow it).
pub const BASE_CSS: &str = include_str!("../library/assets/base.css");

/// Templates every wordrust theme needs, and the WordPress templates each
/// falls back to (the hierarchy's order).
const REQUIRED: &[(&str, &[&str])] = &[
    ("home", &["home", "index"]),
    ("archive", &["archive", "index"]),
    ("404", &["404", "index"]),
    ("article", &["single", "singular", "index"]),
    ("page", &["page", "singular", "index"]),
];

/// Options for a conversion.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// A style variation (`styles/<name>.json`) to merge over `theme.json`.
    pub variation: Option<String>,
    /// The site's global styles (`wp_global_styles` post content).
    pub user_styles: Option<Json>,
    /// Copy fonts whose licence isn't OFL or Apache (the user confirmed
    /// they may).
    pub confirm_fonts: bool,
    /// The new theme's id (default: from the theme's name).
    pub id: Option<String>,
}

/// `Twenty Twenty-Five` → `twenty-twenty-five`.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(60).collect()
}

/// `Theme Name: X` and friends from `style.css`'s header comment.
pub fn style_header(css: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(start) = css.find("/*") else {
        return out;
    };
    let Some(end) = css[start..].find("*/") else {
        return out;
    };
    for line in css[start + 2..start + end].lines() {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim().trim_start_matches('*').trim();
            if !k.is_empty() && k.len() < 40 {
                out.insert(k.to_string(), v.trim().to_string());
            }
        }
    }
    out
}

/// The licence of `family` from the theme's readme (`License:` in the lines
/// after the family's name), if it names one.
fn font_licence(readme: &str, family: &str) -> Option<String> {
    let lines: Vec<&str> = readme.lines().collect();
    let at = lines.iter().position(|l| l.contains(family))?;
    lines[at..lines.len().min(at + 6)].iter().find_map(|l| {
        l.trim()
            .strip_prefix("License:")
            .map(|v| v.trim().to_string())
    })
}

fn licence_ok(licence: &str) -> bool {
    let l = licence.to_ascii_lowercase();
    l.contains("open font license") || l.contains("ofl") || l.contains("apache")
}

/// Strings of a theme name that are someone else's mark (stripped).
const MARKS: &[&str] = &["WordPress", "WooCommerce", "Automattic"];

/// Converts the block theme at `src` into a wordrust theme at `out` (which
/// must not exist). Returns the report; a theme that fails to load as a
/// wordrust theme is an error.
pub fn convert_block_theme(src: &Path, out: &Path, opts: &Options) -> anyhow::Result<Report> {
    let read =
        |rel: &str| fs::read_to_string(src.join(rel)).with_context(|| format!("reading {rel}"));
    if !src.join("theme.json").is_file() || !src.join("templates").is_dir() {
        bail!("not a block theme (no theme.json and templates/): convert it with render-capture");
    }
    if out.exists() {
        bail!("{} already exists", out.display());
    }
    let mut theme_json: Json = serde_json::from_str(&read("theme.json")?).context("theme.json")?;
    let mut report = Report::default();
    if let Some(v) = &opts.variation {
        let name = slugify(v);
        let path = src.join("styles").join(format!("{name}.json"));
        let variation: Json = serde_json::from_str(
            &fs::read_to_string(&path).with_context(|| format!("style variation {v}"))?,
        )?;
        tokens::merge(&mut theme_json, &variation);
        report.notes.push(format!("style variation {name} applied"));
    }
    if let Some(user) = &opts.user_styles {
        tokens::merge(&mut theme_json, user);
        report.notes.push("the site's global styles applied".into());
    }

    let header = style_header(&read("style.css").unwrap_or_default());
    let mut name = header
        .get("Theme Name")
        .cloned()
        .unwrap_or_else(|| "Converted theme".into());
    for mark in MARKS {
        if name.contains(mark) {
            name = name.replace(mark, "").trim().to_string();
            report.notes.push(format!(
                "“{mark}” removed from the theme's name (a trademark)"
            ));
        }
    }
    let id = opts.id.clone().unwrap_or_else(|| slugify(&name));
    report.source = json!({
        "name": header.get("Theme Name"),
        "version": header.get("Version"),
        "licence": header.get("License"),
        "path": "block",
    });

    // Patterns, statically evaluated.
    let mut patterns: BTreeMap<String, Result<String, String>> = BTreeMap::new();
    if let Ok(entries) = fs::read_dir(src.join("patterns")) {
        let mut paths: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "php"))
            .collect();
        paths.sort();
        for path in paths {
            let p = php::pattern(&fs::read_to_string(&path)?);
            let slug = p.get("Slug").map(str::to_string).unwrap_or_else(|| {
                format!(
                    "{}/{}",
                    header.get("Text Domain").cloned().unwrap_or_default(),
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                )
            });
            report.patterns.total += 1;
            match &p.markup {
                Ok(_) => report.patterns.evaluated += 1,
                Err(e) => report.patterns.failed.push(format!("{slug}: {e}")),
            }
            patterns.insert(slug, p.markup);
        }
    }

    // Parts and their areas.
    let mut raw_parts: BTreeMap<String, (Area, String)> = BTreeMap::new();
    let areas: BTreeMap<String, String> = theme_json["templateParts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            Some((
                p["name"].as_str()?.to_string(),
                p["area"].as_str().unwrap_or("uncategorized").to_string(),
            ))
        })
        .collect();
    for (stem, markup) in html_files(&src.join("parts"))? {
        let area = match areas.get(&stem).map(String::as_str) {
            Some("header") => Area::Header,
            Some("footer") => Area::Footer,
            _ if stem.starts_with("header") => Area::Header,
            _ if stem.starts_with("footer") => Area::Footer,
            _ => Area::Other,
        };
        raw_parts.insert(stem, (area, markup));
    }

    // Tokens and CSS.
    let converted = tokens::convert(&theme_json);
    report.tokens.mapped = converted.mapped;
    report.tokens.unmapped = converted.unmapped.clone();
    let colors: BTreeSet<String> = converted.tokens["color"]["light"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();

    // Templates.
    let custom: BTreeMap<String, String> = theme_json["customTemplates"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let post_type = t["postTypes"]
                .as_array()
                .and_then(|p| p.first())
                .and_then(Json::as_str)
                .unwrap_or("page");
            Some((t["name"].as_str()?.to_string(), post_type.to_string()))
        })
        .collect();
    let no_parts = BTreeMap::new();
    let part_ctx = templates::Ctx {
        patterns: &patterns,
        parts: &no_parts,
        colors: &colors,
    };
    let mut parts = BTreeMap::new();
    for (slug, (area, markup)) in &raw_parts {
        let part = templates::convert_part(slug, *area, markup, &part_ctx);
        report.parts.push(report::PartEntry {
            slug: slug.clone(),
            area: format!("{area:?}").to_lowercase(),
            notes: part.notes.clone(),
        });
        parts.insert(slug.clone(), part);
    }
    let ctx = templates::Ctx {
        patterns: &patterns,
        parts: &parts,
        colors: &colors,
    };
    let sources = html_files(&src.join("templates"))?;
    let mut written: BTreeMap<String, Json> = BTreeMap::new();
    for (wp, markup) in &sources {
        let Some(target) = templates::target_name(wp, &custom) else {
            report.not_migrated.push(format!(
                "template {wp}: no wordrust counterpart (not routed)"
            ));
            continue;
        };
        let t = templates::convert(wp, markup, &ctx);
        report.templates.push(TemplateEntry::new(wp, &target, &t));
        written.insert(target, t.json);
    }
    for (required, fallbacks) in REQUIRED {
        if written.contains_key(*required) {
            continue;
        }
        let Some((wp, markup)) = fallbacks
            .iter()
            .find_map(|f| sources.iter().find(|(n, _)| n == f))
        else {
            bail!("the theme has none of {fallbacks:?} for the required {required} template");
        };
        let mut t = templates::convert(wp, markup, &ctx);
        t.notes.push(format!(
            "derived from {wp}.html (the theme has no {})",
            fallbacks[0]
        ));
        report.templates.push(TemplateEntry::new(wp, required, &t));
        written.insert(required.to_string(), t.json);
    }

    // Menu locations the templates use.
    let all_json = serde_json::to_string(&written)?;
    let mut menus = BTreeMap::new();
    for (loc, label) in [
        ("primary", "Main navigation"),
        ("secondary", "Secondary navigation"),
        ("footer", "Footer"),
        ("footer-2", "Footer, more"),
    ] {
        if all_json.contains(&format!("\"location\":\"{loc}\"")) {
            menus.insert(loc, label);
            report.menus.push(loc.to_string());
        }
    }

    // Fonts: OFL/Apache faces are copied; others need confirmation.
    let readme = read("readme.txt").unwrap_or_default();
    let mut font_css = String::new();
    let mut copied: Vec<(String, String)> = Vec::new();
    for face in &converted.fonts {
        let licence = font_licence(&readme, &face.family).unwrap_or_else(|| "unknown".into());
        let from = src.join(&face.src);
        let action = if !font_face_ok(face) {
            "refused: its name, weight, style or file name has characters CSS can't hold safely"
        } else if !from.is_file() {
            "missing from the theme"
        } else if licence_ok(&licence) || opts.confirm_fonts {
            copied.push((face.src.clone(), licence.clone()));
            font_css.push_str(&format!(
                "@font-face {{ font-family: \"{}\"; src: url(\"font:{}\") format(\"woff2\"); font-weight: {}; font-style: {}; font-display: swap; }}\n",
                face.family.replace('"', ""),
                face.src,
                face.weight,
                face.style
            ));
            "copied"
        } else {
            "needs your confirmation (a system font stands in)"
        };
        report.fonts.push(FontEntry {
            family: face.family.clone(),
            file: face.src.clone(),
            licence,
            action: action.into(),
        });
    }

    // Write the theme.
    fs::create_dir_all(out)?;
    for (rel, text) in LIBRARY {
        let path = out.join(rel);
        fs::create_dir_all(path.parent().expect("library paths have a parent"))?;
        fs::write(path, text)?;
    }
    fs::create_dir_all(out.join("templates"))?;
    for (name, tpl) in &written {
        fs::write(
            out.join(format!("templates/{name}.json")),
            serde_json::to_string_pretty(tpl)? + "\n",
        )?;
    }
    fs::write(
        out.join("tokens.json"),
        serde_json::to_string_pretty(&converted.tokens)? + "\n",
    )?;
    fs::create_dir_all(out.join("assets"))?;
    fs::write(
        out.join("assets/theme.css"),
        format!(
            "{font_css}{BASE_CSS}\n/* Converted from theme.json styles. */\n{}",
            converted.css
        ),
    )?;
    for (rel, _) in &copied {
        let to = out.join(rel);
        fs::create_dir_all(to.parent().expect("font paths have a parent"))?;
        fs::copy(src.join(rel), to)?;
    }
    let mut toml = format!(
        "id = {id:?}\nname = {name:?}\nversion = {:?}\ndescription = {:?}\nlicense = {:?}\n",
        header
            .get("Version")
            .cloned()
            .unwrap_or_else(|| "1.0.0".into()),
        format!(
            "Converted from the WordPress theme {}.",
            header.get("Theme Name").cloned().unwrap_or_default()
        ),
        header
            .get("License")
            .cloned()
            .unwrap_or_else(|| "GPL-2.0-or-later".into()),
    );
    if !menus.is_empty() {
        toml.push_str("\n[menus]\n");
        for (loc, label) in &menus {
            toml.push_str(&format!("{loc:?} = {label:?}\n"));
        }
    }
    fs::write(out.join("theme.toml"), toml)?;

    if src.join("functions.php").is_file() {
        report.not_migrated.push(
            "functions.php: theme behaviour (hooks, block styles, pattern categories) isn't run or converted; ask the AI for what you need".into(),
        );
    }
    for dir in ["assets/images", "assets/js"] {
        if src.join(dir).is_dir() {
            report.not_migrated.push(format!(
                "{dir}/: not copied (reuse needs a licence check and your confirmation)"
            ));
        }
    }
    report.manual_steps = vec![
        "Assign menus to the theme's menu locations (Menus).".into(),
        "Upload your own logo and images where the theme had sample ones.".into(),
        "Review the converted theme in the change request's preview before approving it.".into(),
    ];

    // It must load as a wordrust theme.
    cms_theme::theme::Theme::load(out).context("the converted theme doesn't load")?;
    report.finish();
    fs::write(
        out.join("conversion-report.json"),
        serde_json::to_string_pretty(&report)? + "\n",
    )?;
    Ok(report)
}

/// Whether a font face's values can go into `@font-face` as they are: an
/// untrusted `theme.json` supplies them.
fn font_face_ok(f: &tokens::FontFace) -> bool {
    let family = !f.family.is_empty()
        && f.family.len() <= 100
        && f.family
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " -_".contains(c));
    let weight = f.weight == "normal"
        || f.weight == "bold"
        || f.weight
            .split(' ')
            .all(|w| (1..=4).contains(&w.len()) && w.chars().all(|c| c.is_ascii_digit()))
            && f.weight.split(' ').count() <= 2;
    let style = ["normal", "italic", "oblique"].contains(&f.style.as_str());
    let src = f.src.starts_with("assets/fonts/")
        && !f.src.contains("..")
        && f.src
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c));
    family && weight && style && src
}

/// `(stem, contents)` of `dir/*.html`, sorted.
fn html_files(dir: &Path) -> anyhow::Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(out);
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "html") {
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            out.push((stem, fs::read_to_string(&p)?));
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(family: &str, weight: &str, style: &str, src: &str) -> tokens::FontFace {
        tokens::FontFace {
            family: family.into(),
            slug: "x".into(),
            src: src.into(),
            weight: weight.into(),
            style: style.into(),
        }
    }

    #[test]
    fn font_faces_must_be_safe_for_css() {
        assert!(font_face_ok(&face(
            "Fira Code",
            "300 700",
            "normal",
            "assets/fonts/fira/Fira.woff2"
        )));
        assert!(font_face_ok(&face(
            "Manrope",
            "bold",
            "italic",
            "assets/fonts/m.woff2"
        )));
        for f in [
            face(
                "X\"; } body { color: red; } x {",
                "400",
                "normal",
                "assets/fonts/x.woff2",
            ),
            face(
                "X",
                "400; src: url(https://evil)",
                "normal",
                "assets/fonts/x.woff2",
            ),
            face("X", "400", "normal; x", "assets/fonts/x.woff2"),
            face("X", "400", "normal", "assets/fonts/x\") format(x"),
            face("X", "400", "normal", "../secret.woff2"),
        ] {
            assert!(!font_face_ok(&f), "{f:?}");
        }
    }
}
