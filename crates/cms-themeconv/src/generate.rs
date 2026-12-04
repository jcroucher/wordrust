//! Abstract design description → an original wordrust theme (E16b-09,
//! `docs/migration/themes.md` §3 step 5 and §5 step 3).
//!
//! The generator only sees roles and classifications ([`crate::extract`]),
//! so it picks its own concrete design: a palette whose colours satisfy the
//! roles at WCAG AA contrast, system font stacks for the type classes, a
//! spacing scale, and templates laid out from the component inventory with
//! the converted-section library. Nothing comes from the source's files.
//! The agent can refine the result in an ordinary change request.

use std::fs;
use std::path::Path;

use anyhow::bail;
use serde_json::{Map, Value as Json, json};

use crate::extract::{Abstract, contrast, hsl};
use crate::report::{Report, TemplateEntry};
use crate::templates::TemplateOut;

/// Font stacks per class: fonts every system has (or falls back from), so
/// no font file is copied or fetched.
fn stack(class: &str) -> &'static str {
    match class {
        "serif" => "Charter, \"Bitstream Charter\", \"Sitka Text\", Cambria, Georgia, serif",
        "geometric-sans" => {
            "\"Avenir Next\", Avenir, Montserrat, \"Century Gothic\", system-ui, sans-serif"
        }
        "mono" => "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
        "humanist-sans" => {
            "\"Gill Sans\", \"Segoe UI\", Seravek, \"Trebuchet MS\", system-ui, sans-serif"
        }
        _ => {
            "system-ui, -apple-system, \"Segoe UI\", Roboto, \"Helvetica Neue\", Arial, sans-serif"
        }
    }
}

/// A hue for a role name (`saturated-blue` → 215°).
fn hue_of(role: &str) -> Option<f64> {
    let name = role.rsplit('-').next()?;
    Some(match name {
        "red" => 2.0,
        "orange" => 28.0,
        "yellow" => 48.0,
        "green" => 145.0,
        "teal" => 180.0,
        "blue" => 215.0,
        "purple" => 268.0,
        "pink" => 325.0,
        _ => return None,
    })
}

fn rgb_of(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    ((r + m) * 255.0, (g + m) * 255.0, (b + m) * 255.0)
}

fn hex((r, g, b): (f64, f64, f64)) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        r.round() as u8,
        g.round() as u8,
        b.round() as u8
    )
}

/// A colour of hue `h` and saturation `s`, its lightness moved until it
/// reaches `min` contrast against `bg`.
fn readable(h: f64, s: f64, bg: (f64, f64, f64), min: f64) -> (f64, f64, f64) {
    let dark_bg = hsl(bg).2 < 0.5;
    let mut l: f64 = if dark_bg { 0.6 } else { 0.42 };
    for _ in 0..60 {
        let c = rgb_of(h, s, l);
        if contrast(c, bg) >= min {
            return c;
        }
        l = if dark_bg {
            (l + 0.01).min(0.98)
        } else {
            (l - 0.01).max(0.02)
        };
    }
    rgb_of(h, s, l)
}

