//! `overrides.json`: the visual editor's scoped style overrides (E16a-02,
//! `docs/module-theme-formats.md` §4.6).
//!
//! ```json
//! { "format": 1,
//!   "overrides": {
//!     "home/hero":      { "base": { "padding-block": "{space.5}" }, "md": { "text-align": "center" } },
//!     "part/footer/a":  { "base": { "color": "{color.muted}" } } } }
//! ```
//!
//! Keys are `data-cms-id`s, then breakpoints (`base`, or a `breakpoint` token
//! such as `md`), then properties from an allow-list. A value is a token
//! reference (`{group.key}` → `var(--group-key)`) or a bounded literal;
//! colours, font families and shadows must be tokens, so the contrast check
//! still sees every colour. Everything compiles to `:root [data-cms-id="…"]`
//! rules (one class-and-attribute specificity, so an override beats the
//! theme's own single-class rules) appended to the hashed stylesheet, with
//! `@media (min-width: …)` for breakpoints, mobile-first.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The file, as stored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverridesFile {
    pub format: u32,
    /// id → breakpoint → property → value.
    #[serde(default)]
    pub overrides: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
}

/// What a property's value may be.
#[derive(Clone, Copy)]
enum Kind {
    /// A token or a length (`auto` too, for margins).
    Length,
    /// A colour token.
    Color,
    /// A token from one group only (font families, shadows).
    TokenOnly(&'static str),
    /// A token or a unitless number in a range.
    Number(f64, f64),
    /// One of these words.
    Keyword(&'static [&'static str]),
}

/// The properties the Style tab may set, and what each takes.
const PROPERTIES: &[(&str, Kind)] = &[
    ("padding-block", Kind::Length),
    ("padding-inline", Kind::Length),
    ("margin-block", Kind::Length),
    ("margin-inline", Kind::Length),
    ("gap", Kind::Length),
    ("max-width", Kind::Length),
    ("font-size", Kind::Length),
    ("letter-spacing", Kind::Length),
    ("border-width", Kind::Length),
    ("border-radius", Kind::Length),
    ("color", Kind::Color),
    ("background-color", Kind::Color),
    ("border-color", Kind::Color),
    ("font-family", Kind::TokenOnly("font")),
    ("box-shadow", Kind::TokenOnly("shadow")),
    ("font-weight", Kind::Number(100.0, 900.0)),
    ("line-height", Kind::Number(0.8, 3.0)),
    (
        "text-align",
        Kind::Keyword(&["start", "center", "end", "left", "right", "justify"]),
    ),
    (
        "text-transform",
        Kind::Keyword(&["none", "uppercase", "lowercase", "capitalize"]),
    ),
    (
        "border-style",
        Kind::Keyword(&["none", "solid", "dashed", "dotted"]),
    ),
    (
        "display",
        Kind::Keyword(&["none", "block", "flex", "grid", "inline-block"]),
    ),
];

/// Property names the Style tab offers, in a stable order.
pub fn properties() -> impl Iterator<Item = &'static str> {
    PROPERTIES.iter().map(|(name, _)| *name)
}

/// The theme's breakpoints from its `breakpoint` tokens, narrowest first:
/// `[("md", "768px"), ("lg", "1280px")]`.
pub fn breakpoints(tokens: &Value) -> Result<Vec<(String, String)>, String> {
    let Some(group) = tokens.get("breakpoint") else {
        return Ok(Vec::new());
    };
    let map = group
        .as_object()
        .ok_or("tokens.json: `breakpoint` must be an object")?;
    let mut out = Vec::new();
    for (name, v) in map {
        let v = v
            .as_str()
            .ok_or_else(|| format!("tokens.json: breakpoint {name}: expected a length"))?;
        let px = width_px(v).ok_or_else(|| {
            format!("tokens.json: breakpoint {name}: {v:?} isn't a px, rem or em width")
        })?;
        if name == "base" {
            return Err("tokens.json: `base` is reserved; it means no breakpoint".into());
        }
        out.push((px, name.clone(), v.to_string()));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out.into_iter().map(|(_, n, v)| (n, v)).collect())
}

/// A breakpoint width in px (rem and em at 16px), for ordering.
fn width_px(v: &str) -> Option<f64> {
    let (n, unit) = split_unit(v)?;
    let scale = match unit {
        "px" => 1.0,
        "rem" | "em" => 16.0,
        _ => return None,
    };
    (n > 0.0).then_some(n * scale)
}

fn split_unit(v: &str) -> Option<(f64, &str)> {
    let at = v.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))?;
    let (n, unit) = v.split_at(at);
    Some((n.parse().ok()?, unit))
}

/// Parses `overrides.json`.
pub fn parse(src: &str) -> Result<OverridesFile, String> {
    let file: OverridesFile = serde_json::from_str(src).map_err(|e| e.to_string())?;
    if file.format != 1 {
        return Err(format!("format {} isn't supported (use 1)", file.format));
    }
    Ok(file)
}

/// Whether `id` looks like a `data-cms-id` (it goes inside a CSS string).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
}

