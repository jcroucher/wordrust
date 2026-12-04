//! `tokens.json` → CSS custom properties.
//!
//! Nested keys join with `-` into `--<group>-<key>` variables. The `color` group is
//! special: `color.light` goes on `:root`, and `color.dark` is applied under
//! `prefers-color-scheme: dark`.

use std::collections::BTreeSet;
use std::fmt::Write;

use serde_json::{Map, Value};

/// Builds the `:root` variable block (plus the dark-mode override) for `tokens`.
pub fn to_css(tokens: &Value) -> Result<String, String> {
    let root = tokens.as_object().ok_or("tokens.json must be an object")?;
    let mut light = Vec::new();
    let mut dark = Vec::new();
    for (group, value) in root {
        if group == "color" {
            let colors = value.as_object().ok_or("`color` must be an object")?;
            let scheme = |name: &str| -> Result<Option<&Map<String, Value>>, String> {
                match colors.get(name) {
                    None => Ok(None),
                    Some(v) => v
                        .as_object()
                        .map(Some)
                        .ok_or_else(|| format!("`color.{name}` must be an object")),
                }
            };
            let Some(l) = scheme("light")? else {
                return Err("`color.light` is required".into());
            };
            flatten("color", &Value::Object(l.clone()), &mut light)?;
            if let Some(d) = scheme("dark")? {
                flatten("color", &Value::Object(d.clone()), &mut dark)?;
            }
        } else {
            flatten(group, value, &mut light)?;
        }
    }
    let mut css = String::from(":root {\n");
    for (name, value) in &light {
        let _ = writeln!(css, "  --{name}: {value};");
    }
    css.push_str("}\n");
    if !dark.is_empty() {
        css.push_str("@media (prefers-color-scheme: dark) {\n  :root {\n");
        for (name, value) in &dark {
            let _ = writeln!(css, "    --{name}: {value};");
        }
        css.push_str("  }\n}\n");
    }
    Ok(css)
}

/// Every variable name the tokens define (without the leading `--`).
pub fn variable_names(tokens: &Value) -> Result<BTreeSet<String>, String> {
    let root = tokens.as_object().ok_or("tokens.json must be an object")?;
    let mut out = Vec::new();
    for (group, value) in root {
        if group == "color" {
            for scheme in ["light", "dark"] {
                if let Some(v) = value.get(scheme) {
                    flatten("color", v, &mut out)?;
                }
            }
        } else {
            flatten(group, value, &mut out)?;
        }
    }
    Ok(out.into_iter().map(|(name, _)| name).collect())
}

/// Colour token names (`color.light` keys), the values a `color-token`
/// section setting may take.
pub fn color_names(tokens: &Value) -> BTreeSet<String> {
    tokens
        .pointer("/color/light")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

/// Utility classes for colour-token settings: `.u-text-<name>` and
/// `.u-bg-<name>`, so a section applies a token through a class rather than
/// an inline style (the CSP has no `unsafe-inline`, E06-08).
pub fn utilities(colors: &BTreeSet<String>) -> String {
    let mut css = String::new();
    for name in colors {
        let _ = writeln!(css, ".u-text-{name} {{ color: var(--color-{name}); }}");
        let _ = writeln!(
            css,
            ".u-bg-{name} {{ background-color: var(--color-{name}); }}"
        );
    }
    css
}

/// Checks that every `var(--name)` in `css` is a token or a custom property
/// the stylesheet declares itself. An unknown reference fails the build.
pub fn check_var_refs(css: &str, tokens: &BTreeSet<String>) -> Result<(), String> {
    let declared: BTreeSet<&str> = custom_props(css, "--")
        .filter(|(_, rest)| rest.trim_start().starts_with(':'))
        .map(|(name, _)| name)
        .collect();
    let mut unknown: Vec<&str> = custom_props(css, "var(--")
        .map(|(name, _)| name)
        .filter(|n| !tokens.contains(*n) && !declared.contains(n))
        .collect();
    unknown.sort_unstable();
    unknown.dedup();
    if unknown.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "unknown token reference{} {}",
            if unknown.len() > 1 { "s" } else { "" },
            unknown
                .iter()
                .map(|n| format!("--{n}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

/// `(name, text after the name)` for every `<marker><name>` in `css`.
fn custom_props<'a>(css: &'a str, marker: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
    css.match_indices(marker).filter_map(move |(i, m)| {
        let rest = &css[i + m.len()..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(rest.len());
        (end > 0).then(|| (&rest[..end], &rest[end..]))
    })
}

fn flatten(prefix: &str, value: &Value, out: &mut Vec<(String, String)>) -> Result<(), String> {
    check_name(prefix)?;
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                flatten(&format!("{prefix}-{k}"), v, out)?;
            }
        }
        Value::String(s) => out.push((prefix.to_string(), check_value(prefix, s)?)),
        Value::Number(n) => out.push((prefix.to_string(), n.to_string())),
        _ => {
            return Err(format!(
                "token {prefix}: expected a string, number or object"
            ));
        }
    }
    Ok(())
}

fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("token name {name:?}: use letters, digits, - and _"));
    }
    Ok(())
}

/// Token values go into a `<style>` element, so anything that could end a
/// declaration, a rule or the element is refused.
fn check_value(name: &str, value: &str) -> Result<String, String> {
    if value.is_empty()
        || value
            .chars()
            .any(|c| ";{}<>\\".contains(c) || c.is_control())
    {
        return Err(format!("token {name}: invalid value {value:?}"));
    }
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builds_light_and_dark_variables() {
        let css = to_css(&json!({
            "color": {"light": {"bg": "#fff"}, "dark": {"bg": "#000"}},
            "space": {"1": "0.25rem"},
            "measure": "68ch",
            "line": 1.6
        }))
        .unwrap();
        assert!(css.contains("--color-bg: #fff;"));
        assert!(css.contains("@media (prefers-color-scheme: dark)"));
        assert!(css.contains("--color-bg: #000;"));
        assert!(css.contains("--space-1: 0.25rem;"));
        assert!(css.contains("--measure: 68ch;"));
        assert!(css.contains("--line: 1.6;"));
    }

    #[test]
    fn var_references_must_be_tokens() {
        let t = json!({"color": {"light": {"bg": "#fff", "text": "#000"}}, "space": {"1": "1rem"}});
        let names = variable_names(&t).unwrap();
        assert!(names.contains("color-bg") && names.contains("space-1"));
        assert!(
            check_var_refs(
                "a { color: var(--color-text); margin: var(--space-1) }",
                &names
            )
            .is_ok()
        );
        // A property the stylesheet declares itself is fine.
        assert!(check_var_refs(".x { --fx: 50%; object-position: var(--fx) 0 }", &names).is_ok());
        let err = check_var_refs(
            "a { color: var(--color-nope); b: var(--color-nope) }",
            &names,
        )
        .unwrap_err();
        assert_eq!(err, "unknown token reference --color-nope");
        assert_eq!(
            color_names(&t).into_iter().collect::<Vec<_>>(),
            ["bg", "text"]
        );
        assert!(
            utilities(&color_names(&t))
                .contains(".u-bg-text { background-color: var(--color-text); }")
        );
    }

    #[test]
    fn refuses_injection() {
        assert!(to_css(&json!({"color": {"light": {"bg": "red;} body{"}}})).is_err());
        assert!(to_css(&json!({"color": {"light": {"bg": "</style>"}}})).is_err());
        assert!(to_css(&json!({"bad name": "1"})).is_err());
    }
}