/// The theme's tokens for `a`.
pub fn tokens(a: &Abstract) -> Json {
    let roles = &a.palette_roles;
    let dark = roles.background.starts_with("dark");
    let bg = match (dark, hue_of(&roles.background)) {
        (false, None) => (255.0, 255.0, 255.0),
        (false, Some(h)) => rgb_of(h, 0.45, 0.97),
        (true, None) => (18.0, 20.0, 23.0),
        (true, Some(h)) => rgb_of(h, 0.3, 0.1),
    };
    let text = if dark {
        (240.0, 241.0, 243.0)
    } else {
        (27.0, 29.0, 33.0)
    };
    let primary_hue = hue_of(&roles.primary).unwrap_or(215.0);
    let primary_s = if roles.primary.starts_with("muted") {
        0.35
    } else if roles.primary == "neutral" {
        0.0
    } else {
        0.7
    };
    let primary = readable(primary_hue, primary_s, bg, 4.5);
    let accent_hue = hue_of(&roles.accent).unwrap_or(primary_hue);
    let accent_s = if roles.accent.starts_with("muted") {
        0.35
    } else if roles.accent == "neutral" {
        0.0
    } else {
        0.65
    };
    let accent = readable(accent_hue, accent_s, bg, 3.0);
    let muted = readable(primary_hue, 0.05, bg, 4.5);

    let body_px = f64::from(a.typography.body.size_px.clamp(14, 22));
    let r = a.typography.scale_ratio;
    let rem = |px: f64| format!("{}rem", (px / 16.0 * 1000.0).round() / 1000.0);
    let h1_px = (body_px * r.powi(4)).max(f64::from(a.typography.heading.size_px).min(72.0));
    let size = json!({
        "small": rem(body_px / r),
        "base": rem(body_px),
        "h6": rem(body_px),
        "h5": rem(body_px * r.sqrt()),
        "h4": rem(body_px * r),
        "h3": rem(body_px * r.powi(2)),
        "h2": rem(body_px * r.powi(3)),
        "h1": format!("clamp({}, calc({} + 2vw), {})", rem(body_px * r.powi(3)), rem(body_px * r.powi(2)), rem(h1_px)),
    });
    let mut space = Map::new();
    for (i, px) in a.spacing_scale_px.iter().take(6).enumerate() {
        space.insert(
            format!("{}", (i + 1) * 10 + 10),
            Json::from(rem(f64::from(*px))),
        );
    }
    let gap_px = match a.density.as_str() {
        "compact" => body_px * 0.9,
        "airy" => body_px * 2.0,
        _ => body_px * 1.4,
    };
    space.insert("gap".into(), Json::from(rem(gap_px)));
    space.insert(
        "gutter".into(),
        Json::from(format!("clamp(1rem, 4vw, {})", rem(gap_px * 1.5))),
    );
    let content = f64::from(a.layout.content_width_px.clamp(480, 900));
    let radius = match a.corner_radius.as_str() {
        "none" => "0",
        "small" => "3px",
        "large" => "18px",
        _ => "8px",
    };
    json!({
        "color": { "light": {
            "base": hex(bg), "contrast": hex(text), "primary": hex(primary), "secondary": hex(accent),
            "bg": "var(--color-base)", "text": "var(--color-contrast)", "accent": "var(--color-primary)",
            "muted": hex(muted),
            "border": "color-mix(in srgb, var(--color-text) 18%, var(--color-bg))",
            "surface": "color-mix(in srgb, var(--color-text) 4%, var(--color-bg))",
            "focus": "var(--color-primary)",
        }},
        "font": {
            "body": stack(&a.typography.body.classification),
            "heading": stack(&a.typography.heading.classification),
            "mono": stack("mono"),
        },
        "size": size,
        "space": space,
        "layout": { "content": rem(content), "wide": rem((content * 1.6).min(1340.0)) },
        "radius": { "sm": radius, "md": radius },
        "breakpoint": { "md": "768px", "lg": "1280px" },
        "line-height": format!("{}", a.typography.body.line_height.clamp(1.3, 1.9)),
    })
}

fn group(layout: &str, children: Vec<Json>) -> Json {
    json!({ "type": "group", "layout": layout, "children": children })
}

fn header(a: &Abstract) -> Json {
    let title = json!({ "type": "site-title", "level": 0 });
    let nav = json!({ "type": "navigation", "location": "primary", "label": "Main" });
    let mut row = match a.layout.header.as_str() {
        "stacked" => group("stack", vec![title, json!({ "type": "site-tagline" }), nav]),
        "title-only" | "none" => group("row", vec![title]),
        _ => {
            let mut g = group("row", vec![title, nav]);
            g["justify"] = json!("space-between");
            g
        }
    };
    row["align"] = json!("wide");
    row["padding"] = json!({ "top": "20", "bottom": "20" });
    json!([row])
}

fn footer(a: &Abstract) -> Json {
    let mut cols = vec![json!({ "type": "column", "children": [
        { "type": "site-title", "level": 0 }, { "type": "site-tagline" }
    ]})];
    if a.layout.footer_columns >= 2 {
        cols.push(json!({ "type": "column", "children": [{ "type": "navigation", "location": "footer", "orientation": "vertical", "label": "Footer" }]}));
    }
    if a.layout.footer_columns >= 3 {
        cols.push(json!({ "type": "column", "children": [{ "type": "navigation", "location": "footer-2", "orientation": "vertical", "label": "Footer, more" }]}));
    }
    let mut g = group("flow", vec![json!({ "type": "columns", "children": cols })]);
    g["align"] = json!("wide");
    g["padding"] = json!({ "top": "40", "bottom": "40" });
    json!([g])
}

fn section(id: &str, kind: &str, settings: Json) -> Json {
    let mut s = json!({ "id": id, "type": kind });
    if settings.as_object().is_some_and(|m| !m.is_empty()) {
        s["settings"] = settings;
    }
    s
}

