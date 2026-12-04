//! `theme.json` → `tokens.json` and the theme's base CSS (E16b-01,
//! `docs/migration/themes.md` §2.1).
//!
//! Merge order: the theme's `theme.json`, then a style variation, then the
//! user's global styles (each `{settings, styles}`; objects merge, lists
//! replace). The result:
//!
//! - **Tokens** in wordrust's `tokens.json` shape: `color.light.<slug>` (the
//!   palette, plus the roles the converted-section library styles with:
//!   `bg`, `text`, `accent`, `muted`, `border`, `surface`, `focus`),
//!   `gradient`, `font` (families plus `body`, `heading`, `mono`), `size`
//!   (font sizes, fluid ones as `clamp()`, plus `base` and `h1`–`h6`),
//!   `space` (spacing sizes or the expanded scale, plus `gutter` and `gap`),
//!   `layout` (`content`, `wide`), `shadow`, `radius`, `custom`, and the
//!   editor's `breakpoint`s.
//! - **CSS** for `styles`: the root on `body`, elements (`a`, headings,
//!   buttons, captions), and the blocks that have a converted counterpart.
//!   Preset references (`var:preset|color|base`,
//!   `var(--wp--preset--color--base)`) become token variables; a value that
//!   could escape a declaration, loads a URL, or names a variable the tokens
//!   don't define is dropped and reported.
//! - **Font faces** to copy (their licence is checked by the caller).
//! - Every key that wasn't mapped, by its JSON path.

use std::collections::BTreeSet;
use std::fmt::Write;

use serde_json::{Map, Value as Json, json};

/// A `@font-face` the theme declares.
#[derive(Debug, Clone, PartialEq)]
pub struct FontFace {
    pub family: String,
    /// The family's token slug.
    pub slug: String,
    /// Relative to the theme (`assets/fonts/manrope/Manrope.woff2`).
    pub src: String,
    pub weight: String,
    pub style: String,
}

#[derive(Debug, Clone, Default)]
pub struct Converted {
    pub tokens: Json,
    pub css: String,
    pub fonts: Vec<FontFace>,
    /// Paths of keys that weren't mapped, with why.
    pub unmapped: Vec<String>,
    /// Token entries mapped (palette colours, sizes, families, …).
    pub mapped: usize,
}

/// Deep-merges `over` into `base`: objects merge, anything else replaces.
pub fn merge(base: &mut Json, over: &Json) {
    match (base, over) {
        (Json::Object(b), Json::Object(o)) => {
            for (k, v) in o {
                merge(b.entry(k.clone()).or_insert(Json::Null), v);
            }
        }
        (b, o) => *b = o.clone(),
    }
}

/// `fontSize` → `font-size`; `lineHeight` → `line-height`.
fn kebab(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn slug_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The token group of a preset kind.
fn group_of(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "color" => "color",
        "font-size" => "size",
        "spacing" => "space",
        "font-family" => "font",
        "gradient" => "gradient",
        "shadow" => "shadow",
        _ => return None,
    })
}

/// A value from `theme.json` as CSS over the tokens, or `None` when it can't
/// be used safely.
pub fn css_value(v: &str) -> Option<String> {
    let v = v.trim();
    if let Some(rest) = v.strip_prefix("var:preset|") {
        let (kind, slug) = rest.split_once('|')?;
        let group = group_of(kind)?;
        return slug_ok(slug).then(|| format!("var(--{group}-{slug})"));
    }
    if let Some(rest) = v.strip_prefix("var:custom|") {
        let parts: Vec<String> = rest.split('|').map(kebab).collect();
        return parts
            .iter()
            .all(|p| slug_ok(p))
            .then(|| format!("var(--custom-{})", parts.join("-")));
    }
    if v.is_empty()
        || v.chars().any(|c| ";{}<>\\@".contains(c) || c.is_control())
        || !functions_allowed(v)
    {
        return None;
    }
    let mut out = v.to_string();
    for (from, to) in [
        ("--wp--preset--color--", "--color-"),
        ("--wp--preset--font-size--", "--size-"),
        ("--wp--preset--spacing--", "--space-"),
        ("--wp--preset--font-family--", "--font-"),
        ("--wp--preset--gradient--", "--gradient-"),
        ("--wp--preset--shadow--", "--shadow-"),
    ] {
        out = out.replace(from, to);
    }
    // `--wp--custom--line-height--body` → `--custom-line-height-body`.
    while let Some(i) = out.find("--wp--custom--") {
        let rest = &out[i + 14..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(rest.len());
        let name = rest[..end].replace("--", "-");
        out = format!("{}--custom-{name}{}", &out[..i], &rest[end..]);
    }
    if out.contains("--wp--") {
        return None;
    }
    Some(out)
}

/// CSS functions a converted value may call: arithmetic, variables, colours
/// and gradients. Anything else (`url()`, `image-set()`, `src()`, …) could
/// load a resource and is refused.
const CSS_FUNCTIONS: &[&str] = &[
    "calc",
    "clamp",
    "min",
    "max",
    "var",
    "color-mix",
    "rgb",
    "rgba",
    "hsl",
    "hsla",
    "linear-gradient",
    "radial-gradient",
    "conic-gradient",
    "repeating-linear-gradient",
    "repeating-radial-gradient",
    "cubic-bezier",
];

/// Whether every `name(` in `v` is an allowed function.
fn functions_allowed(v: &str) -> bool {
    let lower = v.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b != b'(' {
            continue;
        }
        let start = lower[..i]
            .char_indices()
            .rev()
            .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '-' || *c == '_'))
            .map_or(0, |(p, c)| p + c.len_utf8());
        let name = &lower[start..i];
        if !CSS_FUNCTIONS.contains(&name) {
            return false;
        }
    }
    true
}

