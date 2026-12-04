//! Both bundled themes (E06-09, E06-10): WCAG contrast of their tokens, every
//! fixture route under each, and switching themes through a release with no
//! restart.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::{Method, StatusCode, header};
use cms_core::AppState;
use cms_core::extension::{NoModules, RuntimeFuture};
use cms_core::public::Renderer;
use cms_core::releases::{LoadedRelease, ReleaseLoader};
use cms_theme::ThemeRenderer;
use common::{Session, TestApp, setup_with_renderer};
use serde_json::{Value, json};

fn themes_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
}

fn all_themes() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(themes_dir())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("theme.toml").is_file())
        .collect();
    dirs.sort();
    dirs
}

/// WCAG 2.x relative luminance of `#rrggbb`.
fn luminance(hex: &str) -> f64 {
    let hex = hex.trim_start_matches('#');
    assert_eq!(hex.len(), 6, "use #rrggbb colours in tokens ({hex})");
    let channel = |i: usize| {
        let c = f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap()) / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(0) + 0.7152 * channel(2) + 0.0722 * channel(4)
}

fn contrast(a: &str, b: &str) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Text/background pairs every theme uses (theme.css), checked at AA (4.5:1)
/// in light and dark. Pairs whose tokens a theme doesn't define are skipped.
const PAIRS: &[(&str, &str)] = &[
    ("text", "bg"),
    ("muted", "bg"),
    ("accent", "bg"),
    ("accent-hover", "bg"),
    ("text", "surface"),
    ("muted", "surface"),
    ("accent", "surface"),
    // Button text on the accent (search buttons).
    ("bg", "accent"),
    ("bg", "accent-hover"),
    ("masthead-text", "masthead"),
];

#[test]
fn every_theme_meets_wcag_aa_contrast() {
    let themes = all_themes();
    assert!(themes.len() >= 2, "a default and a second theme");
    for dir in themes {
        let tokens: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("tokens.json")).unwrap())
                .unwrap();
        for scheme in ["light", "dark"] {
            let colors = &tokens["color"][scheme];
            assert!(colors.is_object(), "{}: no color.{scheme}", dir.display());
            for (fg, bg) in PAIRS {
                let (Some(f), Some(b)) = (colors[fg].as_str(), colors[bg].as_str()) else {
                    continue;
                };
                let ratio = contrast(f, b);
                assert!(
                    ratio >= 4.5,
                    "{} {scheme}: {fg} on {bg} is {ratio:.2}:1",
                    dir.display()
                );
            }
            // Focus rings and input borders: 3:1 against the page (non-text, 1.4.11).
            for ui in ["focus", "muted"] {
                let ratio = contrast(colors[ui].as_str().unwrap(), colors["bg"].as_str().unwrap());
                assert!(
                    ratio >= 3.0,
                    "{} {scheme}: {ui} is {ratio:.2}:1",
                    dir.display()
                );
            }
        }
    }
}

#[test]
fn themes_share_the_section_contracts() {
    // A switch keeps page-level section lists and template choices working:
    // every section type and template of the default theme exists in each theme.
    let names = |dir: &Path, sub: &str| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir.join(sub))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    let default = themes_dir().join("default");
    for dir in all_themes() {
        let theme = cms_theme::theme::Theme::load(&dir).unwrap();
        for sub in ["sections", "templates", "blocks"] {
            for name in names(&default, sub) {
                assert!(
                    dir.join(sub).join(&name).is_file(),
                    "{} lacks {sub}/{name}",
                    dir.display()
                );
            }
        }
        // Same settings per section, so saved settings stay valid.
        let reference = cms_theme::theme::Theme::load(&default).unwrap();
        for name in names(&default, "sections") {
            let kind = name.trim_end_matches(".jinja");
            let a: Vec<_> = reference.schema(kind).unwrap().settings.keys().collect();
            let b: Vec<_> = theme.schema(kind).unwrap().settings.keys().collect();
            assert_eq!(a, b, "{}: {kind} settings differ", dir.display());
        }
    }
}

