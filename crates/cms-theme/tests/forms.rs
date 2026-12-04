//! The form section (E16c-06): a page shows a form from Forms, a visitor
//! submits it as rendered, and an edited form reaches cached pages.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::cache::Caches;
use cms_theme::ThemeRenderer;
use common::{TestApp, setup_with_renderer};
use serde_json::{Value, json};

async fn app(name: &str, theme: &str, cached: bool) -> TestApp {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../themes")
        .join(theme);
    let app = setup_with_renderer(name, Some(Arc::new(ThemeRenderer::load(&dir).unwrap()))).await;
    if cached {
        Caches::enable(&app.state);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !app.state.cache.active() {
            assert!(Instant::now() < deadline, "the cache listener didn't start");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    app
}

fn form(title: &str) -> Value {
    json!({
        "slug": "booking", "title": title, "submit_label": "Book",
        "fields": [
            { "name": "your_name", "type": "text", "label": "Your name", "required": true },
            { "name": "your_email", "type": "email", "label": "Your email", "required": true },
            { "name": "seats", "type": "number", "label": "Seats", "min": 1.0, "max": 10.0 },
            { "name": "session", "type": "select", "label": "Session", "options": ["Morning", "Evening"] },
            { "name": "extras", "type": "checkbox", "label": "Extras", "options": ["Parking", "Dinner"] },
            { "name": "terms", "type": "consent", "label": "I agree to the terms.", "required": true },
            { "name": "proof", "type": "file", "label": "Ticket proof", "file_types": ["pdf", "jpg"] },
        ],
        "mail": [{ "to": "bookings@example.org", "subject": "Booking: {{ fields.your_name }}", "body": "{{ fields.seats }} seats" }],
    })
}

async fn page_with_form(app: &TestApp) -> common::Session {
    let s = app.admin().await;
    let res = app
        .call(
            Method::POST,
            "/api/v1/forms",
            Some(&s),
            Some(form("Event booking")),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let res = app
        .call(
            Method::POST,
            "/api/v1/objects/core.page",
            Some(&s),
            Some(json!({
                "title": "Book", "status": "published",
                "sections": [{ "id": "booking", "type": "form", "settings": { "form": "booking", "heading": "Book a seat" } }],
            })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    s
}

fn attr<'a>(html: &'a str, name: &str) -> &'a str {
    let at = html
        .find(&format!("name=\"{name}\" value=\""))
        .unwrap_or_else(|| panic!("no {name}"));
    let rest = &html[at + name.len() + 15..];
    &rest[..rest.find('"').unwrap()]
}

#[tokio::test]
async fn a_page_shows_the_form_and_takes_a_submission_as_rendered() {
    for theme in ["default", "ledger"] {
        let app = app(&format!("form_section_{theme}"), theme, false).await;
        page_with_form(&app).await;
        let res = app.get("/book").await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        for needle in [
            "action=\"/forms/booking\" method=\"post\" enctype=\"multipart/form-data\"",
            "<h2 id=\"form-booking-title\">Book a seat</h2>",
            "<label for=\"form-booking-your_name\">Your name <span class=\"form__required\">(required)</span></label>",
            "<input id=\"form-booking-your_email\" type=\"email\" name=\"your_email\" required autocomplete=\"email\">",
            "min=\"1.0\" max=\"10.0\"",
            "<legend>Extras</legend>",
            "<input type=\"checkbox\" name=\"terms\" value=\"yes\" required> I agree to the terms.",
            "accept=\".pdf,.jpg\"",
            "name=\"_website\" tabindex=\"-1\" autocomplete=\"off\"",
            "id=\"form-booking-sent\"",
            "<button type=\"submit\" class=\"button\">Book</button>",
        ] {
            assert!(html.contains(needle), "{theme}: no {needle}\n{html}");
        }
        assert_eq!(attr(&html, "_return"), "/book");

        // Posted as a browser would, once the time trap's minimum passed.
        tokio::time::sleep(Duration::from_millis(3100)).await;
        let body: String = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("_t", attr(&html, "_t")),
                ("_return", "/book"),
                ("_website", ""),
                ("your_name", "Ann"),
                ("your_email", "ann@example.org"),
                ("seats", "2"),
                ("session", "Evening"),
                ("extras", "Parking"),
                ("terms", "yes"),
            ])
            .finish();
        let req = Request::builder()
            .method(Method::POST)
            .uri("/forms/booking")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap();
        let res = app.send(req).await;
        assert_eq!(res.status, StatusCode::SEE_OTHER);
        assert_eq!(res.location(), "/book#form-booking-sent");
        let data: Value = sqlx::query_scalar("SELECT data FROM form_submissions")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
        assert_eq!(data["extras"], json!(["Parking"]));
        let subject: String = sqlx::query_scalar("SELECT data->>'subject' FROM emails")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
        assert_eq!(subject, "Booking: Ann");
    }
}

#[tokio::test]
async fn an_edited_form_reaches_cached_pages_and_a_missing_one_renders_nothing() {
    let app = app("form_section_cache", "default", true).await;
    let s = page_with_form(&app).await;
    assert!(
        app.get("/book")
            .await
            .text()
            .contains("<legend>Extras</legend>")
    );
    let list = app
        .call(Method::GET, "/api/v1/forms", Some(&s), None)
        .await
        .json();
    let id = list["items"][0]["id"].as_str().unwrap().to_string();
    let mut edited = form("Event booking");
    edited["fields"][4]["label"] = json!("Add-ons");
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/forms/{id}"),
            Some(&s),
            Some(edited),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if app
            .get("/book")
            .await
            .text()
            .contains("<legend>Add-ons</legend>")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the cached page kept the old form"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/forms/{id}"),
            Some(&s),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let res = app.get("/book").await;
        assert_eq!(res.status, StatusCode::OK);
        if !res.text().contains("<form class=\"form\"") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the deleted form stayed on the page"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