/// `clamp()` for a fluid font size between `min` and `max` (both `rem` or
/// both `px`), growing from a 320px to a 1600px viewport, as WordPress does.
fn fluid(min: &str, max: &str) -> Option<String> {
    let split = |s: &str| -> Option<(f64, String)> {
        let at = s.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
        Some((s[..at].parse().ok()?, s[at..].to_string()))
    };
    let (a, ua) = split(min.trim())?;
    let (b, ub) = split(max.trim())?;
    if ua != ub {
        return None;
    }
    let diff = b - a;
    let span = match ua.as_str() {
        "rem" | "em" => "(100vw - 20rem) / 80",
        "px" => "(100vw - 320px) / 1280",
        _ => return None,
    };
    let fmt = |n: f64| {
        let s = format!("{n:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    Some(format!(
        "clamp({min}, calc({min} + {} * {span}), {max})",
        fmt(diff),
        min = min.trim(),
        max = max.trim()
    ))
}

/// The expanded `spacingScale`: slugs 20, 30, … with the medium step at 50.
fn spacing_scale(scale: &Json) -> Vec<(String, String)> {
    let steps = scale
        .get("steps")
        .and_then(Json::as_i64)
        .unwrap_or(7)
        .clamp(1, 10);
    let medium = scale
        .get("mediumStep")
        .and_then(Json::as_f64)
        .unwrap_or(1.5);
    let inc = scale.get("increment").and_then(Json::as_f64).unwrap_or(1.5);
    // Untrusted (theme.json): only real CSS length units.
    let unit = match scale.get("unit").and_then(Json::as_str).unwrap_or("rem") {
        u @ ("rem" | "em" | "px" | "vw" | "vh" | "%") => u,
        _ => "rem",
    };
    let mul = scale.get("operator").and_then(Json::as_str) == Some("*");
    let mid = steps / 2;
    (0..steps)
        .map(|i| {
            let k = (i - mid) as i32;
            let v = if mul {
                medium * inc.powi(k)
            } else {
                medium + inc * f64::from(k)
            };
            let v = (v * 1000.0).round() / 1000.0;
            (((i + 2) * 10).to_string(), format!("{v}{unit}"))
        })
        .collect()
}

struct Ctx<'a> {
    unmapped: &'a mut Vec<String>,
}

