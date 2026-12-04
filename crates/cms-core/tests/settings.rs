//! Settings screens (E07-08): site settings, permalink settings (E04-10) and
//! module settings with write-only secrets.
mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use cms_core::AppState;
use cms_core::auth::Role;
use cms_core::error::ApiResult;
use cms_core::extension::{Invocation, Manifest, ModuleRuntime, Outcome, RuntimeFuture};
use common::{Session, TestApp, setup};
use serde_json::{Value, json};

async fn patch(app: &TestApp, s: &Session, body: Value) -> common::Res {
    app.call(Method::PATCH, "/api/v1/settings", Some(s), Some(body))
        .await
}

#[tokio::test]
async fn site_settings_read_and_update() {
    let app = setup("settings_site").await;
    let admin = app.admin().await;
    app.user("ed@example.com", Role::Editor).await;
    let ed = app.login("ed@example.com").await;
    let res = app
        .call(Method::GET, "/api/v1/settings", Some(&ed), None)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let s = app
        .call(Method::GET, "/api/v1/settings", Some(&admin), None)
        .await
        .json();
    assert_eq!(s["site"]["title"], "My Site");
    assert_eq!(s["site"]["url"], "http://test.local");
    assert_eq!(s["site"]["timezone"], "UTC");
    assert_eq!(s["site"]["registration"], false);
    let article = s["permalinks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["type"] == "core.article")
        .unwrap();
    assert_eq!(article["pattern"], "/{yyyy}/{mm}/{slug}");
    assert_eq!(article["editable"], true);
    let page = s["permalinks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["type"] == "core.page")
        .unwrap();
    assert_eq!(page["editable"], false);

    let res = patch(
        &app,
        &admin,
        json!({"site": {"title": "Harbour Arts", "tagline": "Art by the sea", "timezone": "Australia/Sydney", "locale": "en-AU", "registration": true}}),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let s = res.json();
    assert_eq!(s["site"]["title"], "Harbour Arts");
    assert_eq!(s["site"]["timezone"], "Australia/Sydney");
    assert_eq!(s["site"]["locale"], "en-AU");
    assert_eq!(s["site"]["registration"], true);
    // The public site uses it at once.
    assert!(app.get("/feed").await.text().contains("Harbour Arts"));

    for (body, field) in [
        (json!({"site": {"timezone": "Mars/Base"}}), None),
        (json!({"site": {"timezone": "nowhere"}}), Some("timezone")),
        (json!({"site": {"locale": "English"}}), Some("locale")),
        (json!({"site": {"title": ""}}), Some("title")),
        (json!({"site": {"url": "https://x.example"}}), Some("url")),
        (
            json!({"site": {"registration": "yes"}}),
            Some("registration"),
        ),
    ] {
        let res = patch(&app, &admin, body.clone()).await;
        match field {
            // Shape-valid zones are accepted ([I] no tz database in core).
            None => assert_eq!(res.status, StatusCode::OK, "{body}"),
            Some(f) => {
                assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
                assert!(
                    res.json()["error"]["fields"][f].is_string(),
                    "{}",
                    res.text()
                );
            }
        }
    }
    // A failed update changed nothing.
    let s = app
        .call(Method::GET, "/api/v1/settings", Some(&admin), None)
        .await
        .json();
    assert_eq!(s["site"]["title"], "Harbour Arts");
}

async fn article(app: &TestApp, s: &Session, title: &str, published_at: &str) -> Value {
    let res = app
        .call(
            Method::POST,
            "/api/v1/objects/core.article",
            Some(s),
            Some(json!({"title": title, "status": "published", "published_at": published_at})),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()
}

#[tokio::test]
async fn permalink_changes_reroute_and_redirect() {
    let app = setup("settings_permalinks").await;
    let admin = app.admin().await;
    let a = article(&app, &admin, "Hello there", "2025-06-07T09:00:00Z").await;
    assert_eq!(a["path"], "/2025/06/hello-there");
    let draft = app
        .call(
            Method::POST,
            "/api/v1/objects/core.article",
            Some(&admin),
            Some(json!({"title": "Unfinished"})),
        )
        .await
        .json();

    let res = patch(
        &app,
        &admin,
        json!({"permalinks": {"core.article": "/news/{slug}"}}),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["rerouted"], 2);
    assert_eq!(app.get("/news/hello-there").await.status, StatusCode::OK);
    let old = app.get("/2025/06/hello-there").await;
    assert_eq!(old.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(old.location(), "/news/hello-there");
    // New items follow the pattern; drafts were re-routed without redirects.
    let b = article(&app, &admin, "Second post", "2025-07-01T09:00:00Z").await;
    assert_eq!(b["path"], "/news/second-post");
    let d = app
        .call(
            Method::GET,
            &format!(
                "/api/v1/objects/core.article/{}",
                draft["id"].as_str().unwrap()
            ),
            Some(&admin),
            None,
        )
        .await
        .json();
    assert_eq!(d["path"], "/news/unfinished");

    // Pages keep their tree-based addresses; bad patterns are refused.
    for body in [
        json!({"permalinks": {"core.page": "/{slug}"}}),
        json!({"permalinks": {"core.article": "/{yyyy}"}}),
        json!({"permalinks": {"core.article": "/{title}/{slug}"}}),
        json!({"permalinks": {"nope.type": "/{slug}"}}),
    ] {
        let res = patch(&app, &admin, body.clone()).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }

    // A pattern that would put an article on a page's address changes nothing.
    let page = app
        .call(
            Method::POST,
            "/api/v1/objects/core.page",
            Some(&admin),
            Some(json!({"title": "Second post", "status": "published"})),
        )
        .await
        .json();
    assert_eq!(page["path"], "/second-post");
    let res = patch(
        &app,
        &admin,
        json!({"permalinks": {"core.article": "/{slug}"}}),
    )
    .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
    assert_eq!(app.get("/news/hello-there").await.status, StatusCode::OK);
    let s = app
        .call(Method::GET, "/api/v1/settings", Some(&admin), None)
        .await
        .json();
    let pattern = s["permalinks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["type"] == "core.article")
        .unwrap()["pattern"]
        .clone();
    assert_eq!(pattern, "/news/{slug}");

    // Back to the default (null): the dated address again, the news one redirects.
    let res = patch(&app, &admin, json!({"permalinks": {"core.article": null}})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(app.get("/2025/06/hello-there").await.status, StatusCode::OK);
    assert_eq!(
        app.get("/news/hello-there").await.location(),
        "/2025/06/hello-there"
    );
    assert!(app.state.permalinks().is_empty());
    // The setting survives a restart: a new state loads it.
    patch(
        &app,
        &admin,
        json!({"permalinks": {"core.article": "/{yyyy}/{slug}"}}),
    )
    .await;
    let fresh = AppState::new(
        app.state.config.clone(),
        app.state.pool.clone(),
        (*app.state.active().types).clone(),
    );
    cms_core::site_settings::load_permalinks(&fresh)
        .await
        .unwrap();
    assert_eq!(fresh.permalinks()["core.article"], "/{yyyy}/{slug}");
}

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
        Box::pin(async { unreachable!() })
    }
}

const MODULE: &str = r#"
id = "events"
version = "1.0.0"
contract = "cms@1"
license = "MIT"
description = "Events with RSVPs."

[settings]
reminder_hours = { type = "int", default = 24, min = 1, max = 168, label = "Reminder (hours before)" }
style = { type = "select", options = ["streets", "satellite"], default = "streets" }
enabled = { type = "bool", default = true }
api_token = { type = "secret", label = "Map API token", help = "From your map provider." }
"#;

#[tokio::test]
async fn module_settings_form_and_write_only_secrets() {
    let app = setup("settings_modules").await;
    let admin = app.admin().await;
    app.state
        .install_runtime(Arc::new(Manifests(vec![toml::from_str(MODULE).unwrap()])))
        .unwrap();
    let s = app
        .call(Method::GET, "/api/v1/settings", Some(&admin), None)
        .await
        .json();
    let module = &s["modules"][0];
    assert_eq!(module["id"], "events");
    let fields = module["fields"].as_array().unwrap();
    let field = |k: &str| fields.iter().find(|f| f["key"] == k).unwrap().clone();
    assert_eq!(field("reminder_hours")["value"], 24);
    assert_eq!(field("reminder_hours")["label"], "Reminder (hours before)");
    assert_eq!(field("reminder_hours")["max"], 168);
    assert_eq!(field("style")["options"], json!(["streets", "satellite"]));
    assert_eq!(field("api_token")["set"], false);
    assert!(field("api_token").get("value").is_none());

    let put = |body: Value| {
        app.call(
            Method::PUT,
            "/api/v1/settings/modules/events",
            Some(&admin),
            Some(body),
        )
    };
    let res =
        put(json!({"reminder_hours": 48, "style": "satellite", "api_token": "tok-SECRET-123"}))
            .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let text = res.text();
    assert!(
        !text.contains("tok-SECRET-123"),
        "the secret never comes back"
    );
    let form = res.json();
    let after = form["fields"].as_array().unwrap();
    let get = |k: &str| after.iter().find(|f| f["key"] == k).unwrap().clone();
    assert_eq!(get("reminder_hours")["value"], 48);
    assert_eq!(get("api_token")["set"], true);
    // Nor in GET /settings, nor stored in plain text, nor in the audit log.
    let all = app
        .call(Method::GET, "/api/v1/settings", Some(&admin), None)
        .await
        .text();
    assert!(!all.contains("tok-SECRET-123"));
    let stored: Value =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'module.events.api_token'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert!(!stored.to_string().contains("tok-SECRET-123"));
    assert!(stored["sealed"].as_str().unwrap().starts_with("wrs1."));
    let audit: Vec<Value> = sqlx::query_scalar("SELECT details FROM audit_log")
        .fetch_all(&app.state.pool)
        .await
        .unwrap();
    assert!(!format!("{audit:?}").contains("tok-SECRET-123"));
    // Core can read it back (for capabilities).
    let plain = cms_core::site_settings::module_secret(&app.state, "events", "api_token")
        .await
        .unwrap();
    assert_eq!(plain.as_deref(), Some("tok-SECRET-123"));
    // A sealed value moved to another key doesn't open.
    sqlx::query("INSERT INTO settings (key, value) VALUES ('module.events.other', $1)")
        .bind(&stored)
        .execute(&app.state.pool)
        .await
        .unwrap();
    assert!(
        cms_core::site_settings::module_secret(&app.state, "events", "other")
            .await
            .is_err()
    );

    // Invalid values, unknown keys and modules are refused.
    for body in [
        json!({"reminder_hours": 0}),
        json!({"reminder_hours": "x"}),
        json!({"style": "lunar"}),
        json!({"nope": 1}),
        json!({"api_token": ""}),
    ] {
        let res = put(body.clone()).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
    let res = app
        .call(
            Method::PUT,
            "/api/v1/settings/modules/ghost",
            Some(&admin),
            Some(json!({})),
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    // null clears a secret and resets a value to its default.
    let form = put(json!({"api_token": null, "reminder_hours": null}))
        .await
        .json();
    let after = form["fields"].as_array().unwrap();
    let get = |k: &str| after.iter().find(|f| f["key"] == k).unwrap().clone();
    assert_eq!(get("api_token")["set"], false);
    assert_eq!(get("reminder_hours")["value"], 24);
}
