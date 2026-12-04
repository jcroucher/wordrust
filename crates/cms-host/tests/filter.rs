//! Filters (E08-08) end to end: the `shaper` fixture module filters the
//! default theme's navigation and SEO meta while a page renders.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cms_core::AppState;
use cms_core::error::ApiError;
use cms_core::extension::filter;
use cms_core::extension::registry::NAVIGATION_ITEMS;
use cms_core::public::{Page, Renderer};
use cms_host::{LoadedModule, WasmRuntime};
use cms_theme::ThemeRenderer;
use common::*;
use serde_json::{Map, Value, json};

/// Room for a loaded test machine; the SPIN case shows the deadline still stops a filter.
const TEST_DEADLINE: Duration = Duration::from_millis(250);

fn install_shaper(state: &AppState, fail_closed: bool) {
    let mut manifest = manifest("shaper");
    for sub in &mut manifest.subscribes.filters {
        sub.fail_closed = fail_closed.then_some(true);
    }
    let mut rt = WasmRuntime::new(&Default::default(), "test-release")
        .unwrap()
        .with_filter_deadline(TEST_DEADLINE);
    let m = LoadedModule::load(rt.engine(), manifest, &wasm("shaper"), None).unwrap();
    rt.add(m).unwrap();
    state
        .install_runtime(Arc::new(rt))
        .expect("the registry builds");
}

fn theme() -> ThemeRenderer {
    ThemeRenderer::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default"))
        .unwrap()
}

async fn page(state: &AppState, admin: &cms_core::objects::Actor, title: &str) -> Value {
    let Value::Object(input) = json!({ "title": title, "status": "published" }) else {
        unreachable!()
    };
    cms_core::objects::create(state, admin, "core.page", &input)
        .await
        .unwrap()
}

async fn render(state: &AppState, page: Page) -> Result<String, ApiError> {
    let res = theme().render(state, page).await?;
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    Ok(String::from_utf8(body.to_vec()).unwrap())
}

fn title_tag(html: &str) -> &str {
    let start = html.find("<title>").expect("a <title>") + "<title>".len();
    &html[start..start + html[start..].find("</title>").unwrap()]
}

