//! The T0 plugin importers in a real import (E16c): the plugin fixture's
//! export and dump import its redirect rules, forms, messages and SEO; the
//! CPT UI types wait for their schemas, then import with their ACF values;
//! and a re-run duplicates nothing.

mod common;

use std::path::{Path, PathBuf};

use cms_core::import::plugins::Found;
use cms_core::import::{self, Options};
use cms_core::{AppState, server};
use common::{TestApp, setup};
use serde_json::Value;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/wp-plugins")
        .join(name)
}

async fn run(t: &TestApp) -> import::report::Report {
    let (_, report) = import::run_local_with(
        &t.state,
        None,
        &fixture("site.xml"),
        None,
        Some(&fixture("site.sql")),
        Options::default(),
    )
    .await
    .unwrap();
    report
}

fn count(r: &import::report::Report, k: &str) -> u64 {
    r.counts.get(k).copied().unwrap_or(0)
}

async fn scalar<T>(t: &TestApp, sql: &'static str) -> T
where
    T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
{
    sqlx::query_scalar(sql)
        .fetch_one(&t.state.pool)
        .await
        .unwrap()
}

/// A theme offering text and form sections to pages, as the bundled ones do.
struct Sections;

impl cms_core::public::Renderer for Sections {
    fn render<'a>(
        &'a self,
        state: &'a AppState,
        page: cms_core::public::Page,
    ) -> cms_core::public::RenderFuture<'a> {
        cms_core::public::PlaceholderRenderer.render(state, page)
    }

    fn page_sections(&self) -> Value {
        serde_json::json!({ "items": [{ "type": "text" }, { "type": "form" }], "colors": [] })
    }
}

#[tokio::test]
async fn the_plugin_fixture_imports_with_its_plugins() {
    let base = common::setup_with_renderer("t0_import", Some(std::sync::Arc::new(Sections))).await;
    base.admin().await;
    let r = run(&base).await;

    // Redirection: two exact rules and one prefix rule.
    assert_eq!(count(&r, "redirect_rules"), 3, "{:#?}", r.counts);
    let prefix: String = scalar(
        &base,
        "SELECT target FROM redirect_rules WHERE match = 'prefix'",
    )
    .await;
    assert_eq!(prefix, "/news");
    // CF7 and Flamingo: both forms, and the three messages under theirs.
    assert_eq!(count(&r, "forms"), 2);
    assert_eq!(count(&r, "form_submissions"), 3);
    let filed: i64 = scalar(
        &base,
        "SELECT count(*) FROM form_submissions s JOIN forms f ON f.id = s.form_id WHERE f.origin LIKE 'cf7:%' AND f.title = 'Contact form 1'",
    )
    .await;
    assert_eq!(filed, 3);
    // SEO: fields the type has, the rest under ext.seo, and the templates.
    let (noindex, canonical): (bool, Option<String>) = sqlx::query_as(
        "SELECT noindex, ext->'seo'->>'canonical' FROM obj_core_article WHERE title = 'Yoast two'",
    )
    .fetch_one(&base.state.pool)
    .await
    .unwrap();
    assert!(noindex);
    assert_eq!(
        canonical.as_deref(),
        Some("https://fixture.example.test/yoast-one/")
    );
    let keyphrase: Option<String> = scalar(
        &base,
        "SELECT ext->'seo'->>'focus_keyphrase' FROM obj_core_article WHERE title = 'Yoast one'",
    )
    .await;
    assert_eq!(keyphrase.as_deref(), Some("harbour"));
    // The pages' CF7 shortcodes became form sections naming their forms.
    let book: Value = scalar(
        &base,
        "SELECT ext->'sections' FROM obj_core_page WHERE title = 'Book'",
    )
    .await;
    let form = book
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["type"] == "form")
        .unwrap_or_else(|| panic!("{book:#}"));
    let slug: String = scalar(
        &base,
        "SELECT slug FROM forms WHERE title = 'Event booking'",
    )
    .await;
    assert_eq!(form["settings"]["form"], slug.as_str());
    assert!(
        book.to_string().contains("Book a seat."),
        "the text around it stays"
    );
    let templates: Value = scalar(
        &base,
        "SELECT value FROM settings WHERE key = 'seo.templates'",
    )
    .await;
    assert!(
        templates["types"]["core.article"]["title"].is_string(),
        "keyed by the type posts became: {templates}"
    );
    // Events wait for their type: skipped, saying why.
    let events: i64 = scalar(
        &base,
        "SELECT count(*) FROM import_id_map WHERE wp_type = 'event'",
    )
    .await;
    assert_eq!(events, 0);

    // The schema change request merged: the types are on the site.
    let found = Found::read_file(&fixture("site.sql")).unwrap();
    let missing = found.missing_schemas(&base.state.types());
    assert!(
        missing.contains_key("schemas/site.event.toml"),
        "{:?}",
        missing.keys()
    );
    let dir = std::env::temp_dir()
        .join("wordrust-test")
        .join("t0_import_schemas");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("site")).unwrap();
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    for e in walk(&core) {
        let to = dir.join(e.strip_prefix(&core).unwrap());
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(&e, to).unwrap();
    }
    for (path, toml) in &missing {
        std::fs::write(dir.join(path.trim_start_matches("schemas/")), toml).unwrap();
    }
    let types = cms_core::types::TypeRegistry::load(&dir).unwrap();
    cms_core::db::migrate(&base.state.pool, &types)
        .await
        .unwrap();
    let state = AppState::with_renderer(
        base.state.config.clone(),
        base.state.pool.clone(),
        types,
        std::sync::Arc::new(Sections),
    );
    let t = TestApp {
        app: server::app(state.clone()),
        state,
    };

    let r = run(&t).await;
    // The events now import, with their ACF values.
    let (capacity, organiser): (i32, Option<String>) = sqlx::query_as(
        "SELECT capacity, organiser_name FROM obj_site_event WHERE title = 'Harbour lights'",
    )
    .fetch_one(&t.state.pool)
    .await
    .unwrap();
    assert_eq!(capacity, 120);
    assert!(organiser.is_some());
    // ACF's HTML became a rich-text document.
    let details: Value = scalar(
        &t,
        "SELECT details FROM obj_site_event WHERE title = 'Harbour lights'",
    )
    .await;
    assert_eq!(details["type"], "doc", "{details}");
    assert!(details.to_string().contains("Second paragraph."));
    // Nothing doubled.
    assert_eq!(count(&r, "redirect_rules"), 0, "{:#?}", r.counts);
    assert_eq!(count(&r, "redirect_rules_unchanged"), 3);
    assert_eq!(count(&r, "forms"), 0);
    assert_eq!(count(&r, "forms_updated"), 2);
    assert_eq!(count(&r, "form_submissions_unchanged"), 3);
    let forms: i64 = scalar(&t, "SELECT count(*) FROM forms").await;
    assert_eq!(forms, 2);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else if p.extension().is_some_and(|x| x == "toml") {
            out.push(p);
        }
    }
    out
}