/// Checks every override and compiles them to CSS. `tokens` are the theme's
/// variable names (`space-4`, `color-accent`); `breakpoints` come from
/// [`breakpoints`]. Errors name the id, breakpoint and property.
pub fn compile(
    file: &OverridesFile,
    tokens: &BTreeSet<String>,
    breakpoints: &[(String, String)],
) -> Result<String, String> {
    // base first, then each breakpoint in width order.
    let mut rules: Vec<(Option<&str>, String)> = vec![(None, String::new())];
    for (_, width) in breakpoints {
        rules.push((Some(width.as_str()), String::new()));
    }
    for (id, by_breakpoint) in &file.overrides {
        if !valid_id(id) {
            return Err(format!("{id:?} isn't a data-cms-id"));
        }
        for (bp, props) in by_breakpoint {
            let slot = if bp == "base" {
                0
            } else {
                1 + breakpoints
                    .iter()
                    .position(|(name, _)| name == bp)
                    .ok_or_else(|| {
                        format!("{id} {bp}: there's no breakpoint {bp:?} in tokens.json")
                    })?
            };
            if props.is_empty() {
                continue;
            }
            let mut decls = String::new();
            for (prop, value) in props {
                let css =
                    value_css(prop, value, tokens).map_err(|e| format!("{id} {bp} {prop}: {e}"))?;
                let _ = write!(decls, "{prop}: {css}; ");
            }
            let _ = writeln!(rules[slot].1, ":root [data-cms-id=\"{id}\"] {{ {}}}", decls);
        }
    }
    let mut css = String::new();
    for (width, body) in rules {
        if body.is_empty() {
            continue;
        }
        match width {
            None => css.push_str(&body),
            Some(w) => {
                let _ = write!(css, "@media (min-width: {w}) {{\n{body}}}\n");
            }
        }
    }
    if !css.is_empty() {
        css.insert_str(0, "/* overrides.json */\n");
    }
    Ok(css)
}

/// One value as CSS, or why it isn't allowed.
fn value_css(prop: &str, value: &str, tokens: &BTreeSet<String>) -> Result<String, String> {
    let kind = PROPERTIES
        .iter()
        .find(|(name, _)| *name == prop)
        .map(|(_, k)| *k)
        .ok_or("this property can't be overridden")?;
    let v = value.trim();
    if let Some(reference) = v.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
        let name = token_var(reference, tokens)?;
        match kind {
            Kind::Color if !reference.starts_with("color.") => {
                return Err(format!("{v} isn't a colour token"));
            }
            Kind::TokenOnly(group) if !reference.starts_with(&format!("{group}.")) => {
                return Err(format!("use a {group} token"));
            }
            Kind::Keyword(_) => return Err("takes a keyword, not a token".into()),
            _ => {}
        }
        return Ok(format!("var(--{name})"));
    }
    match kind {
        Kind::Length => {
            if v == "0" || v == "auto" && prop.starts_with("margin") {
                return Ok(v.to_string());
            }
            let (n, unit) =
                split_unit(v).ok_or_else(|| format!("{v:?} isn't a length or a token"))?;
            let allowed = ["px", "rem", "em", "%", "ch", "vw", "vh"];
            if !allowed.contains(&unit) {
                return Err(format!("{v:?}: use px, rem, em, %, ch, vw or vh"));
            }
            if !n.is_finite() || n.abs() > 10_000.0 {
                return Err(format!("{v:?} is out of range"));
            }
            Ok(v.to_string())
        }
        Kind::Color => Err("colours must be colour tokens, e.g. {color.accent}".into()),
        Kind::TokenOnly(group) => Err(format!("use a {group} token")),
        Kind::Number(min, max) => {
            let n: f64 = v.parse().map_err(|_| format!("{v:?} isn't a number"))?;
            if !(min..=max).contains(&n) {
                return Err(format!("{v} is out of range ({min}–{max})"));
            }
            Ok(v.to_string())
        }
        Kind::Keyword(words) => {
            if words.contains(&v) {
                Ok(v.to_string())
            } else {
                Err(format!("{v:?} isn't one of {}", words.join(", ")))
            }
        }
    }
}

/// `space.4` → `space-4`, if the theme has that token.
fn token_var(reference: &str, tokens: &BTreeSet<String>) -> Result<String, String> {
    let ok = !reference.is_empty()
        && reference
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    let name = reference.replace('.', "-");
    if ok && tokens.contains(&name) {
        Ok(name)
    } else {
        Err(format!("unknown token {{{reference}}}"))
    }
}