/// Converts a merged `theme.json` (`settings`, `styles`).
pub fn convert(theme_json: &Json) -> Converted {
    let mut unmapped = Vec::new();
    let mut mapped = 0;
    let settings = &theme_json["settings"];
    let styles = &theme_json["styles"];

    let mut palette = Map::new();
    for c in settings["color"]["palette"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let (Some(slug), Some(color)) = (c["slug"].as_str(), c["color"].as_str()) else {
            continue;
        };
        match css_value(color) {
            Some(v) if slug_ok(slug) => {
                palette.insert(slug.to_string(), Json::from(v));
                mapped += 1;
            }
            _ => unmapped.push(format!(
                "settings.color.palette.{slug}: unusable value {color:?}"
            )),
        }
    }
    let mut gradient = Map::new();
    for g in settings["color"]["gradients"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let (Some(slug), Some(v)) = (
            g["slug"].as_str(),
            g["gradient"].as_str().and_then(css_value),
        ) && slug_ok(slug)
        {
            gradient.insert(slug.to_string(), Json::from(v));
            mapped += 1;
        }
    }
    if settings["color"]["duotone"]
        .as_array()
        .is_some_and(|d| !d.is_empty())
    {
        unmapped.push("settings.color.duotone: duotone filters aren't converted".into());
    }

    let mut font = Map::new();
    let mut fonts = Vec::new();
    for f in settings["typography"]["fontFamilies"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let (Some(slug), Some(family)) = (f["slug"].as_str(), f["fontFamily"].as_str()) else {
            continue;
        };
        let Some(v) = css_value(family).filter(|_| slug_ok(slug)) else {
            unmapped.push(format!("settings.typography.fontFamilies.{slug}: unusable"));
            continue;
        };
        font.insert(slug.to_string(), Json::from(v));
        mapped += 1;
        for face in f["fontFace"].as_array().into_iter().flatten() {
            for src in face["src"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Json::as_str)
            {
                match src.strip_prefix("file:./") {
                    Some(rel) if !rel.contains("..") => fonts.push(FontFace {
                        family: face["fontFamily"].as_str().unwrap_or(family).trim_matches('"').to_string(),
                        slug: slug.to_string(),
                        src: rel.to_string(),
                        weight: face["fontWeight"].as_str().unwrap_or("400").to_string(),
                        style: face["fontStyle"].as_str().unwrap_or("normal").to_string(),
                    }),
                    _ => unmapped.push(format!(
                        "settings.typography.fontFamilies.{slug}: font source {src:?} isn't a theme file (remote fonts are never hot-linked)"
                    )),
                }
            }
        }
    }

    let fluid_on = settings["typography"]["fluid"].as_bool().unwrap_or(false)
        || settings["typography"]["fluid"].is_object();
    let mut size = Map::new();
    for s in settings["typography"]["fontSizes"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let (Some(slug), Some(value)) = (s["slug"].as_str(), s["size"].as_str()) else {
            continue;
        };
        let v = match (&s["fluid"], fluid_on) {
            (Json::Object(f), true) => match (
                f.get("min").and_then(Json::as_str),
                f.get("max").and_then(Json::as_str),
            ) {
                (Some(min), Some(max)) => fluid(min, max),
                _ => css_value(value),
            },
            _ => css_value(value),
        };
        match v {
            Some(v) if slug_ok(slug) => {
                size.insert(slug.to_string(), Json::from(v));
                mapped += 1;
            }
            _ => unmapped.push(format!("settings.typography.fontSizes.{slug}: unusable")),
        }
    }

    let mut space = Map::new();
    let sizes = settings["spacing"]["spacingSizes"].as_array();
    if let Some(list) = sizes.filter(|l| !l.is_empty()) {
        for s in list {
            if let (Some(slug), Some(v)) =
                (s["slug"].as_str(), s["size"].as_str().and_then(css_value))
                && slug_ok(slug)
            {
                space.insert(slug.to_string(), Json::from(v));
                mapped += 1;
            }
        }
    } else if settings["spacing"]["spacingScale"].is_object() {
        for (slug, v) in spacing_scale(&settings["spacing"]["spacingScale"]) {
            space.insert(slug, Json::from(v));
            mapped += 1;
        }
    }

    let mut shadow = Map::new();
    for s in settings["shadow"]["presets"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let (Some(slug), Some(v)) =
            (s["slug"].as_str(), s["shadow"].as_str().and_then(css_value))
            && slug_ok(slug)
        {
            shadow.insert(slug.to_string(), Json::from(v));
            mapped += 1;
        }
    }

    let mut layout = Map::new();
    for (key, name) in [("contentSize", "content"), ("wideSize", "wide")] {
        if let Some(v) = settings["layout"][key].as_str().and_then(css_value) {
            layout.insert(name.into(), Json::from(v));
            mapped += 1;
        }
    }
    layout.entry("content").or_insert(json!("40rem"));
    layout.entry("wide").or_insert(json!("75rem"));

    let mut custom = Map::new();
    flatten_custom(&settings["custom"], "", &mut custom);
    mapped += custom.len();

    for key in settings.as_object().into_iter().flatten().map(|(k, _)| k) {
        if ![
            "color",
            "typography",
            "spacing",
            "layout",
            "shadow",
            "custom",
            "appearanceTools",
            "useRootPaddingAwareAlignments",
            "border",
            "dimensions",
        ]
        .contains(&key.as_str())
        {
            unmapped.push(format!("settings.{key}: not converted"));
        }
    }

    // Roles the converted-section library styles with.
    let resolve = |v: &Json| v.as_str().and_then(css_value);
    let bg = resolve(&styles["color"]["background"])
        .or_else(|| {
            palette
                .values()
                .next()
                .and_then(|v| v.as_str().map(str::to_string))
        })
        .unwrap_or_else(|| "#ffffff".into());
    let text = resolve(&styles["color"]["text"]).unwrap_or_else(|| "#1f2328".into());
    let accent = resolve(&styles["elements"]["link"]["color"]["text"])
        .filter(|v| v != "currentColor" && v != "inherit")
        .unwrap_or_else(|| text.clone());
    let mut light = palette.clone();
    for (role, value) in [
        ("bg", bg.clone()),
        ("text", text.clone()),
        ("accent", accent.clone()),
        (
            "muted",
            "color-mix(in srgb, var(--color-text) 70%, var(--color-bg))".to_string(),
        ),
        (
            "border",
            "color-mix(in srgb, var(--color-text) 20%, var(--color-bg))".to_string(),
        ),
        (
            "surface",
            "color-mix(in srgb, var(--color-text) 4%, var(--color-bg))".to_string(),
        ),
        ("focus", accent.clone()),
    ] {
        light.entry(role).or_insert(Json::from(value));
    }

    font.entry("body").or_insert(Json::from(
        resolve(&styles["typography"]["fontFamily"])
            .unwrap_or_else(|| "system-ui, -apple-system, \"Segoe UI\", Roboto, sans-serif".into()),
    ));
    let heading_font = resolve(&styles["elements"]["heading"]["typography"]["fontFamily"])
        .unwrap_or_else(|| "var(--font-body)".into());
    font.entry("heading").or_insert(Json::from(heading_font));
    let mono = if font.contains_key("fira-code") {
        "var(--font-fira-code)"
    } else {
        "ui-monospace, SFMono-Regular, Menlo, monospace"
    };
    font.entry("mono").or_insert(Json::from(mono));

    size.entry("base").or_insert(Json::from(
        resolve(&styles["typography"]["fontSize"]).unwrap_or_else(|| "1.125rem".into()),
    ));
    for (h, default) in [
        ("h1", "2.5rem"),
        ("h2", "2rem"),
        ("h3", "1.5rem"),
        ("h4", "1.25rem"),
        ("h5", "1rem"),
        ("h6", "0.875rem"),
    ] {
        let v = resolve(&styles["elements"][h]["typography"]["fontSize"])
            .unwrap_or_else(|| default.into());
        size.entry(h).or_insert(Json::from(v));
    }
    size.entry("small").or_insert(json!("0.875rem"));

    let gutter = resolve(&styles["spacing"]["padding"]["left"]).unwrap_or_else(|| "1.5rem".into());
    space.entry("gutter").or_insert(Json::from(gutter));
    let gap = resolve(&styles["spacing"]["blockGap"]).unwrap_or_else(|| "1.5rem".into());
    space.entry("gap").or_insert(Json::from(gap));

    let mut radius = Map::new();
    if let Some(r) = settings["border"]["radiusSizes"].as_array() {
        for s in r {
            if let (Some(slug), Some(v)) =
                (s["slug"].as_str(), s["size"].as_str().and_then(css_value))
                && slug_ok(slug)
            {
                radius.insert(slug.to_string(), Json::from(v));
                mapped += 1;
            }
        }
    }
    radius.entry("sm").or_insert(json!("4px"));
    radius.entry("md").or_insert(json!("8px"));

    let line_height = resolve(&styles["typography"]["lineHeight"]).unwrap_or_else(|| "1.6".into());

    let mut tokens = Map::new();
    tokens.insert("color".into(), json!({ "light": light }));
    if !gradient.is_empty() {
        tokens.insert("gradient".into(), Json::Object(gradient));
    }
    tokens.insert("font".into(), Json::Object(font));
    tokens.insert("size".into(), Json::Object(size));
    tokens.insert("space".into(), Json::Object(space));
    tokens.insert("layout".into(), Json::Object(layout));
    if !shadow.is_empty() {
        tokens.insert("shadow".into(), Json::Object(shadow));
    }
    tokens.insert("radius".into(), Json::Object(radius));
    if !custom.is_empty() {
        tokens.insert("custom".into(), Json::Object(custom));
    }
    tokens.insert(
        "breakpoint".into(),
        json!({ "md": "768px", "lg": "1280px" }),
    );
    tokens.insert("line-height".into(), Json::from(line_height));
    let tokens = Json::Object(tokens);

    // CSS from `styles`, keeping only variables the tokens define.
    let names = cms_theme::tokens::variable_names(&tokens).unwrap_or_default();
    let mut css = String::new();
    let mut cx = Ctx {
        unmapped: &mut unmapped,
    };
    rule(&mut css, "body", styles, "styles", &names, &mut cx, true);
    for (name, el) in styles["elements"].as_object().into_iter().flatten() {
        let sel = match name.as_str() {
            "link" => "a",
            "heading" => "h1, h2, h3, h4, h5, h6",
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => name.as_str(),
            "button" => ".button, button[type=\"submit\"]",
            "caption" => "figcaption",
            "cite" => "cite",
            other => {
                cx.unmapped
                    .push(format!("styles.elements.{other}: no counterpart"));
                continue;
            }
        };
        rule(
            &mut css,
            sel,
            el,
            &format!("styles.elements.{name}"),
            &names,
            &mut cx,
            false,
        );
    }
    for (name, block) in styles["blocks"].as_object().into_iter().flatten() {
        match block_selector(name) {
            Some(sel) => rule(
                &mut css,
                sel,
                block,
                &format!("styles.blocks.{name}"),
                &names,
                &mut cx,
                false,
            ),
            None => cx
                .unmapped
                .push(format!("styles.blocks.{name}: no converted counterpart")),
        }
    }
    for key in styles.as_object().into_iter().flatten().map(|(k, _)| k) {
        if ![
            "color",
            "typography",
            "spacing",
            "elements",
            "blocks",
            "border",
            "dimensions",
            "shadow",
            "outline",
            "css",
        ]
        .contains(&key.as_str())
        {
            unmapped.push(format!("styles.{key}: not converted"));
        }
    }

    Converted {
        tokens,
        css,
        fonts,
        unmapped,
        mapped,
    }
}

