//! M6 visual editor, theme side: `overrides.json` compiled into the stylesheet
//! (E16a-02) and drafts loaded as an in-memory overlay (E16a-03).
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::StatusCode;
use cms_theme::ThemeRenderer;
use cms_theme::theme::Theme;
use common::setup_with_renderer;

fn default_theme() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

fn variant(name: &str, overrides: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("wordrust-test/themes-overrides")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&default_theme(), &dir);
    std::fs::write(dir.join("overrides.json"), overrides).unwrap();
    dir
}

const OVERRIDES: &str = r#"{
  "format": 1,
  "overrides": {
    "home/posts": { "base": { "padding-block": "{space.5}" }, "md": { "max-width": "40rem" } },
    "part/footer": { "base": { "background-color": "{color.surface}" } },
    "home/removed": { "base": { "gap": "1rem" } }
  }
}"#;

#[tokio::test]
async fn overrides_compile_into_the_stylesheet_scoped_to_their_ids() {
    let dir = variant("compiled", OVERRIDES);
    let theme = Theme::load(&dir).unwrap();
    assert_eq!(
        theme.breakpoints(),
        [
            ("md".to_string(), "768px".to_string()),
            ("lg".to_string(), "1280px".to_string())
        ]
    );
    assert_eq!(theme.orphaned_overrides(), ["home/removed"]);
    assert!(theme.cms_ids().contains("part/footer"));

    let plain = Theme::load(&default_theme()).unwrap();
    assert_ne!(
        theme.stylesheet(),
        plain.stylesheet(),
        "overrides change the stylesheet's hash"
    );

    let app = setup_with_renderer(
        "overrides_compiled",
        Some(Arc::new(ThemeRenderer::new(theme))),
    )
    .await;
    let html = app.get("/").await.text();
    assert!(html.contains(r#"data-cms-id="home/posts""#), "{html}");
    let start = html.find("<link rel=\"stylesheet\" href=\"").unwrap() + 29;
    let href = &html[start..start + html[start..].find('"').unwrap()];
    let css = app.get(href).await;
    assert_eq!(css.status, StatusCode::OK);
    let css = css.text();
    assert!(css.contains(":root [data-cms-id=\"home/posts\"] { padding-block: var(--space-5); }"));
    assert!(css.contains(
        "@media (min-width: 768px) {\n:root [data-cms-id=\"home/posts\"] { max-width: 40rem; }\n}"
    ));
    assert!(css.contains(
        ":root [data-cms-id=\"part/footer\"] { background-color: var(--color-surface); }"
    ));
    // The overrides come last, after the theme's own rules.
    assert!(css.rfind("/* overrides.json */").unwrap() > css.find(".site-header").unwrap());
}

#[test]
fn a_bad_override_fails_the_load_naming_the_file() {
    for (name, body, needle) in [
        (
            "raw-colour",
            r##"{"format": 1, "overrides": {"home/posts": {"base": {"color": "#f00"}}}}"##,
            "home/posts base color: colours must be colour tokens",
        ),
        (
            "unknown-property",
            r#"{"format": 1, "overrides": {"home/posts": {"base": {"position": "fixed"}}}}"#,
            "can't be overridden",
        ),
        (
            "bad-json",
            r#"{"format": 1, "overrides": [] }"#,
            "invalid type",
        ),
    ] {
        let dir = variant(name, body);
        let err = format!("{:#}", Theme::load(&dir).err().unwrap());
        assert!(err.contains("overrides.json"), "{name}: {err}");
        assert!(err.contains(needle), "{name}: {err}");
    }
}

#[test]
fn a_draft_overlay_changes_declared_data_without_touching_the_theme() {
    let dir = default_theme();
    let mut overlay = BTreeMap::new();
    let tokens = std::fs::read_to_string(dir.join("tokens.json"))
        .unwrap()
        .replace("\"#0b5cad\"", "\"#7a1fa2\"");
    overlay.insert("tokens.json".to_string(), tokens);
    overlay.insert(
        "templates/home.json".to_string(),
        r#"{"sections": [
            {"id": "header", "type": "site-header"},
            {"id": "welcome", "type": "hero", "settings": {"heading": "Hello from the draft"}},
            {"id": "posts", "type": "post-list", "settings": {"heading": "Latest posts", "count": 5}},
            {"id": "footer", "type": "site-footer"}
        ]}"#
        .to_string(),
    );
    overlay.insert("overrides.json".to_string(), OVERRIDES.to_string());
    let draft = Theme::load_with(&dir, &overlay, "/_cms/editor/asset/").unwrap();
    let live = Theme::load(&dir).unwrap();

    assert!(draft.stylesheet().starts_with("/_cms/editor/asset/theme."));
    let name = draft.stylesheet().rsplit('/').next().unwrap();
    let css = std::str::from_utf8(&draft.asset(name).unwrap().bytes)
        .unwrap()
        .to_string();
    assert!(css.contains("--color-accent: #7a1fa2;"));
    assert!(css.contains("[data-cms-id=\"home/posts\"]"));
    let ids: Vec<&str> = draft
        .template("home")
        .unwrap()
        .sections
        .iter()
        .map(|s| s.cms_id.as_str())
        .collect();
    assert_eq!(
        ids,
        ["part/header", "home/welcome", "home/posts", "part/footer"]
    );
    assert_eq!(
        draft.template_sources()["home"]["sections"][1]["settings"]["heading"],
        "Hello from the draft"
    );
    // The theme on disk is as it was.
    assert_eq!(live.template("home").unwrap().sections.len(), 3);
    assert!(live.overrides().overrides.is_empty());
    assert!(live.stylesheet().starts_with("/_theme/"));

    // Only declared data can be replaced, and it must still validate.
    for (key, body, needle) in [
        (
            "sections/hero.jinja",
            "x",
            "tokens.json, overrides.json and templates/*.json only",
        ),
        ("templates/../theme.toml", "x", "templates/*.json only"),
        ("assets/theme.css", "x", "templates/*.json only"),
        (
            "templates/home.json",
            r#"{"sections": [{"id": "x", "type": "hero", "settings": {"nope": 1}}]}"#,
            "unknown setting",
        ),
    ] {
        let overlay = BTreeMap::from([(key.to_string(), body.to_string())]);
        let err = format!(
            "{:#}",
            Theme::load_with(&dir, &overlay, "/x/").err().unwrap()
        );
        assert!(err.contains(needle), "{key}: {err}");
    }
}
