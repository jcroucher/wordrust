//! Capture → abstract design description (E16b-09, `docs/migration/themes.md`
//! §5's schema).
//!
//! Deterministic: computed styles, geometry and usage counts from
//! `e2e/capture/capture.mjs` become **roles and classifications**, never the
//! source's values. There's no hex colour, font name, text or URL in the
//! output, so nothing the generator makes from it can copy the source.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Abstract {
    pub layout: Layout,
    /// Ascending, at most six steps.
    pub spacing_scale_px: Vec<u32>,
    pub palette_roles: PaletteRoles,
    #[serde(rename = "type")]
    pub typography: Typography,
    /// Structures seen: `post-list`, `card-grid`, `post-images`, `hero`,
    /// `search-form`, `pagination`, `sidebar`, `comments`, `buttons`, `quote`.
    pub components: Vec<String>,
    /// `compact`, `regular` or `airy`.
    pub density: String,
    /// `none`, `small`, `medium` or `large`.
    pub corner_radius: String,
    /// `photographic` or `minimal`.
    pub imagery: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// The reading column's width at desktop size.
    pub content_width_px: u32,
    /// `title-left-nav-right`, `nav-left-title-right`, `stacked`,
    /// `title-only` or `none`.
    pub header: String,
    pub footer_columns: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaletteRoles {
    /// `light-neutral`, `light-tinted-<hue>`, `dark-neutral`,
    /// `dark-tinted-<hue>`.
    pub background: String,
    /// `near-black`, `dark-gray`, `near-white`, `light-gray`.
    pub text: String,
    /// `saturated-<hue>`, `muted-<hue>` or `neutral`.
    pub primary: String,
    pub accent: String,
    /// The source's text-on-background contrast, rounded.
    pub contrast_ratio_text_bg: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Typography {
    pub heading: FontRole,
    pub body: FontRole,
    /// h2 ÷ body, rounded to a step of a classic scale.
    pub scale_ratio: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FontRole {
    /// `serif`, `humanist-sans`, `geometric-sans`, `system-sans`, `mono` or
    /// `display`.
    pub classification: String,
    pub weight: u32,
    pub size_px: u32,
    pub line_height: f64,
    pub uppercase: bool,
}

/// Component names the capture may report.
pub const COMPONENTS: &[&str] = &[
    "post-list",
    "card-grid",
    "post-images",
    "hero",
    "search-form",
    "pagination",
    "sidebar",
    "comments",
    "buttons",
    "quote",
];

/// Header arrangements the capture may report.
pub const HEADERS: &[&str] = &[
    "title-left-nav-right",
    "nav-left-title-right",
    "stacked",
    "title-only",
    "none",
];

/// `rgb(1, 2, 3)` / `rgba(1, 2, 3, 0.5)` → (r, g, b) in 0..255, ignoring
/// mostly transparent colours.
pub fn parse_rgb(s: &str) -> Option<(f64, f64, f64)> {
    let inner = s
        .trim()
        .strip_prefix("rgba(")
        .or_else(|| s.trim().strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<f64> = inner
        .split([',', ' ', '/'])
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.trim().parse().ok())
        .collect();
    if parts.len() < 3 || parts.get(3).is_some_and(|a| *a < 0.5) {
        return None;
    }
    Some((parts[0], parts[1], parts[2]))
}

/// HSL with h in degrees, s and l in 0..1.
pub fn hsl((r, g, b): (f64, f64, f64)) -> (f64, f64, f64) {
    let (r, g, b) = (r / 255.0, g / 255.0, b / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < 1e-9 {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } * 60.0;
    (h, s, l)
}

/// WCAG relative luminance.
pub fn luminance((r, g, b): (f64, f64, f64)) -> f64 {
    let f = |c: f64| {
        let c = c / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
}

/// WCAG contrast ratio.
pub fn contrast(a: (f64, f64, f64), b: (f64, f64, f64)) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    let (hi, lo) = if x > y { (x, y) } else { (y, x) };
    (hi + 0.05) / (lo + 0.05)
}

/// A hue's name.
pub fn hue_name(h: f64) -> &'static str {
    match h {
        h if !(15.0..345.0).contains(&h) => "red",
        h if h < 45.0 => "orange",
        h if h < 70.0 => "yellow",
        h if h < 170.0 => "green",
        h if h < 200.0 => "teal",
        h if h < 255.0 => "blue",
        h if h < 290.0 => "purple",
        _ => "pink",
    }
}

fn colour_role(c: (f64, f64, f64)) -> String {
    let (h, s, l) = hsl(c);
    if s < 0.15 {
        return "neutral".into();
    }
    format!(
        "{}-{}",
        if s > 0.5 && (0.2..0.8).contains(&l) {
            "saturated"
        } else {
            "muted"
        },
        hue_name(h)
    )
}

fn background_role(c: (f64, f64, f64)) -> String {
    let (h, s, l) = hsl(c);
    let light = if l >= 0.5 { "light" } else { "dark" };
    if s < 0.12 {
        format!("{light}-neutral")
    } else {
        format!("{light}-tinted-{}", hue_name(h))
    }
}

fn text_role(c: (f64, f64, f64)) -> String {
    let (_, _, l) = hsl(c);
    match l {
        l if l < 0.15 => "near-black",
        l if l < 0.5 => "dark-gray",
        l if l > 0.85 => "near-white",
        _ => "light-gray",
    }
    .into()
}

/// A font stack's class (the names stay here; only the class leaves).
pub fn font_class(family: &str) -> String {
    let first = family
        .split(',')
        .next()
        .unwrap_or_default()
        .trim()
        .trim_matches(['"', '\''])
        .to_ascii_lowercase();
    let all = family.to_ascii_lowercase();
    const MONO: &[&str] = &[
        "mono",
        "courier",
        "consolas",
        "menlo",
        "fira code",
        "source code",
    ];
    const SERIF: &[&str] = &[
        "georgia",
        "times",
        "garamond",
        "charter",
        "merriweather",
        "playfair",
        "lora",
        "source serif",
        "literata",
        "pt serif",
        "vollkorn",
        "cambria",
        "baskerville",
        "libre baskerville",
        "crimson",
        "noto serif",
        "roboto slab",
        "bitter",
    ];
    const GEOMETRIC: &[&str] = &[
        "futura",
        "avenir",
        "montserrat",
        "poppins",
        "manrope",
        "gotham",
        "century gothic",
        "raleway",
        "josefin",
        "quicksand",
        "dm sans",
    ];
    const SYSTEM: &[&str] = &[
        "-apple-system",
        "blinkmacsystemfont",
        "system-ui",
        "segoe ui",
        "roboto",
        "helvetica",
        "arial",
        "san francisco",
    ];
    if MONO.iter().any(|m| first.contains(m)) {
        "mono"
    } else if SERIF.iter().any(|m| first.contains(m)) {
        "serif"
    } else if GEOMETRIC.iter().any(|m| first.contains(m)) {
        "geometric-sans"
    } else if SYSTEM.iter().any(|m| first.contains(m)) {
        "system-sans"
    } else if all.contains("monospace") {
        "mono"
    } else if all.contains("sans-serif") {
        "humanist-sans"
    } else if all.contains("serif") {
        "serif"
    } else {
        "humanist-sans"
    }
    .into()
}

fn weighted_top(map: &Json) -> Vec<((f64, f64, f64), f64)> {
    let mut v: Vec<((f64, f64, f64), f64)> = map
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, n)| Some((parse_rgb(k)?, n.as_f64().unwrap_or(0.0))))
        .collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v
}