#[tokio::test]
async fn a_migration_shows_what_the_plugins_hold_and_proposes_their_types() {
    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode, header};
    let t = setup("t0_migration").await;
    let s = t.admin().await;
    let boundary = "t0-boundary";
    let mut body = Vec::new();
    for (name, file) in [("wxr", "site.xml"), ("users", "site.sql")] {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(&std::fs::read(fixture(file)).unwrap());
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let res = t
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/migrations")
                .header(header::COOKIE, &s.cookie)
                .header("x-csrf-token", &s.csrf)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let id = res.json()["id"].as_str().unwrap().to_string();

    // What the plugins held is kept beside the migration, owner-only.
    let dir = import::migration::dir(&t.state, id.parse().unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join("plugins.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let m = t
        .call(
            Method::GET,
            &format!("/api/v1/migrations/{id}"),
            Some(&s),
            None,
        )
        .await
        .json();
    let p = &m["plugins"];
    for plugin in [
        "acf",
        "cpt-ui",
        "yoast",
        "rank-math",
        "redirection",
        "cf7",
        "flamingo",
    ] {
        assert!(
            p["summary"][plugin].is_object(),
            "{plugin}: {}",
            p["summary"]
        );
    }
    assert!(
        p["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["status"] == "mapped" || i["status"] == "reported")
    );
    assert!(
        p["missing_schemas"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "schemas/site.event.toml")
    );
    // The plan says why events wait, and the SEO importer has its meta.
    let event = m["plan"]["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["from"] == "event")
        .unwrap();
    assert_eq!(event["action"], "skip");
    assert!(
        event["reason"].as_str().unwrap().contains("site.event"),
        "{event}"
    );
    let focus = m["plan"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["post_type"] == "post" && r["from"] == "_yoast_wpseo_focuskw")
        .unwrap();
    assert_eq!(
        (focus["action"].as_str(), focus["origin"].as_str()),
        (Some("skip"), Some("plugin"))
    );

    // Proposing the types opens one change request for the builder.
    let res = t
        .call(
            Method::POST,
            &format!("/api/v1/migrations/{id}/plugin-schemas"),
            Some(&s),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    let cr = res.json()["change_request"].as_str().unwrap().to_string();
    let job: serde_json::Value = sqlx::query_scalar(
        "SELECT convert_from(payload, 'UTF8')::jsonb FROM jobs WHERE name = 'builder.schemas.add'",
    )
    .fetch_one(&t.state.pool)
    .await
    .unwrap();
    assert_eq!(job["change_request"], cr.as_str());
    assert!(job["files"]["schemas/site.event.toml"].is_string());
    let m = t
        .call(
            Method::GET,
            &format!("/api/v1/migrations/{id}"),
            Some(&s),
            None,
        )
        .await
        .json();
    assert_eq!(m["plugins"]["change_request"]["id"], cr.as_str());
}

/// The admin's Import page path: the dump is cut to its accounts before the
/// run, so the plugin importers read it first.
#[tokio::test]
async fn an_import_over_http_brings_the_plugins_too() {
    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode, header};
    let t = setup("t0_http").await;
    let s = t.admin().await;
    let boundary = "t0-http";
    let mut body = Vec::new();
    for (name, file) in [("wxr", "site.xml"), ("users", "site.sql")] {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(&std::fs::read(fixture(file)).unwrap());
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let res = t
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/imports/wxr")
                .header(header::COOKIE, &s.cookie)
                .header("x-csrf-token", &s.csrf)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    let run_id = res.json()["run_id"].as_str().unwrap().to_string();
    let mut run = Value::Null;
    for _ in 0..400 {
        run = t
            .call(
                Method::GET,
                &format!("/api/v1/imports/{run_id}"),
                Some(&s),
                None,
            )
            .await
            .json();
        if matches!(run["status"].as_str(), Some("done" | "failed")) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(run["status"], "done", "{run:#}");
    assert_eq!(
        run["report"]["counts"]["forms"], 2,
        "{:#}",
        run["report"]["counts"]
    );
    assert_eq!(run["report"]["counts"]["form_submissions"], 3);
    assert_eq!(run["report"]["counts"]["redirect_rules"], 3);
}