fn doc(text: &str) -> Value {
    json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": text}]}]})
}

async fn create(app: &TestApp, s: &Session, type_id: &str, body: Value) -> Value {
    let res = app
        .call(
            Method::POST,
            &format!("/api/v1/objects/{type_id}"),
            Some(s),
            Some(body),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()
}

/// The M1 fixture routes: home, a post, a page, a category archive, a tag
/// archive, search, and a 404.
async fn seed(app: &TestApp, s: &Session) -> Vec<(String, StatusCode)> {
    let cat = app
        .call(
            Method::POST,
            "/api/v1/terms/core.category",
            Some(s),
            Some(json!({"name": "Travel"})),
        )
        .await
        .json();
    let tag = app
        .call(
            Method::POST,
            "/api/v1/terms/core.tag",
            Some(s),
            Some(json!({"name": "Coast"})),
        )
        .await
        .json();
    let post = create(
        app,
        s,
        "core.article",
        json!({"title": "Walking the coast", "status": "published",
               "published_at": "2025-06-07T09:00:00Z", "body": doc("Sand and sea."),
               "categories": [cat["id"]], "tags": [tag["id"]]}),
    )
    .await;
    let page = create(
        app,
        s,
        "core.page",
        json!({"title": "About", "status": "published", "body": doc("Who we are.")}),
    )
    .await;
    vec![
        ("/".into(), StatusCode::OK),
        (post["path"].as_str().unwrap().into(), StatusCode::OK),
        (page["path"].as_str().unwrap().into(), StatusCode::OK),
        ("/category/travel".into(), StatusCode::OK),
        ("/tag/coast".into(), StatusCode::OK),
        ("/search?q=coast".into(), StatusCode::OK),
        ("/no-such-page".into(), StatusCode::NOT_FOUND),
    ]
}

fn assert_page(theme: &str, path: &str, html: &str) {
    for needed in [
        "<html lang=\"en\">",
        "<a class=\"skip-link\" href=\"#main\">",
        "<main id=\"main\"",
        "<link rel=\"stylesheet\" href=\"/_theme/theme.",
        "<nav class=\"site-nav\" aria-label=\"Main\">",
    ] {
        assert!(html.contains(needed), "{theme} {path}: no {needed}");
    }
    assert_eq!(html.matches("<h1").count(), 1, "{theme} {path}: one h1");
}

#[tokio::test]
async fn every_fixture_route_renders_under_each_theme() {
    for (i, dir) in all_themes().into_iter().enumerate() {
        let renderer = Arc::new(ThemeRenderer::load(&dir).unwrap());
        let id = renderer.theme().id.clone();
        let app = setup_with_renderer(&format!("themes_routes_{i}"), Some(renderer)).await;
        let s = app.admin().await;
        for (path, status) in seed(&app, &s).await {
            let res = app.get(&path).await;
            assert_eq!(res.status, status, "{id} {path}");
            assert!(res.headers.contains_key(header::CONTENT_SECURITY_POLICY));
            assert_page(&id, &path, &res.text());
        }
        if id == "ledger" {
            let home = app.get("/").await.text();
            assert!(home.contains("class=\"site-header masthead\""));
            assert!(home.contains("<ol class=\"cards\">"));
        }
    }
}

/// Loads a release's theme (no modules): what `cms-deploy`'s loader does for
/// the theme half.
struct ThemeLoader;

impl ReleaseLoader for ThemeLoader {
    fn load<'a>(
        &'a self,
        _state: &'a AppState,
        dir: &'a Path,
        _release_id: &'a str,
    ) -> RuntimeFuture<'a, anyhow::Result<LoadedRelease>> {
        Box::pin(async move {
            let theme = dir.join("theme");
            let renderer: Option<Arc<dyn Renderer>> = if theme.join("theme.toml").is_file() {
                Some(Arc::new(ThemeRenderer::load(&theme)?))
            } else {
                None
            };
            Ok(LoadedRelease {
                runtime: Arc::new(NoModules),
                renderer,
            })
        })
    }
}

