//! Renders every default-theme template against a seeded database.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_theme::ThemeRenderer;
use common::{Session, TestApp, setup_with_renderer};
use serde_json::{Value, json};

const PNG_1X1: [u8; 67] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn default_theme() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default")
}

async fn app_with(name: &str, theme: &Path) -> (TestApp, Arc<ThemeRenderer>) {
    let renderer = Arc::new(ThemeRenderer::load(theme).unwrap());
    let app = setup_with_renderer(name, Some(renderer.clone())).await;
    (app, renderer)
}

fn doc(text: &str) -> Value {
    json!({"type": "doc", "content": [
        {"type": "heading", "attrs": {"level": 2}, "content": [{"type": "text", "text": "Intro"}]},
        {"type": "paragraph", "content": [{"type": "text", "text": text}]}
    ]})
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

async fn page(app: &TestApp, path: &str) -> (StatusCode, String) {
    let res = app.get(path).await;
    (res.status, res.text())
}

async fn upload_png(app: &TestApp, s: &Session) -> Value {
    let boundary = "XBOUNDARYX";
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"dot.png\"\r\nContent-Type: image/png\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(&PNG_1X1);
    body.extend_from_slice(
        format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"alt\"\r\n\r\nA red dot\r\n--{boundary}--\r\n")
            .as_bytes(),
    );
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/media")
        .header(header::COOKIE, &s.cookie)
        .header("x-csrf-token", &s.csrf)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();
    let res = app.send(req).await;
    assert!(res.status.is_success(), "{}", res.text());
    res.json()
}