fn flatten_custom(v: &Json, prefix: &str, out: &mut Map<String, Json>) {
    match v {
        Json::Object(map) => {
            for (k, v) in map {
                let key = if prefix.is_empty() {
                    kebab(k)
                } else {
                    format!("{prefix}-{}", kebab(k))
                };
                flatten_custom(v, &key, out);
            }
        }
        Json::String(s) => {
            if let Some(v) = css_value(s)
                && slug_ok(prefix)
            {
                out.insert(prefix.to_string(), Json::from(v));
            }
        }
        Json::Number(n) if slug_ok(prefix) => {
            out.insert(prefix.to_string(), Json::from(n.to_string()));
        }
        _ => {}
    }
}

/// The converted counterpart of a block's styles.
pub fn block_selector(name: &str) -> Option<&'static str> {
    Some(match name {
        "core/site-title" => ".site-title",
        "core/site-tagline" => ".site-tagline",
        "core/navigation" => ".t-nav",
        "core/post-title" => ".wp-post-title",
        "core/post-date" => ".wp-post-date",
        "core/post-terms" => ".wp-post-terms",
        "core/query-pagination" => ".wp-pagination",
        "core/search" => ".t-search",
        "core/separator" => ".t-separator",
        "core/quote" => ".t-quote, .prose blockquote",
        "core/code" => ".prose pre",
        "core/list" => ".t-list, .prose ul, .prose ol",
        "core/button" => ".button",
        "core/buttons" => ".t-buttons",
        "core/columns" => ".t-columns",
        "core/term-description" => ".wp-term-description",
        "core/post-navigation-link" => ".wp-post-navigation a",
        "core/heading" => ".t-heading",
        "core/paragraph" => ".t-p",
        "core/image" => ".t-image",
        _ => return None,
    })
}