#[tokio::test]
async fn filters_shape_the_navigation_and_seo_of_a_rendered_page() {
    let site = site("flt_shape").await;
    install_shaper(&site.state, false);
    let about = page(&site.state, &site.admin, "About").await;

    let html = render(&site.state, Page::Home { page: 1 }).await.unwrap();
    assert!(
        html.contains(r#"href="/about""#),
        "the page link stays: {html}"
    );
    assert!(
        html.contains(r#"href="/events""#),
        "the filter added a link"
    );
    assert!(
        title_tag(&html).ends_with(" | Shaped"),
        "{}",
        title_tag(&html)
    );

    // An item page gets its own SEO run; the menu filter's link appears once.
    let html = render(
        &site.state,
        Page::Object {
            type_id: "core.page".into(),
            object: about,
        },
    )
    .await
    .unwrap();
    assert!(
        title_tag(&html).starts_with("About"),
        "{}",
        title_tag(&html)
    );
    assert!(title_tag(&html).ends_with(" | Shaped"));
    assert_eq!(html.matches(r#"href="/events""#).count(), 1);
}

#[tokio::test]
async fn a_failing_filter_is_skipped_and_the_page_still_renders() {
    for word in ["TRAP", "SPIN", "ERR", "BAD", "WRITE"] {
        let site = site(&format!("flt_skip_{}", word.to_lowercase())).await;
        install_shaper(&site.state, false);
        let title = format!("A {word} page");
        let item = page(&site.state, &site.admin, &title).await;
        let before = filter::skipped();

        let started = Instant::now();
        let html = render(
            &site.state,
            Page::Object {
                type_id: "core.page".into(),
                object: item,
            },
        )
        .await
        .unwrap_or_else(|e| panic!("{word}: the page failed to render: {e:?}"));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{word}: took {:?}",
            started.elapsed()
        );
        // Both filters were skipped: their input passed through.
        assert!(html.contains(&title), "{word}: the page's own link stays");
        assert!(
            !html.contains(r#"href="/events""#),
            "{word}: nav filter output used"
        );
        assert!(
            !html.contains("javascript:"),
            "{word}: an unsafe link got through"
        );
        assert!(
            !title_tag(&html).contains("Shaped"),
            "{word}: SEO filter output used"
        );
        assert!(filter::skipped() >= before + 2, "{word}: skips counted");
        if word == "WRITE" {
            assert_eq!(
                count(&site.state, "SELECT count(*) FROM obj_events_event").await,
                0,
                "a filter's snapshot is read-only"
            );
        }
    }
}

#[tokio::test]
async fn a_fail_closed_filter_fails_the_request() {
    let closed = site("flt_closed").await;
    install_shaper(&closed.state, true);
    page(&closed.state, &closed.admin, "A TRAP page").await;
    let err = render(&closed.state, Page::Home { page: 1 })
        .await
        .expect_err("fail_closed propagates");
    assert_eq!(err.code, "filter_failed");
    assert_eq!(err.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);

    // A filter that works is fine either way.
    let ok = site("flt_closed_ok").await;
    install_shaper(&ok.state, true);
    page(&ok.state, &ok.admin, "About").await;
    let html = render(&ok.state, Page::Home { page: 1 }).await.unwrap();
    assert!(html.contains(r#"href="/events""#));
}

#[tokio::test]
async fn an_identical_input_in_one_request_runs_once() {
    let site = site("flt_memo").await;
    install_shaper(&site.state, false);
    let state = &site.state;
    let invocations = || state.active().metrics.snapshot().invocations;
    let items = json!([{ "title": "About", "path": "/about", "children": [] }]);
    let other = json!([{ "title": "Contact", "path": "/contact", "children": [] }]);
    let valid = |_: &Value, out: &Value| cms_core::menus::valid_nav_items(out);

    let before = invocations();
    let outputs = filter::with_memo(async {
        let a = filter::apply(state, NAVIGATION_ITEMS, items.clone(), valid).await;
        let b = filter::apply(state, NAVIGATION_ITEMS, items.clone(), valid).await;
        let c = filter::apply(state, NAVIGATION_ITEMS, other.clone(), valid).await;
        (a.unwrap(), b.unwrap(), c.unwrap())
    })
    .await;
    assert_eq!(
        invocations() - before,
        2,
        "same input once, other input once"
    );
    assert_eq!(outputs.0, outputs.1);
    assert_eq!(outputs.0.as_array().unwrap().len(), 2);

    // A new request starts with an empty memo; no memo at all runs every time.
    let before = invocations();
    filter::with_memo(filter::apply(state, NAVIGATION_ITEMS, items.clone(), valid))
        .await
        .unwrap();
    filter::apply(state, NAVIGATION_ITEMS, items.clone(), valid)
        .await
        .unwrap();
    filter::apply(state, NAVIGATION_ITEMS, items, valid)
        .await
        .unwrap();
    assert_eq!(invocations() - before, 3);
}

#[tokio::test]
async fn filter_output_is_checked_against_the_contract() {
    let ok = json!([{ "title": "A", "path": "/a", "children": [
        { "title": "B", "path": "https://example.com/b", "children": [] }
    ] }]);
    assert!(cms_core::menus::valid_nav_items(&ok));
    for bad in [
        json!({ "items": [] }),
        json!([{ "title": "A", "path": "javascript:alert(1)", "children": [] }]),
        json!([{ "title": "A", "path": "//evil.example", "children": [] }]),
        json!([{ "title": "", "path": "/a", "children": [] }]),
        json!([{ "title": "A", "path": "/a", "children": [], "html": "<b>" }]),
        json!([{ "title": "A", "path": "/a", "children": [
            { "title": "B", "path": "/b", "children": [
                { "title": "C", "path": "/c", "children": [
                    { "title": "D", "path": "/d", "children": [] }
                ] }
            ] }
        ] }]),
    ] {
        assert!(!cms_core::menus::valid_nav_items(&bad), "{bad}");
    }
    let many: Vec<Value> = (0..201)
        .map(|i| json!({ "title": format!("L{i}"), "path": "/x", "children": [] }))
        .collect();
    assert!(!cms_core::menus::valid_nav_items(&Value::Array(many)));

    let seo = |m: &Map<String, Value>| Value::Object(m.clone());
    let Value::Object(base) = json!({
        "title": "T", "description": "D", "canonical": "https://site.example/t",
        "noindex": false, "type": "website", "image": { "url": "/media/x.png" },
    }) else {
        unreachable!()
    };
    let input = seo(&base);
    assert!(cms_theme::valid_seo(&input, &input));
    let mut moved = base.clone();
    moved.insert("canonical".into(), json!("https://site.example/elsewhere"));
    assert!(
        cms_theme::valid_seo(&input, &seo(&moved)),
        "same origin is fine"
    );
    let mut no_canonical = base.clone();
    no_canonical.insert("canonical".into(), Value::Null);
    let without = seo(&no_canonical);
    assert!(
        !cms_theme::valid_seo(&without, &input),
        "a page without one can't gain one"
    );
    for (key, value) in [
        ("title", json!("")),
        ("canonical", json!("javascript:alert(1)")),
        ("canonical", json!("https://elsewhere.example/t")),
        ("noindex", json!("no")),
        ("type", json!("video")),
        ("image", json!({ "url": "https://elsewhere.example/x.png" })),
        ("extra", json!(1)),
    ] {
        let mut changed = base.clone();
        changed.insert(key.into(), value);
        assert!(!cms_theme::valid_seo(&input, &seo(&changed)), "{key}");
    }
}