#[tokio::test]
async fn article_renders_with_seo_terms_and_featured_image() {
    let (app, _) = app_with("theme_article", &default_theme()).await;
    let s = app.admin().await;
    let cat = app
        .call(
            Method::POST,
            "/api/v1/terms/core.category",
            Some(&s),
            Some(json!({"name": "Travel"})),
        )
        .await
        .json();
    let image = upload_png(&app, &s).await;
    let post = create(
        &app,
        &s,
        "core.article",
        json!({
            "title": "Walking the coast",
            "status": "published",
            "published_at": "2025-06-07T09:00:00Z",
            "body": doc("Sand & sea, all day long."),
            "categories": [cat["id"]],
            "featured_image": image["id"],
            "seo_description": "A long walk."
        }),
    )
    .await;
    let (status, html) = page(&app, post["path"].as_str().unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        html.contains("<title>Walking the coast – My Site</title>"),
        "{html}"
    );
    assert!(html.contains(r#"<meta name="description" content="A long walk.">"#));
    assert!(
        html.contains(
            r#"<link rel="canonical" href="http://test.local/2025/06/walking-the-coast">"#
        )
    );
    assert!(html.contains("<h1>Walking the coast</h1>"));
    assert!(html.contains("7 June 2025"));
    assert!(html.contains("<h2>Intro</h2><p>Sand &amp; sea, all day long.</p>"));
    assert!(html.contains(r#"href="/category/travel">Travel</a>"#));
    assert!(html.contains(&format!(
        r#"src="/media/{}/"#,
        image["sha256"].as_str().unwrap()
    )));
    assert!(html.contains(r#"alt="A red dot""#));
    assert!(html.contains(r##"<a class="skip-link" href="#main">"##));
    assert!(html.contains(r#"<main id="main""#));
    // The AST never reaches the page.
    assert!(!html.contains(r#""type":"doc""#));
}

/// DoD 1.4: a featured image renders as `<picture>` with AVIF/WebP sources and
/// a `srcset`, every candidate URL serves, and alt text and focal point carry
/// through. A private featured image doesn't render.
#[tokio::test]
async fn featured_image_renders_variants_and_srcset() {
    use std::io::Cursor;
    let (app, _) = app_with("theme_srcset", &default_theme()).await;
    let s = app.admin().await;
    let img = image::RgbImage::from_fn(900, 600, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
    });
    let mut jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
        .unwrap();
    let boundary = "XBOUNDARYX";
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"coast.jpg\"\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(&jpeg);
    body.extend_from_slice(
        format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"alt\"\r\n\r\nWaves on rocks\r\n--{boundary}--\r\n")
            .as_bytes(),
    );
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/media")
        .header(header::COOKIE, &s.cookie)
        .header("x-csrf-token", &s.csrf)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();
    let image = app.send(req).await.json();
    let sha = image["sha256"].as_str().unwrap();
    let id = image["id"].as_str().unwrap();
    app.call(
        Method::PATCH,
        &format!("/api/v1/media/{id}"),
        Some(&s),
        Some(json!({"focal": {"x": 0.5, "y": 0.2}})),
    )
    .await;
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Coast", "status": "published", "published_at": "2025-06-07T09:00:00Z",
               "featured_image": image["id"]}),
    )
    .await;
    let (status, html) = page(&app, post["path"].as_str().unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("<picture><source type="), "{html}");
    assert!(html.contains(r#"<source type="image/webp""#));
    assert!(html.contains(&format!("/media/{sha}/v/640.webp 640w")));
    assert!(html.contains(&format!("/media/{sha}/v/320.jpg 320w")));
    assert!(html.contains(r#"sizes="(min-width: 48rem) 45rem, calc(100vw - 3rem)""#));
    assert!(html.contains(r#"alt="Waves on rocks""#));
    assert!(html.contains(r#"width="900" height="600""#));
    assert!(html.contains(r#"fetchpriority="high""#));
    assert!(html.contains("fx-50 fy-20"), "focal point as classes");
    // Every srcset candidate serves.
    let mut urls: Vec<String> = Vec::new();
    for part in html.split("srcset=\"").skip(1) {
        let set = part.split('"').next().unwrap();
        for cand in set.split(", ") {
            urls.push(cand.split(' ').next().unwrap().to_string());
        }
    }
    assert!(urls.len() >= 9, "{urls:?}");
    for u in &urls {
        let res = app.get(u).await;
        assert_eq!(res.status, StatusCode::OK, "{u}");
    }

    // Made private, it disappears from the page.
    app.call(
        Method::PATCH,
        &format!("/api/v1/media/{id}"),
        Some(&s),
        Some(json!({"private": true})),
    )
    .await;
    let (_, html) = page(&app, post["path"].as_str().unwrap()).await;
    assert!(!html.contains(sha), "private image leaked");
}

#[tokio::test]
async fn home_lists_posts_with_pagination_and_nav() {
    let (app, _) = app_with("theme_home", &default_theme()).await;
    let s = app.admin().await;
    for i in 1..=11 {
        create(
            &app,
            &s,
            "core.article",
            json!({"title": format!("Post {i:02}"), "status": "published",
                   "published_at": format!("2025-01-{i:02}T10:00:00Z"),
                   "body": doc(&format!("Body of post {i}."))}),
        )
        .await;
    }
    create(
        &app,
        &s,
        "core.page",
        json!({"title": "Contact", "status": "published", "menu_order": 2}),
    )
    .await;
    let about = create(
        &app,
        &s,
        "core.page",
        json!({"title": "About", "status": "published", "menu_order": 1}),
    )
    .await;
    create(
        &app,
        &s,
        "core.page",
        json!({"title": "Team", "status": "published", "parent": about["id"]}),
    )
    .await;
    create(&app, &s, "core.page", json!({"title": "Hidden draft"})).await;

    let (status, html) = page(&app, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Post 11") && html.contains("Post 02"));
    assert!(!html.contains("Post 01"), "page 1 holds 10 posts");
    assert!(html.contains("Body of post 11."), "excerpt from the body");
    assert!(html.contains(r#"rel="next" href="/?page=2""#));
    // Navigation: top-level published pages by menu_order.
    let about_at = html.find(">About<").expect("About in nav");
    let contact_at = html.find(">Contact<").expect("Contact in nav");
    assert!(about_at < contact_at);
    assert!(!html.contains(">Team<") && !html.contains("Hidden draft"));
    assert!(html.contains(r#"<a class="site-title" href="/" aria-current="page">"#));

    let (status, html) = page(&app, "/?page=2").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Post 01") && !html.contains("Post 02"));
    assert!(html.contains(r#"rel="prev" href="/""#));
    assert!(html.contains("<title>Page 2 – My Site</title>"));
}

#[tokio::test]
async fn pages_use_their_template_and_nest() {
    let (app, _) = app_with("theme_pages", &default_theme()).await;
    let s = app.admin().await;
    let parent = create(&app, &s, "core.page", json!({"title": "Services", "status": "published", "template": "full-width", "body": doc("What we do.")})).await;
    let child = create(
        &app,
        &s,
        "core.page",
        json!({"title": "Repairs", "status": "published", "parent": parent["id"]}),
    )
    .await;
    assert_eq!(child["path"], "/services/repairs");

    let (status, html) = page(&app, "/services").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains(r#"class="entry-header container wide""#));
    assert!(html.contains(r#"aria-current="page">Services<"#));
    assert!(!html.contains("<time"), "pages hide the date");
    let (status, html) = page(&app, "/services/repairs").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains(r#"class="entry-header container""#));

    let templates = app
        .call(
            Method::GET,
            "/api/v1/theme/templates?type=core.page",
            Some(&s),
            None,
        )
        .await;
    assert_eq!(templates.json(), json!(["default", "full-width"]));
}

#[tokio::test]
async fn archives_and_not_found_use_the_theme() {
    let (app, _) = app_with("theme_archive", &default_theme()).await;
    let s = app.admin().await;
    let tag = app
        .call(
            Method::POST,
            "/api/v1/terms/core.tag",
            Some(&s),
            Some(json!({"name": "Rust"})),
        )
        .await
        .json();
    create(
        &app,
        &s,
        "core.article",
        json!({"title": "Tagged post", "status": "published", "tags": [tag["id"]]}),
    )
    .await;
    create(
        &app,
        &s,
        "core.article",
        json!({"title": "Untagged post", "status": "published"}),
    )
    .await;

    let (status, html) = page(&app, "/tag/rust").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Tag:</span> Rust</h1>"), "{html}");
    assert!(html.contains("Tagged post") && !html.contains("Untagged post"));

    let (status, html) = page(&app, "/nothing/here").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(html.contains("<h1>Page not found</h1>"));
    assert!(html.contains(r#"<meta name="robots" content="noindex">"#));
    assert!(
        html.contains(r#"class="site-header""#),
        "404 keeps the site chrome"
    );
}

#[tokio::test]
async fn titles_are_escaped() {
    let (app, _) = app_with("theme_escape", &default_theme()).await;
    let s = app.admin().await;
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "<script>alert(1)</script> & co", "slug": "xss", "status": "published"}),
    )
    .await;
    let (_, html) = page(&app, post["path"].as_str().unwrap()).await;
    assert!(!html.contains("<script>alert(1)"));
    assert!(
        html.contains("<h1>&lt;script&gt;alert(1)&lt;&#x2f;script&gt; &amp; co</h1>"),
        "{html}"
    );
    assert!(
        html.contains(
            "<title>&lt;script&gt;alert(1)&lt;&#x2f;script&gt; &amp; co – My Site</title>"
        )
    );
    let (_, home) = page(&app, "/").await;
    assert!(!home.contains("<script>alert(1)"));
}

#[tokio::test]
async fn seo_title_is_used_verbatim() {
    let (app, _) = app_with("theme_seo_title", &default_theme()).await;
    let s = app.admin().await;
    let page_obj = create(
        &app,
        &s,
        "core.page",
        json!({"title": "About", "status": "published", "seo_title": "About Us | Fixture Site"}),
    )
    .await;
    let (_, html) = page(&app, page_obj["path"].as_str().unwrap()).await;
    assert!(
        html.contains("<title>About Us | Fixture Site</title>"),
        "{html}"
    );
}

#[tokio::test]
async fn rich_text_is_cached_per_version() {
    let (app, renderer) = app_with("theme_cache", &default_theme()).await;
    let s = app.admin().await;
    let item = create(
        &app,
        &s,
        "core.page",
        json!({"title": "Cached", "status": "published", "body": doc("First.")}),
    )
    .await;
    let before = renderer.rich_text_renders();
    assert!(page(&app, "/cached").await.1.contains("First."));
    assert!(page(&app, "/cached").await.1.contains("First."));
    assert_eq!(
        renderer.rich_text_renders() - before,
        1,
        "second view is a cache hit"
    );

    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/objects/core.page/{}", item["id"].as_str().unwrap()),
            Some(&s),
            Some(json!({"version": item["version"], "body": doc("Second.")})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(page(&app, "/cached").await.1.contains("Second."));
    assert_eq!(
        renderer.rich_text_renders() - before,
        2,
        "a new version renders again"
    );
}

/// A copy of the default theme with a section that burns through its fuel.
fn heavy_theme() -> PathBuf {
    let dir = std::env::temp_dir().join("wordrust-test/heavy-theme");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&default_theme(), &dir);
    std::fs::write(
        dir.join("sections/heavy.jinja"),
        "{#- schema\nname = \"Heavy\"\n-#}\n{% for i in range(1000) %}{% for j in range(1000) %}{% endfor %}{% endfor %}<p>never</p>",
    )
    .unwrap();
    std::fs::write(
        dir.join("templates/home.json"),
        r#"{"sections": [{"id": "header", "type": "site-header"}, {"id": "heavy", "type": "heavy"}, {"id": "posts", "type": "post-list"}, {"id": "footer", "type": "site-footer"}]}"#,
    )
    .unwrap();
    dir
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

#[tokio::test]
async fn a_section_out_of_fuel_degrades_gracefully() {
    let (app, _) = app_with("theme_fuel", &heavy_theme()).await;
    let (status, html) = page(&app, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        html.contains("<!-- section heavy failed: out of fuel -->"),
        "{html}"
    );
    assert!(!html.contains("never"));
    assert!(
        html.contains(r#"class="post-list"#),
        "later sections still render"
    );
    assert!(html.contains(r#"class="site-footer u-bg-bg""#));
}

#[test]
fn broken_themes_fail_at_load() {
    let dir = std::env::temp_dir().join("wordrust-test/broken-theme");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&default_theme(), &dir);
    std::fs::write(
        dir.join("templates/home.json"),
        r#"{"sections": [{"id": "posts", "type": "post-list", "settings": {"count": 999}}]}"#,
    )
    .unwrap();
    let err = ThemeRenderer::load(&dir).err().expect("invalid setting");
    assert!(format!("{err:#}").contains("out of range"), "{err:#}");

    std::fs::remove_file(dir.join("templates/home.json")).unwrap();
    let err = ThemeRenderer::load(&dir).err().expect("missing template");
    assert!(format!("{err:#}").contains("missing templates/home.json"));
}

#[tokio::test]
async fn an_assigned_menu_replaces_the_page_navigation() {
    let (app, renderer) = app_with("theme_menu", &default_theme()).await;
    assert_eq!(
        cms_core::public::Renderer::menu_locations(renderer.as_ref()),
        [("primary".to_string(), "Main navigation".to_string())]
    );
    let s = app.admin().await;
    let about = create(
        &app,
        &s,
        "core.page",
        json!({"title": "About", "status": "published"}),
    )
    .await;
    create(
        &app,
        &s,
        "core.page",
        json!({"title": "Team", "status": "published"}),
    )
    .await;
    let news = app
        .call(
            Method::POST,
            "/api/v1/terms/core.category",
            Some(&s),
            Some(json!({"name": "News"})),
        )
        .await
        .json();
    // Without a menu, the header lists top-level pages.
    let (_, html) = page(&app, "/").await;
    assert!(html.contains(r#"<a href="/team">Team</a>"#), "{html}");

    let menu = app
        .call(
            Method::POST,
            "/api/v1/menus",
            Some(&s),
            Some(json!({"name": "Main", "items": [
                {"kind": "object", "type": "core.page", "target": about["id"], "label": "About us", "children": [
                    {"kind": "term", "taxonomy": "core.category", "target": news["id"]}
                ]},
                {"kind": "url", "label": "Shop <new>", "url": "https://shop.example/"}
            ]})),
        )
        .await
        .json();
    app.call(
        Method::PUT,
        "/api/v1/menu-locations/primary",
        Some(&s),
        Some(json!({"menu_id": menu["id"]})),
    )
    .await;
    let (_, html) = page(&app, "/").await;
    let nav = &html[html.find(r#"<nav class="site-nav""#).unwrap()..];
    let nav = &nav[..nav.find("</nav>").unwrap()];
    assert!(nav.contains(r#"<a href="/about">About us</a>"#), "{nav}");
    assert!(nav.contains(r#"<ul class="site-nav__sub">"#), "{nav}");
    assert!(
        nav.contains(r#"<a href="/category/news">News</a>"#),
        "{nav}"
    );
    assert!(
        nav.contains(r#"<a href="https://shop.example/">Shop &lt;new&gt;</a>"#),
        "{nav}"
    );
    assert!(
        !nav.contains("Team"),
        "the menu replaces the page list: {nav}"
    );
    let (_, html) = page(&app, "/about").await;
    assert!(html.contains(r#"<a href="/about" aria-current="page">About us</a>"#));
    // A trashed page drops out; its child moves up.
    app.call(
        Method::DELETE,
        &format!(
            "/api/v1/objects/core.page/{}",
            about["id"].as_str().unwrap()
        ),
        Some(&s),
        None,
    )
    .await;
    let (_, html) = page(&app, "/").await;
    assert!(!html.contains("About us"));
    assert!(html.contains(r#"<a href="/category/news">News</a>"#));
}

#[tokio::test]
async fn seo_noindex_share_image_feeds_and_sticky_posts() {
    let (app, _) = app_with("theme_seo", &default_theme()).await;
    let s = app.admin().await;
    let image = upload_png(&app, &s).await;
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Pinned", "status": "published", "published_at": "2020-01-01T00:00:00Z",
               "sticky": true, "noindex": true, "og_image": image["id"]}),
    )
    .await;
    create(
        &app,
        &s,
        "core.article",
        json!({"title": "Fresh", "status": "published"}),
    )
    .await;
    let (_, html) = page(&app, post["path"].as_str().unwrap()).await;
    assert!(
        html.contains(r#"<meta name="robots" content="noindex">"#),
        "{html}"
    );
    assert!(html.contains(r#"<meta property="og:type" content="article">"#));
    assert!(
        html.contains(&format!(
            r#"<meta property="og:image" content="http://test.local/media/{}/"#,
            image["sha256"].as_str().unwrap()
        )),
        "{html}"
    );
    assert!(html.contains(r#"<link rel="alternate" type="application/rss+xml""#));
    assert!(html.contains(r#"href="/feed/atom""#));

    // Sticky first on the home page, marked "Featured".
    let (_, home) = page(&app, "/").await;
    let pinned = home.find(">Pinned<").unwrap();
    let fresh = home.find(">Fresh<").unwrap();
    assert!(pinned < fresh, "sticky sorts first");
    assert!(home.contains(r#"<p class="sticky-label">Featured</p>"#));
    assert!(
        !home.contains(r#"<meta name="robots""#),
        "only the noindex item is noindex"
    );
}

/// E04-08: term archives paginate, and a term with no posts is a 200 with an
/// empty state rather than a 404.
#[tokio::test]
async fn term_archives_paginate_and_an_empty_term_is_a_page() {
    let (app, _) = app_with("theme_term_pages", &default_theme()).await;
    let s = app.admin().await;
    let tag = |name: &str| {
        let (app, s) = (&app, &s);
        let name = name.to_string();
        async move {
            app.call(
                Method::POST,
                "/api/v1/terms/core.tag",
                Some(s),
                Some(json!({ "name": name })),
            )
            .await
            .json()
        }
    };
    let busy = tag("Busy").await;
    tag("Quiet").await;
    for i in 1..=11 {
        create(
            &app,
            &s,
            "core.article",
            json!({"title": format!("Tagged {i:02}"), "status": "published",
                   "published_at": format!("2025-02-{i:02}T10:00:00Z"),
                   "tags": [busy["id"]]}),
        )
        .await;
    }

    let (status, html) = page(&app, "/tag/busy").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Tagged 11") && !html.contains("Tagged 01"));
    assert!(
        html.contains(r#"rel="next" href="/tag/busy?page=2""#),
        "{html}"
    );
    let (status, html) = page(&app, "/tag/busy?page=2").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Tagged 01") && !html.contains("Tagged 02"));
    assert!(html.contains(r#"rel="prev" href="/tag/busy""#), "{html}");

    let (status, html) = page(&app, "/tag/quiet").await;
    assert_eq!(status, StatusCode::OK, "an empty term is still a page");
    assert!(html.contains("Tag:</span> Quiet</h1>"), "{html}");
    assert!(html.contains(r#"<p class="empty">Nothing has been published here yet.</p>"#));
    assert!(!html.contains("Tagged "));
    assert!(!html.contains(r#"rel="next""#));
}

#[tokio::test]
async fn category_archives_include_child_categories() {
    let (app, _) = app_with("theme_child_terms", &default_theme()).await;
    let s = app.admin().await;
    let parent = app
        .call(
            Method::POST,
            "/api/v1/terms/core.category",
            Some(&s),
            Some(json!({"name": "Travel"})),
        )
        .await
        .json();
    let child = app
        .call(
            Method::POST,
            "/api/v1/terms/core.category",
            Some(&s),
            Some(json!({"name": "Italy", "parent_id": parent["id"]})),
        )
        .await
        .json();
    create(
        &app,
        &s,
        "core.article",
        json!({"title": "Rome in a day", "status": "published", "categories": [child["id"]]}),
    )
    .await;
    let (status, html) = page(&app, "/category/travel").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Rome in a day"), "{html}");
}

#[tokio::test]
async fn draft_previews_render_through_the_theme() {
    let (app, _) = app_with("theme_preview", &default_theme()).await;
    let s = app.admin().await;
    let draft = create(&app, &s, "core.page", json!({"title": "Coming soon"})).await;
    let link = app
        .call(
            Method::POST,
            &format!(
                "/api/v1/objects/core.page/{}/preview",
                draft["id"].as_str().unwrap()
            ),
            Some(&s),
            Some(json!({})),
        )
        .await
        .json();
    let res = app.get(link["path"].as_str().unwrap()).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.text().contains("<h1>Coming soon</h1>"));
    assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
}
#[test]
fn an_email_template_with_an_undefined_variable_fails_at_load() {
    let dir = std::env::temp_dir().join("wordrust-test/broken-email-theme");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&default_theme(), &dir);
    assert!(ThemeRenderer::load(&dir).is_ok(), "the default theme loads");
    std::fs::create_dir_all(dir.join("email")).unwrap();
    std::fs::write(
        dir.join("email/core.password-reset.txt"),
        "Reset: {{ reset_link }}",
    )
    .unwrap();
    let err = ThemeRenderer::load(&dir).err().expect("undefined variable");
    let err = format!("{err:#}");
    assert!(
        err.contains("core.password-reset.txt") && err.contains("undefined"),
        "{err}"
    );
}