/// The ids in `file` that aren't in `known` (orphaned: kept, reported).
/// Page sections (`page:…`) aren't known to a theme and are never orphans.
pub fn orphans(file: &OverridesFile, known: &BTreeSet<String>) -> Vec<String> {
    file.overrides
        .keys()
        .filter(|id| !id.starts_with("page:") && !known.contains(*id))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tokens() -> BTreeSet<String> {
        [
            "space-4",
            "color-accent",
            "color-muted",
            "font-ui",
            "radius-md",
            "size-h2",
        ]
        .map(String::from)
        .into()
    }

    fn bps() -> Vec<(String, String)> {
        breakpoints(&json!({"breakpoint": {"lg": "1280px", "md": "48rem"}})).unwrap()
    }

    fn file(v: Value) -> OverridesFile {
        serde_json::from_value(json!({"format": 1, "overrides": v})).unwrap()
    }

    #[test]
    fn breakpoints_sort_narrowest_first() {
        assert_eq!(
            bps(),
            [
                ("md".to_string(), "48rem".to_string()),
                ("lg".to_string(), "1280px".to_string())
            ]
        );
        assert!(breakpoints(&json!({"breakpoint": {"md": "wide"}})).is_err());
        assert!(breakpoints(&json!({"breakpoint": {"base": "1px"}})).is_err());
        assert!(breakpoints(&json!({})).unwrap().is_empty());
    }

    #[test]
    fn compiles_scoped_mobile_first_rules() {
        let css = compile(
            &file(json!({
                "home/hero": {
                    "base": {"padding-block": "{space.4}", "color": "{color.accent}"},
                    "lg": {"text-align": "center"},
                    "md": {"max-width": "40rem"}
                },
                "part/footer/a": {"base": {"font-family": "{font.ui}", "line-height": "1.4"}}
            })),
            &tokens(),
            &bps(),
        )
        .unwrap();
        let base = css.find(":root [data-cms-id=\"home/hero\"] { color: var(--color-accent); padding-block: var(--space-4); }").unwrap();
        let md = css.find("@media (min-width: 48rem) {\n:root [data-cms-id=\"home/hero\"] { max-width: 40rem; }").unwrap();
        let lg = css.find("@media (min-width: 1280px) {\n:root [data-cms-id=\"home/hero\"] { text-align: center; }").unwrap();
        assert!(base < md && md < lg, "{css}");
        assert!(css.contains(
            "[data-cms-id=\"part/footer/a\"] { font-family: var(--font-ui); line-height: 1.4; }"
        ));
        assert_eq!(compile(&file(json!({})), &tokens(), &bps()).unwrap(), "");
    }

    #[test]
    fn refuses_what_the_editor_may_not_write() {
        for (overrides, needle) in [
            (
                json!({"home/hero": {"base": {"position": "fixed"}}}),
                "can't be overridden",
            ),
            (
                json!({"home/hero": {"base": {"color": "#ff0000"}}}),
                "colour tokens",
            ),
            (
                json!({"home/hero": {"base": {"color": "{space.4}"}}}),
                "isn't a colour token",
            ),
            (
                json!({"home/hero": {"base": {"padding-block": "{space.99}"}}}),
                "unknown token",
            ),
            (
                json!({"home/hero": {"base": {"padding-block": "1rem; color: red"}}}),
                "use px",
            ),
            (
                json!({"home/hero": {"base": {"max-width": "url(x)"}}}),
                "isn't a length",
            ),
            (
                json!({"home/hero": {"base": {"margin-block": "10furlongs"}}}),
                "use px",
            ),
            (
                json!({"home/hero": {"base": {"font-weight": "1000"}}}),
                "out of range",
            ),
            (
                json!({"home/hero": {"base": {"display": "contents"}}}),
                "isn't one of",
            ),
            (
                json!({"home/hero": {"base": {"font-family": "Comic Sans"}}}),
                "font token",
            ),
            (
                json!({"home/hero": {"xl": {"gap": "1rem"}}}),
                "no breakpoint \"xl\"",
            ),
            (
                json!({"a\"] body {": {"base": {"gap": "1rem"}}}),
                "isn't a data-cms-id",
            ),
        ] {
            let err = compile(&file(overrides.clone()), &tokens(), &bps()).unwrap_err();
            assert!(err.contains(needle), "{overrides}: {err}");
        }
        assert!(parse(r#"{"format": 2, "overrides": {}}"#).is_err());
        assert!(parse(r#"{"format": 1, "overrides": {}, "extra": 1}"#).is_err());
        assert_eq!(
            compile(
                &file(json!({"home/hero": {"base": {"margin-inline": "auto"}}})),
                &tokens(),
                &bps()
            )
            .unwrap(),
            "/* overrides.json */\n:root [data-cms-id=\"home/hero\"] { margin-inline: auto; }\n"
        );
    }

    #[test]
    fn orphans_are_reported_not_dropped() {
        let f = file(json!({
            "home/hero": {"base": {"gap": "1rem"}},
            "home/gone": {"base": {"gap": "1rem"}},
            "page:019a/intro": {"base": {"gap": "1rem"}}
        }));
        let known: BTreeSet<String> = ["home/hero".to_string()].into();
        assert_eq!(orphans(&f, &known), ["home/gone"]);
        // Compiling still includes the orphan, so undo brings it straight back.
        assert!(
            compile(&f, &tokens(), &bps())
                .unwrap()
                .contains("home/gone")
        );
    }
}