/// The templates for `a`, with notes for what the source had and the theme
/// doesn't.
pub fn templates(a: &Abstract) -> (Vec<(String, Json)>, Vec<String>) {
    let has = |c: &str| a.components.iter().any(|x| x == c);
    let mut notes = Vec::new();
    let head = section("header", "wp-header", json!({ "content": header(a) }));
    let foot = section("footer", "wp-footer", json!({ "content": footer(a) }));
    let columns = if has("card-grid") { "3" } else { "1" };
    let list = |id: &str| {
        section(
            id,
            "wp-query",
            json!({ "per_page": 10, "show_date": true, "show_excerpt": true, "columns": columns }),
        )
    };
    let mut home = vec![head.clone()];
    if has("hero") {
        home.push(section("hero", "wp-group", json!({ "content": [
            { "type": "group", "layout": "constrained", "padding": {"top": "50", "bottom": "50"}, "children": [
                { "type": "site-title", "level": 1, "link": false }, { "type": "site-tagline" }
            ]}
        ]})));
    } else {
        home.push(section(
            "heading",
            "wp-group",
            json!({ "content": [{ "type": "heading", "level": 1, "html": "Latest posts" }] }),
        ));
    }
    home.push(list("posts"));
    home.push(foot.clone());
    let mut article = vec![
        head.clone(),
        section("title", "wp-post-title", json!({ "level": "1" })),
    ];
    if has("post-images") || a.imagery == "photographic" {
        article.push(section(
            "image",
            "wp-post-featured-image",
            json!({ "aspect": "16-9" }),
        ));
    }
    article.extend([
        section("meta", "wp-post-meta", json!({ "show_terms": true })),
        section("content", "wp-post-content", json!({})),
        section("terms", "wp-post-terms", json!({})),
        section("back", "wp-post-navigation", json!({})),
    ]);
    if has("comments") {
        article.push(section("comments", "wp-comments", json!({})));
        notes.push("comments: the source shows comments; wordrust doesn't yet (wp-comments keeps their place)".into());
    }
    article.push(foot.clone());
    let page = vec![
        head.clone(),
        section("title", "wp-post-title", json!({ "level": "1" })),
        section("image", "wp-post-featured-image", json!({})),
        section("content", "wp-post-content", json!({})),
        foot.clone(),
    ];
    let archive = vec![
        head.clone(),
        section("title", "wp-query-title", json!({ "kind": "archive" })),
        section("description", "wp-term-description", json!({})),
        list("posts"),
        foot.clone(),
    ];
    let search = vec![
        head.clone(),
        section("title", "wp-query-title", json!({ "kind": "search" })),
        section(
            "form",
            "wp-group",
            json!({ "content": [{ "type": "search", "label": "Search", "button": "Search" }] }),
        ),
        section("results", "wp-search-results", json!({ "per_page": 10 })),
        foot.clone(),
    ];
    let not_found = vec![
        head,
        section(
            "notice",
            "wp-group",
            json!({ "content": [
                { "type": "heading", "level": 1, "html": "Page not found" },
                { "type": "paragraph", "html": "There's nothing at this address. Try a search, or go to the <a href=\"/\">home page</a>." },
                { "type": "search", "label": "Search", "button": "Search" }
            ]}),
        ),
        foot,
    ];
    if has("sidebar") {
        notes.push("sidebar: the source has a sidebar of widgets; widgets aren't converted (add sections instead)".into());
    }
    if has("post-images") {
        notes.push("post lists: the source shows featured images in lists; wordrust's post lists don't yet".into());
    }
    let wrap = |sections: Vec<Json>| json!({ "sections": sections });
    (
        vec![
            ("home".into(), wrap(home)),
            ("article".into(), wrap(article)),
            ("page".into(), wrap(page)),
            ("archive".into(), wrap(archive)),
            ("search".into(), wrap(search)),
            ("404".into(), wrap(not_found)),
        ],
        notes,
    )
}

