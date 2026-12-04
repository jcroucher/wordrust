//! M1 theme engine: tokens → a hashed stylesheet (E06-06), blocks, snippets
//! and module slots (E06-07), the strict CSP and island scripts (E06-08).
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::{StatusCode, header};
use base64::Engine;
use cms_core::AppState;
use cms_core::error::ApiResult;
use cms_core::extension::{Invocation, Manifest, ModuleRuntime, Outcome, RuntimeFuture};
use cms_theme::ThemeRenderer;
use cms_theme::theme::Theme;
use common::{TestApp, setup_with_renderer};
use sha2::Digest;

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

/// A fresh copy of the default theme under `name`, changed by `edit`.
fn variant(name: &str, edit: impl FnOnce(&Path)) -> PathBuf {
    let dir = std::env::temp_dir().join("wordrust-test/themes").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&default_theme(), &dir);
    edit(&dir);
    dir
}

async fn app(name: &str, theme: &Path) -> TestApp {
    let renderer = Arc::new(ThemeRenderer::load(theme).unwrap());
    setup_with_renderer(name, Some(renderer)).await
}

fn stylesheet_href(html: &str) -> String {
    let start = html.find("<link rel=\"stylesheet\" href=\"").unwrap() + 29;
    html[start..start + html[start..].find('"').unwrap()].to_string()
}

#[tokio::test]
async fn tokens_compile_to_a_hashed_cacheable_stylesheet() {
    let app = app("engine_css", &default_theme()).await;
    let home = app.get("/").await;
    assert_eq!(home.status, StatusCode::OK);
    let html = home.text();
    assert!(!html.contains("<style"), "no inline styles under the CSP");
    let href = stylesheet_href(&html);
    assert!(
        regex::Regex::new(r"^/_theme/theme\.[0-9a-f]{16}\.css$")
            .unwrap()
            .is_match(&href),
        "{href}"
    );
    let css = app.get(&href).await;
    assert_eq!(css.status, StatusCode::OK);
    assert_eq!(css.headers[header::CONTENT_TYPE], "text/css; charset=utf-8");
    assert!(
        css.headers[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let text = css.text();
    assert!(
        text.starts_with(":root {\n  --color-bg: #ffffff;"),
        "{text}"
    );
    assert!(text.contains("@media (prefers-color-scheme: dark)"));
    assert!(text.contains(".u-bg-surface { background-color: var(--color-surface); }"));
    assert!(text.contains(".fx-25 { --fx: 25%; }"));
    assert!(text.contains(".skip-link"), "the base stylesheet follows");
    // Unknown names 404 and aren't cached.
    let missing = app.get("/_theme/theme.0000000000000000.css").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[test]
fn a_token_change_changes_the_css_and_its_hash() {
    let before = Theme::load(&default_theme()).unwrap();
    let dir = variant("token-change", |d| {
        let path = d.join("tokens.json");
        let tokens = std::fs::read_to_string(&path)
            .unwrap()
            .replace("\"accent\": \"#0b5cad\"", "\"accent\": \"#7a1fa2\"");
        std::fs::write(&path, tokens).unwrap();
    });
    let after = Theme::load(&dir).unwrap();
    assert_ne!(before.stylesheet(), after.stylesheet());
    let name = after.stylesheet().trim_start_matches("/_theme/");
    let css = String::from_utf8(after.asset(name).unwrap().bytes.to_vec()).unwrap();
    assert!(css.contains("--color-accent: #7a1fa2;"));
    // The same input always gives the same name.
    assert_eq!(
        before.stylesheet(),
        Theme::load(&default_theme()).unwrap().stylesheet()
    );
}

/// The default theme's token block, as committed in
/// `tests/snapshots/default-tokens.css`. Regenerate with `UPDATE_SNAPSHOTS=1`.
#[test]
fn default_tokens_css_snapshot() {
    let tokens: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(default_theme().join("tokens.json")).unwrap(),
    )
    .unwrap();
    let css = cms_theme::tokens::to_css(&tokens).unwrap();
    let snap = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/default-tokens.css");
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::create_dir_all(snap.parent().unwrap()).unwrap();
        std::fs::write(&snap, &css).unwrap();
    }
    assert_eq!(css, std::fs::read_to_string(&snap).unwrap());
}

#[test]
fn unknown_token_references_fail_the_build() {
    let in_css = variant("bad-var", |d| {
        let path = d.join("assets/theme.css");
        let mut css = std::fs::read_to_string(&path).unwrap();
        css.push_str("\n.x { color: var(--color-nope); }\n");
        std::fs::write(&path, css).unwrap();
    });
    let err = format!("{:#}", Theme::load(&in_css).err().unwrap());
    assert!(
        err.contains("unknown token reference --color-nope"),
        "{err}"
    );

    let in_setting = variant("bad-setting", |d| {
        std::fs::write(
            d.join("templates/404.json"),
            r#"{"sections": [{"id": "header", "type": "site-header"}, {"id": "notice", "type": "notice"},
               {"id": "footer", "type": "site-footer", "settings": {"background": "plaid"}}]}"#,
        )
        .unwrap();
    });
    let err = format!("{:#}", Theme::load(&in_setting).err().unwrap());
    assert!(err.contains("templates/404.json"), "{err}");
    assert!(err.contains("unknown token reference \"plaid\""), "{err}");
}