#[tokio::test]
async fn switching_themes_is_a_release_without_restart() {
    let renderer = Arc::new(ThemeRenderer::load(&themes_dir().join("default")).unwrap());
    let app = setup_with_renderer("themes_switch", Some(renderer)).await;
    let admin = app.admin().await;
    seed(&app, &admin).await;

    // Without a release loader nothing can be deployed.
    app.step_up(&admin).await;
    let res = app
        .call(
            Method::POST,
            "/api/v1/appearance/theme",
            Some(&admin),
            Some(json!({"theme": "ledger"})),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        res.text()
    );
    app.state.set_release_loader(Arc::new(ThemeLoader));

    let list = app
        .call(Method::GET, "/api/v1/appearance/themes", Some(&admin), None)
        .await
        .json();
    assert_eq!(list["active"], "default");
    let ids: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&"default") && ids.contains(&"ledger"),
        "{ids:?}"
    );

    // Editors can't; admins need a fresh step-up; unknown and active ids are refused.
    app.user("ed@example.com", cms_core::auth::Role::Editor)
        .await;
    let ed = app.login("ed@example.com").await;
    let res = app
        .call(Method::GET, "/api/v1/appearance/themes", Some(&ed), None)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let fresh = app.login("admin@example.com").await;
    let res = app
        .call(
            Method::POST,
            "/api/v1/appearance/theme",
            Some(&fresh),
            Some(json!({"theme": "ledger"})),
        )
        .await;
    assert_eq!(res.json()["error"]["code"], "step_up_required");
    for (theme, status) in [
        ("nope", StatusCode::UNPROCESSABLE_ENTITY),
        ("default", StatusCode::CONFLICT),
    ] {
        let res = app
            .call(
                Method::POST,
                "/api/v1/appearance/theme",
                Some(&admin),
                Some(json!({ "theme": theme })),
            )
            .await;
        assert_eq!(res.status, status, "{theme}: {}", res.text());
    }

    let before = app.get("/").await.text();
    assert!(!before.contains("masthead"));
    let res = app
        .call(
            Method::POST,
            "/api/v1/appearance/theme",
            Some(&admin),
            Some(json!({"theme": "ledger"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let switched = res.json();
    let release_id = switched["release_id"].as_str().unwrap().to_string();
    assert!(
        switched["change_request_id"]
            .as_str()
            .unwrap()
            .starts_with("cr_")
    );

    // The same process now serves the new theme: no restart.
    let after = app.get("/").await.text();
    assert!(after.contains("class=\"site-header masthead\""), "{after}");
    let release = app
        .call(
            Method::GET,
            &format!("/api/v1/releases/{release_id}"),
            Some(&admin),
            None,
        )
        .await
        .json();
    assert_eq!(release["status"], "active");
    let list = app
        .call(Method::GET, "/api/v1/appearance/themes", Some(&admin), None)
        .await
        .json();
    assert_eq!(list["active"], "ledger");
    // The release carries the theme; email follows the active theme's directory.
    let info = app.state.renderer().info().unwrap();
    assert_eq!(info.id, "ledger");
    assert!(info.dir.unwrap().ends_with("theme"));
    // The new stylesheet is served; the old one is gone with its theme.
    let css = after
        .split("<link rel=\"stylesheet\" href=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert_eq!(app.get(css).await.status, StatusCode::OK);

    // Rolling the release back restores the default theme, again in-process.
    let res = app
        .call(
            Method::POST,
            &format!("/api/v1/releases/{release_id}/rollback"),
            Some(&admin),
            Some(json!({"reason": "prefer the old look"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(!app.get("/").await.text().contains("masthead"));
    // And switching again works (the artifact for the same switch is reused).
    let res = app
        .call(
            Method::POST,
            "/api/v1/appearance/theme",
            Some(&admin),
            Some(json!({"theme": "ledger"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(app.get("/").await.text().contains("masthead"));
}