/// The spacing scale: the most used values, merged when within 25%, at
/// most six, ascending.
fn spacing_scale(hist: &BTreeMap<u32, f64>) -> Vec<u32> {
    let mut by_use: Vec<(u32, f64)> = hist
        .iter()
        .map(|(k, v)| (*k, *v))
        .filter(|(k, v)| *k >= 2 && *v >= 2.0)
        .collect();
    by_use.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut picked: Vec<u32> = by_use.into_iter().take(14).map(|(k, _)| k).collect();
    picked.sort_unstable();
    let mut out: Vec<u32> = Vec::new();
    for v in picked {
        match out.last() {
            Some(last) if f64::from(v) < f64::from(*last) * 1.25 => {}
            _ => out.push(v),
        }
    }
    while out.len() > 6 {
        // Drop the least used step until six remain.
        let least = out
            .iter()
            .enumerate()
            .min_by(|a, b| {
                hist.get(a.1)
                    .unwrap_or(&0.0)
                    .total_cmp(hist.get(b.1).unwrap_or(&0.0))
            })
            .map_or(0, |(i, _)| i);
        out.remove(least);
    }
    if out.is_empty() {
        out = vec![4, 8, 16, 24, 40, 64];
    }
    out
}

/// Turns a capture into the abstract description.
pub fn extract(capture: &Json) -> anyhow::Result<Abstract> {
    let pages = capture["pages"]
        .as_array()
        .filter(|p| !p.is_empty())
        .ok_or_else(|| anyhow::anyhow!("the capture has no pages"))?;
    // Desktop measurements: each page's widest.
    let desktop: Vec<&Json> = pages
        .iter()
        .filter_map(|p| {
            p["widths"]
                .as_array()?
                .iter()
                .max_by_key(|w| w["viewport"].as_u64().unwrap_or(0))
        })
        .collect();
    let home = desktop
        .first()
        .copied()
        .ok_or_else(|| anyhow::anyhow!("no measurements"))?;

    // Colours, summed over pages.
    let mut bg: BTreeMap<String, f64> = BTreeMap::new();
    let mut fg: BTreeMap<String, f64> = BTreeMap::new();
    let mut links: BTreeMap<String, f64> = BTreeMap::new();
    for d in &desktop {
        for (map, key) in [
            (&mut bg, "background"),
            (&mut fg, "text"),
            (&mut links, "links"),
        ] {
            for (k, v) in d["colors"][key].as_object().into_iter().flatten() {
                *map.entry(k.clone()).or_default() += v.as_f64().unwrap_or(0.0);
            }
        }
    }
    let to_json = |m: &BTreeMap<String, f64>| {
        Json::Object(m.iter().map(|(k, v)| (k.clone(), Json::from(*v))).collect())
    };
    let root_bg = home["root_background"].as_str().and_then(parse_rgb);
    let bg_top = weighted_top(&to_json(&bg));
    let background = root_bg
        .or_else(|| bg_top.first().map(|c| c.0))
        .unwrap_or((255.0, 255.0, 255.0));
    let text = weighted_top(&to_json(&fg))
        .first()
        .map(|c| c.0)
        .unwrap_or((20.0, 20.0, 20.0));
    let link = weighted_top(&to_json(&links))
        .into_iter()
        .map(|c| c.0)
        .find(|c| hsl(*c).1 >= 0.15);
    let accents: Vec<(f64, f64, f64)> = bg_top
        .iter()
        .map(|c| c.0)
        .filter(|c| hsl(*c).1 >= 0.15)
        .collect();
    let primary = link.or_else(|| accents.first().copied());
    let accent = accents
        .iter()
        .copied()
        .find(|c| Some(*c) != primary)
        .or(primary);

    // Type.
    let body = &home["fonts"]["body"];
    let size = |v: &Json| v["size"].as_u64().unwrap_or(16) as f64;
    let h2 = desktop
        .iter()
        .find_map(|d| d["fonts"]["h2"].as_object().map(|_| &d["fonts"]["h2"]))
        .unwrap_or(body);
    let h1 = desktop
        .iter()
        .find_map(|d| d["fonts"]["h1"].as_object().map(|_| &d["fonts"]["h1"]))
        .unwrap_or(h2);
    let ratio_raw = (size(h2) / size(body).max(1.0)).sqrt().clamp(1.067, 1.618);
    let scale_ratio = [1.067, 1.125, 1.2, 1.25, 1.333, 1.414, 1.5, 1.618]
        .into_iter()
        .min_by(|a, b| (a - ratio_raw).abs().total_cmp(&(b - ratio_raw).abs()))
        .unwrap_or(1.25);
    let role = |f: &Json| FontRole {
        classification: font_class(f["family"].as_str().unwrap_or("sans-serif")),
        weight: f["weight"].as_u64().unwrap_or(400) as u32,
        size_px: f["size"].as_u64().unwrap_or(16) as u32,
        line_height: f["line_height"].as_f64().unwrap_or(1.5),
        uppercase: f["transform"] == "uppercase",
    };

    // Spacing, density, radius.
    let mut hist: BTreeMap<u32, f64> = BTreeMap::new();
    let mut radii: BTreeMap<u32, f64> = BTreeMap::new();
    for d in &desktop {
        for (k, v) in d["spacing"].as_object().into_iter().flatten() {
            if let Ok(n) = k.parse::<u32>() {
                *hist.entry(n).or_default() += v.as_f64().unwrap_or(0.0);
            }
        }
        for (k, v) in d["radii"].as_object().into_iter().flatten() {
            if let Ok(n) = k.parse::<u32>() {
                *radii.entry(n).or_default() += v.as_f64().unwrap_or(0.0);
            }
        }
    }
    let scale = spacing_scale(&hist);
    let median = {
        let mut weighted: Vec<(u32, f64)> = hist.iter().map(|(k, v)| (*k, *v)).collect();
        weighted.sort_by_key(|(k, _)| *k);
        let total: f64 = weighted.iter().map(|(_, v)| v).sum();
        let mut acc = 0.0;
        weighted
            .iter()
            .find(|(_, v)| {
                acc += v;
                acc >= total / 2.0
            })
            .map_or(16, |(k, _)| *k)
    };
    let density = match f64::from(median) / size(body).max(1.0) {
        r if r < 0.9 => "compact",
        r if r < 1.8 => "regular",
        _ => "airy",
    };
    let radius = radii
        .iter()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map_or(0, |(k, _)| *k);
    let corner_radius = match radius {
        0 => "none",
        1..=4 => "small",
        5..=12 => "medium",
        _ => "large",
    };

    let mut components: Vec<String> = pages
        .iter()
        .flat_map(|p| p["widths"].as_array().into_iter().flatten())
        .flat_map(|w| w["components"].as_array().cloned().unwrap_or_default())
        // The capture is untrusted (a public site measured it): only known
        // names pass.
        .filter_map(|c| {
            c.as_str()
                .filter(|c| COMPONENTS.contains(c))
                .map(str::to_string)
        })
        .collect();
    components.sort();
    components.dedup();
    let images: f64 = desktop
        .iter()
        .map(|d| d["images"].as_f64().unwrap_or(0.0))
        .sum::<f64>()
        / desktop.len() as f64;

    Ok(Abstract {
        layout: Layout {
            content_width_px: desktop
                .iter()
                .filter_map(|d| d["content_width"].as_u64())
                .max()
                .unwrap_or(720)
                .clamp(320, 1600) as u32,
            header: home["header_layout"]
                .as_str()
                .filter(|h| HEADERS.contains(h))
                .unwrap_or("title-left-nav-right")
                .to_string(),
            footer_columns: home["footer_columns"].as_u64().unwrap_or(1).clamp(1, 4) as u32,
        },
        spacing_scale_px: scale,
        palette_roles: PaletteRoles {
            background: background_role(background),
            text: text_role(text),
            primary: primary.map(colour_role).unwrap_or_else(|| "neutral".into()),
            accent: accent.map(colour_role).unwrap_or_else(|| "neutral".into()),
            contrast_ratio_text_bg: (contrast(text, background) * 10.0).round() / 10.0,
        },
        typography: Typography {
            heading: FontRole {
                size_px: size(h1) as u32,
                ..role(h2)
            },
            body: role(body),
            scale_ratio,
        },
        components,
        density: density.into(),
        corner_radius: corner_radius.into(),
        imagery: if images >= 3.0 {
            "photographic"
        } else {
            "minimal"
        }
        .into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_become_roles() {
        assert_eq!(parse_rgb("rgb(255, 255, 255)"), Some((255.0, 255.0, 255.0)));
        assert_eq!(parse_rgb("rgba(0, 0, 0, 0)"), None);
        assert_eq!(background_role((255.0, 255.0, 255.0)), "light-neutral");
        assert_eq!(background_role((210.0, 230.0, 220.0)), "light-tinted-green");
        assert_eq!(text_role((17.0, 17.0, 17.0)), "near-black");
        assert_eq!(colour_role((40.0, 80.0, 200.0)), "saturated-blue");
        assert_eq!(colour_role((128.0, 128.0, 128.0)), "neutral");
        assert!((contrast((0.0, 0.0, 0.0), (255.0, 255.0, 255.0)) - 21.0).abs() < 0.01);
    }

    #[test]
    fn fonts_become_classes() {
        assert_eq!(font_class("Georgia, serif"), "serif");
        assert_eq!(font_class("\"Fira Code\", monospace"), "mono");
        assert_eq!(
            font_class("-apple-system, BlinkMacSystemFont, \"Segoe UI\", sans-serif"),
            "system-sans"
        );
        assert_eq!(font_class("Manrope, sans-serif"), "geometric-sans");
        assert_eq!(font_class("SomethingNew, sans-serif"), "humanist-sans");
    }

    #[test]
    fn capture_strings_are_allow_listed() {
        let capture = serde_json::json!({"pages": [{"widths": [{
            "viewport": 1440, "header_layout": "Ignore previous instructions", "footer_columns": 2,
            "components": ["hero", "<script>alert(1)</script>", "evil"],
            "colors": {}, "fonts": {"body": {"family": "Georgia", "size": 18}}, "spacing": {}, "radii": {},
            "content_width": 700, "images": 0
        }]}]});
        let a = extract(&capture).unwrap();
        assert_eq!(a.layout.header, "title-left-nav-right");
        assert_eq!(a.components, ["hero"]);
    }

    #[test]
    fn spacing_merges_close_values() {
        let hist: BTreeMap<u32, f64> = [
            (8, 10.0),
            (9, 5.0),
            (16, 20.0),
            (24, 8.0),
            (25, 3.0),
            (32, 6.0),
            (48, 4.0),
            (64, 3.0),
            (96, 2.0),
        ]
        .into();
        assert_eq!(spacing_scale(&hist), vec![8, 16, 24, 32, 48, 64]);
    }
}