/// Writes the original theme for `a` at `out` (which must not exist).
/// `source` names what it was made from, for the report.
pub fn generate(
    a: &Abstract,
    out: &Path,
    id: &str,
    name: &str,
    source: Json,
) -> anyhow::Result<Report> {
    if out.exists() {
        bail!("{} already exists", out.display());
    }
    let mut report = Report {
        source,
        ..Report::default()
    };
    fs::create_dir_all(out.join("templates"))?;
    for (rel, text) in crate::LIBRARY {
        let p = out.join(rel);
        fs::create_dir_all(p.parent().expect("library paths have a parent"))?;
        fs::write(p, text)?;
    }
    let toks = tokens(a);
    fs::write(
        out.join("tokens.json"),
        serde_json::to_string_pretty(&toks)? + "\n",
    )?;
    fs::create_dir_all(out.join("assets"))?;
    let heading_weight = a.typography.heading.weight.clamp(300, 900);
    let mut css = format!(
        "{}\n/* Generated from the abstract description. */\nh1, h2, h3, h4 {{ font-weight: {heading_weight}; }}\n",
        crate::BASE_CSS
    );
    if a.typography.heading.uppercase {
        css.push_str("h1, h2, h3, h4 { text-transform: uppercase; letter-spacing: 0.04em; }\n");
    }
    fs::write(out.join("assets/theme.css"), css)?;
    let (tpls, notes) = templates(a);
    for (tpl_name, json) in &tpls {
        fs::write(
            out.join(format!("templates/{tpl_name}.json")),
            serde_json::to_string_pretty(json)? + "\n",
        )?;
        let entry = TemplateOut {
            json: json.clone(),
            legacy: Vec::new(),
            notes: Vec::new(),
        };
        report
            .templates
            .push(TemplateEntry::new(tpl_name, tpl_name, &entry));
    }
    let mut menus = String::from("\n[menus]\nprimary = \"Main navigation\"\n");
    if a.layout.footer_columns >= 2 {
        menus.push_str("footer = \"Footer\"\n");
    }
    if a.layout.footer_columns >= 3 {
        menus.push_str("footer-2 = \"Footer, more\"\n");
    }
    fs::write(
        out.join("theme.toml"),
        format!(
            "id = {id:?}\nname = {name:?}\nversion = \"1.0.0\"\ndescription = \"An original theme generated from a design description.\"\nlicense = \"Apache-2.0\"\n{menus}"
        ),
    )?;
    report.not_migrated = notes;
    report.not_migrated.extend([
        "fonts: system font stacks stand in for the source's fonts (none are copied)".to_string(),
        "images, logos and text: never copied; add your own".to_string(),
        "colours: an original palette for the same roles, at AA contrast".to_string(),
    ]);
    report.manual_steps = vec![
        "Assign menus to the theme's menu locations (Menus).".into(),
        "Add your logo, images and text.".into(),
        "Review the theme in the change request's preview, and ask the AI for refinements.".into(),
    ];
    report.notes.push(format!(
        "design description: {}",
        serde_json::to_string(a).unwrap_or_default()
    ));
    cms_theme::theme::Theme::load(out)
        .map_err(|e| anyhow::anyhow!("the generated theme doesn't load: {e:#}"))?;
    report.finish();
    fs::write(
        out.join("conversion-report.json"),
        serde_json::to_string_pretty(&report)? + "\n",
    )?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{FontRole, Layout, PaletteRoles, Typography};

    fn abstract_with(bg: &str, primary: &str) -> Abstract {
        let font = |c: &str| FontRole {
            classification: c.into(),
            weight: 700,
            size_px: 18,
            line_height: 1.6,
            uppercase: false,
        };
        Abstract {
            layout: Layout {
                content_width_px: 640,
                header: "title-left-nav-right".into(),
                footer_columns: 3,
            },
            spacing_scale_px: vec![8, 16, 24, 32, 48, 64],
            palette_roles: PaletteRoles {
                background: bg.into(),
                text: "near-black".into(),
                primary: primary.into(),
                accent: "muted-orange".into(),
                contrast_ratio_text_bg: 15.0,
            },
            typography: Typography {
                heading: font("serif"),
                body: font("system-sans"),
                scale_ratio: 1.25,
            },
            components: vec!["card-grid".into(), "comments".into()],
            density: "regular".into(),
            corner_radius: "small".into(),
            imagery: "minimal".into(),
        }
    }

    #[test]
    fn palettes_meet_aa_for_every_role() {
        for (bg, primary) in [
            ("light-neutral", "saturated-blue"),
            ("light-tinted-green", "saturated-yellow"),
            ("dark-neutral", "saturated-purple"),
            ("dark-tinted-blue", "muted-red"),
        ] {
            let t = tokens(&abstract_with(bg, primary));
            let c = |k: &str| {
                crate::extract::parse_rgb(&{
                    let h = t["color"]["light"][k].as_str().unwrap();
                    let n = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap();
                    format!("rgb({}, {}, {})", n(1), n(3), n(5))
                })
                .unwrap()
            };
            let bgc = c("base");
            assert!(contrast(c("contrast"), bgc) >= 7.0, "{bg}: text");
            assert!(contrast(c("primary"), bgc) >= 4.5, "{bg}/{primary}: links");
            assert!(contrast(c("muted"), bgc) >= 4.5, "{bg}: muted");
            assert!(contrast(c("secondary"), bgc) >= 3.0, "{bg}: accent");
        }
    }

    #[test]
    fn templates_follow_the_components() {
        let (tpls, notes) = templates(&abstract_with("light-neutral", "saturated-blue"));
        let home = &tpls.iter().find(|(n, _)| n == "home").unwrap().1;
        assert_eq!(
            home["sections"][2]["settings"]["columns"], "3",
            "a card grid becomes three columns"
        );
        assert!(notes.iter().any(|n| n.starts_with("comments")));
    }
}