/// Writes `selector { … }` for the style object `s` (and its `:hover`,
/// `:focus`, `elements` and `variations`).
fn rule(
    css: &mut String,
    selector: &str,
    s: &Json,
    path: &str,
    names: &BTreeSet<String>,
    cx: &mut Ctx<'_>,
    root: bool,
) {
    let mut decls: Vec<(String, String)> = Vec::new();
    let mut push = |prop: &str, v: &Json, key: &str, cx: &mut Ctx<'_>| {
        let Some(raw) = v
            .as_str()
            .map(str::to_string)
            .or_else(|| v.as_f64().map(|n| n.to_string()))
        else {
            return;
        };
        match css_value(&raw) {
            Some(value) if vars_known(&value, names) => decls.push((prop.to_string(), value)),
            _ => cx.unmapped.push(format!("{path}.{key}: {raw:?} dropped")),
        }
    };
    let obj = s.as_object();
    for (group, map) in obj.into_iter().flatten() {
        match group.as_str() {
            "color" => {
                for (k, v) in map.as_object().into_iter().flatten() {
                    match k.as_str() {
                        "text" => push("color", v, "color.text", cx),
                        "background" => push("background-color", v, "color.background", cx),
                        "gradient" => push("background-image", v, "color.gradient", cx),
                        other => cx
                            .unmapped
                            .push(format!("{path}.color.{other}: not converted")),
                    }
                }
            }
            "typography" => {
                for (k, v) in map.as_object().into_iter().flatten() {
                    let prop = match k.as_str() {
                        "fontFamily" | "fontSize" | "fontWeight" | "fontStyle" | "lineHeight"
                        | "letterSpacing" | "textTransform" | "textDecoration" => kebab(k),
                        other => {
                            cx.unmapped
                                .push(format!("{path}.typography.{other}: not converted"));
                            continue;
                        }
                    };
                    push(&prop, v, &format!("typography.{k}"), cx);
                }
            }
            "spacing" => {
                for (k, v) in map.as_object().into_iter().flatten() {
                    match (k.as_str(), v) {
                        ("padding" | "margin", Json::Object(sides)) => {
                            for (side, sv) in sides {
                                if ["top", "right", "bottom", "left"].contains(&side.as_str()) {
                                    push(
                                        &format!("{k}-{side}"),
                                        sv,
                                        &format!("spacing.{k}.{side}"),
                                        cx,
                                    );
                                }
                            }
                        }
                        ("padding" | "margin", v) => push(k, v, &format!("spacing.{k}"), cx),
                        ("blockGap", v) if !root => push("gap", v, "spacing.blockGap", cx),
                        ("blockGap", _) => {}
                        (other, _) => cx
                            .unmapped
                            .push(format!("{path}.spacing.{other}: not converted")),
                    }
                }
            }
            "border" => {
                for (k, v) in map.as_object().into_iter().flatten() {
                    match (k.as_str(), v) {
                        ("radius", Json::Object(_)) => cx.unmapped.push(format!(
                            "{path}.border.radius: per-corner radii not converted"
                        )),
                        ("radius" | "width" | "style" | "color", v) => {
                            push(&format!("border-{k}"), v, &format!("border.{k}"), cx)
                        }
                        (other, _) => cx
                            .unmapped
                            .push(format!("{path}.border.{other}: not converted")),
                    }
                }
            }
            "outline" => {
                for (k, v) in map.as_object().into_iter().flatten() {
                    push(&format!("outline-{k}"), v, &format!("outline.{k}"), cx);
                }
            }
            "shadow" => push("box-shadow", map, "shadow", cx),
            "dimensions" => {
                if let Some(v) = map.get("minHeight") {
                    push("min-height", v, "dimensions.minHeight", cx);
                }
            }
            ":hover" | ":focus" | ":active" | ":visited" | ":focus-visible" => {
                let sel = selector
                    .split(", ")
                    .map(|s| format!("{s}{group}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                rule(css, &sel, map, &format!("{path}.{group}"), names, cx, false);
            }
            "elements" => {
                for (el, es) in map.as_object().into_iter().flatten() {
                    let child = match el.as_str() {
                        "link" => "a",
                        "heading" => "h1, h2, h3",
                        "button" => ".button",
                        _ => {
                            cx.unmapped
                                .push(format!("{path}.elements.{el}: not converted"));
                            continue;
                        }
                    };
                    let sel = selector
                        .split(", ")
                        .map(|s| format!("{s} {child}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    rule(
                        css,
                        &sel,
                        es,
                        &format!("{path}.elements.{el}"),
                        names,
                        cx,
                        false,
                    );
                }
            }
            "variations" => {
                for (name, vs) in map.as_object().into_iter().flatten() {
                    if slug_ok(name) {
                        let sel = selector
                            .split(", ")
                            .map(|s| format!("{s}.is-style-{name}"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        rule(
                            css,
                            &sel,
                            vs,
                            &format!("{path}.variations.{name}"),
                            names,
                            cx,
                            false,
                        );
                    }
                }
            }
            "css" => cx
                .unmapped
                .push(format!("{path}.css: custom CSS isn't copied")),
            // Handled by the caller.
            "blocks" if root => {}
            other => cx.unmapped.push(format!("{path}.{other}: not converted")),
        }
    }
    if !decls.is_empty() {
        let _ = write!(css, "{selector} {{");
        for (p, v) in decls {
            let _ = write!(css, " {p}: {v};");
        }
        css.push_str(" }\n");
    }
}

/// Whether every `var(--x)` in `value` is a token.
fn vars_known(value: &str, names: &BTreeSet<String>) -> bool {
    let mut rest = value;
    while let Some(i) = rest.find("var(--") {
        let after = &rest[i + 6..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(after.len());
        if !names.contains(&after[..end]) {
            return false;
        }
        rest = &after[end..];
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_references_become_tokens() {
        assert_eq!(
            css_value("var:preset|color|accent-1").as_deref(),
            Some("var(--color-accent-1)")
        );
        assert_eq!(
            css_value("var:preset|spacing|50").as_deref(),
            Some("var(--space-50)")
        );
        assert_eq!(
            css_value("color-mix(in srgb, var(--wp--preset--color--contrast) 85%, transparent)")
                .as_deref(),
            Some("color-mix(in srgb, var(--color-contrast) 85%, transparent)")
        );
        assert_eq!(
            css_value("var(--wp--custom--line-height--body)").as_deref(),
            Some("var(--custom-line-height-body)")
        );
        assert_eq!(
            css_value("var:custom|lineHeight|body").as_deref(),
            Some("var(--custom-line-height-body)")
        );
        for bad in [
            "red; } body { x",
            "url(https://evil.example/x.png)",
            "var(--wp--style--x)",
            "</style>",
        ] {
            assert!(css_value(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn allowed_functions_pass() {
        for ok in [
            "clamp(30px, 5vw, 50px)",
            "calc(1rem - 1px)",
            "color-mix(in srgb, currentColor 20%, transparent)",
            "linear-gradient(135deg, rgb(1, 2, 3) 0%, hsl(10 20% 30%) 100%)",
            "\"Fira Code\", monospace",
            "\"Noto Sans 日本\", sans-serif",
        ] {
            assert!(css_value(ok).is_some(), "{ok}");
        }
        // Multi-byte text before a parenthesis doesn't panic, and is refused.
        assert!(css_value("日本(1)").is_none());
    }

    #[test]
    fn fluid_sizes_clamp() {
        assert_eq!(
            fluid("1rem", "1.125rem").unwrap(),
            "clamp(1rem, calc(1rem + 0.125 * (100vw - 20rem) / 80), 1.125rem)"
        );
        assert_eq!(
            fluid("16px", "20px").unwrap(),
            "clamp(16px, calc(16px + 4 * (100vw - 320px) / 1280), 20px)"
        );
        assert!(fluid("1rem", "20px").is_none());
    }

    #[test]
    fn a_spacing_scale_expands() {
        let steps = spacing_scale(
            &json!({"operator": "*", "increment": 1.5, "steps": 7, "mediumStep": 1.5, "unit": "rem"}),
        );
        assert_eq!(steps[0].0, "20");
        assert_eq!(steps[3], ("50".to_string(), "1.5rem".to_string()));
        assert_eq!(steps[4], ("60".to_string(), "2.25rem".to_string()));
        // A unit that isn't one falls back to rem.
        let odd = spacing_scale(&json!({"unit": "rem; } body { color: red", "steps": 1}));
        assert_eq!(odd[0].1, "1.5rem");
    }

    #[test]
    fn merge_replaces_lists_and_merges_objects() {
        let mut base =
            json!({"settings": {"color": {"palette": [1, 2]}, "layout": {"contentSize": "600px"}}});
        merge(
            &mut base,
            &json!({"settings": {"color": {"palette": [3]}, "layout": {"wideSize": "1200px"}}}),
        );
        assert_eq!(
            base,
            json!({"settings": {"color": {"palette": [3]}, "layout": {"contentSize": "600px", "wideSize": "1200px"}}})
        );
    }
}