#[tokio::test]
async fn blocks_and_snippets_render() {
    let dir = variant("blocks", |d| {
        std::fs::write(
            d.join("templates/404.json"),
            r#"{"sections": [{"id": "header", "type": "site-header"}, {"id": "notice", "type": "notice"},
               {"id": "footer", "type": "site-footer", "settings": {"background": "surface"}, "blocks": [
                 {"id": "a", "type": "footer-link", "settings": {"label": "Privacy <policy>", "url": "/privacy"}},
                 {"id": "b", "type": "footer-link", "settings": {"label": "Mastodon", "url": "https://social.example/@me"}}
               ]}]}"#,
        )
        .unwrap();
    });
    let app = app("engine_blocks", &dir).await;
    let res = app.get("/nowhere").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let html = res.text();
    assert!(html.contains(r#"<footer class="site-footer u-bg-surface""#));
    assert!(
        html.contains(
            r#"<li data-cms-id="part/footer/a"><a href="/privacy">Privacy &lt;policy&gt;</a></li>"#
        ),
        "{html}"
    );
    assert!(html.contains(r#"<a href="https://social.example/@me">Mastodon</a>"#));
    // The head comes from snippets/head-meta.jinja.
    assert!(html.contains("<title>Page not found – My Site</title>"));

    // A block type the section doesn't allow, a bad block setting, a missing block file.
    for (name, edit) in [
        (
            "block-not-allowed",
            r#"{"id": "a", "type": "notice", "settings": {}}"#,
        ),
        (
            "block-bad-url",
            r#"{"id": "a", "type": "footer-link", "settings": {"url": "javascript:alert(1)"}}"#,
        ),
    ] {
        let dir = variant(name, |d| {
            std::fs::write(
                d.join("templates/404.json"),
                format!(
                    r#"{{"sections": [{{"id": "header", "type": "site-header"}}, {{"id": "footer", "type": "site-footer", "blocks": [{edit}]}}]}}"#
                ),
            )
            .unwrap();
        });
        assert!(Theme::load(&dir).is_err(), "{name} loaded");
    }
    let missing = variant("block-missing", |d| {
        std::fs::remove_file(d.join("blocks/footer-link.jinja")).unwrap();
    });
    let err = format!("{:#}", Theme::load(&missing).err().unwrap());
    assert!(err.contains("no blocks/footer-link.jinja"), "{err}");
    // A layout must keep the slots.
    let no_slots = variant("no-slots", |d| {
        let path = d.join("layouts/default.jinja");
        let src = std::fs::read_to_string(&path)
            .unwrap()
            .replace("{{ slots.head }}", "");
        std::fs::write(path, src).unwrap();
    });
    let err = format!("{:#}", Theme::load(&no_slots).err().unwrap());
    assert!(err.contains("must render {{ slots.head }}"), "{err}");
}

/// Modules with only manifests: enough for slots.
struct Manifests(Vec<Manifest>);

impl ModuleRuntime for Manifests {
    fn manifests(&self) -> Vec<Manifest> {
        self.0.clone()
    }

    fn invoke<'a>(
        &'a self,
        _state: &'a AppState,
        _invocation: Invocation,
    ) -> RuntimeFuture<'a, ApiResult<Outcome>> {
        Box::pin(async { unreachable!("no invocations in these tests") })
    }
}

fn manifest(id: &str, caps: &str, theme: &str) -> Manifest {
    toml::from_str(&format!(
        "id = \"{id}\"\nversion = \"1.0.0\"\ncontract = \"cms@1\"\nlicense = \"MIT\"\ncapabilities = [{caps}]\n{theme}"
    ))
    .unwrap()
}

const SLOTS: &str = r#"
[[theme.slots]]
slot = "head"
kind = "meta"
name = "verification"
content = "abc123"

[[theme.slots]]
slot = "head"
kind = "link"
rel = "preconnect"
href = "https://tiles.example"

[[theme.slots]]
slot = "body_end"
kind = "island"
src = "/_modules/seo/widget.js"
integrity = "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="
"#;

#[tokio::test]
async fn modules_contribute_typed_slot_entries_once() {
    let app = app("engine_slots", &default_theme()).await;
    // Two modules ask for the same head entry: it's rendered once.
    app.state
        .install_runtime(Arc::new(Manifests(vec![
            manifest("seo", "\"render:inject\"", SLOTS),
            manifest("verify", "\"render:inject\"", SLOTS),
        ])))
        .unwrap();
    let html = app.get("/").await.text();
    assert_eq!(
        html.matches(r#"<meta name="verification" content="abc123">"#)
            .count(),
        1,
        "{html}"
    );
    let head = &html[..html.find("</head>").unwrap()];
    assert!(head.contains(r#"<link rel="preconnect" href="https://tiles.example">"#));
    let body = &html[html.find("</main>").unwrap()..];
    assert!(body.contains(
        r#"<script type="module" src="/_modules/seo/widget.js" integrity="sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="></script>"#
    ));
    // Every <script> on the page is an island with an integrity hash.
    for tag in html
        .match_indices("<script")
        .map(|(i, _)| &html[i..i + html[i..].find('>').unwrap()])
    {
        assert!(
            tag.contains("type=\"module\" src=\"/") && tag.contains("integrity=\"sha"),
            "{tag}"
        );
    }

    // Without render:inject, or with a raw script, the registry refuses the modules.
    let errors = app
        .state
        .install_runtime(Arc::new(Manifests(vec![manifest("seo", "", SLOTS)])))
        .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| e.to_string().contains("render:inject")),
        "{errors:?}"
    );
    let raw = "[[theme.slots]]\nslot = \"head\"\nkind = \"script\"\ncontent = \"alert(1)\"\n";
    assert!(
        app.state
            .install_runtime(Arc::new(Manifests(vec![manifest(
                "seo",
                "\"render:inject\"",
                raw
            )])))
            .is_err()
    );
    // The page still has the earlier, valid set.
    assert!(app.get("/").await.text().contains("abc123"));
}

#[tokio::test]
async fn pages_carry_a_strict_csp_and_islands_with_sri() {
    let app = app("engine_csp", &default_theme()).await;
    for path in ["/", "/nowhere", "/search?q=x"] {
        let res = app.get(path).await;
        let csp = res.headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(csp.contains("script-src 'self';"), "{path}: {csp}");
        assert!(csp.contains("style-src 'self';"), "{csp}");
        assert!(!csp.contains("unsafe-inline") && !csp.contains("unsafe-eval"));
        assert!(!csp.contains("nonce-"), "no nonce unless the page uses one");
        assert!(
            !res.text().contains(" style=\""),
            "{path}: no inline style attributes"
        );
    }
    // The default theme's navigation island: hashed URL, SRI matches the bytes.
    let html = app.get("/").await.text();
    let start = html.find("<script type=\"module\" src=\"").unwrap() + 27;
    let src = &html[start..start + html[start..].find('"').unwrap()];
    assert!(
        src.starts_with("/_theme/nav.") && src.ends_with(".js"),
        "{src}"
    );
    let integrity_at = html[start..].find("integrity=\"").unwrap() + start + 11;
    let integrity = &html[integrity_at..integrity_at + html[integrity_at..].find('"').unwrap()];
    let js = app.get(src).await;
    assert_eq!(js.status, StatusCode::OK);
    assert_eq!(
        js.headers[header::CONTENT_TYPE],
        "text/javascript; charset=utf-8"
    );
    let expected = format!(
        "sha384-{}",
        base64::engine::general_purpose::STANDARD.encode(sha2::Sha384::digest(&js.body))
    );
    assert_eq!(integrity, expected);
}

#[tokio::test]
async fn an_inline_script_needs_the_request_nonce() {
    let dir = variant("nonce", |d| {
        let path = d.join("sections/notice.jinja");
        let mut src = std::fs::read_to_string(&path).unwrap();
        src.push_str("<script nonce=\"{{ csp_nonce }}\">document.documentElement.dataset.ok = '1'</script>\n");
        std::fs::write(path, src).unwrap();
    });
    let app = app("engine_nonce", &dir).await;
    let first = app.get("/nowhere").await;
    let second = app.get("/nowhere").await;
    let nonce_of = |res: &common::Res| {
        let csp = res.headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .to_string();
        let at = csp.find("'nonce-").unwrap() + 7;
        let nonce = csp[at..at + csp[at..].find('\'').unwrap()].to_string();
        assert!(res.text().contains(&format!("<script nonce=\"{nonce}\">")));
        nonce
    };
    assert_ne!(
        nonce_of(&first),
        nonce_of(&second),
        "a fresh nonce per request"
    );
}
