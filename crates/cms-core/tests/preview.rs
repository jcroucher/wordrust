//! Change-request previews (E11-06): gated access, the token flow, `noindex`,
//! and production data never showing in a preview.

mod common;

use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::AppState;
use cms_core::auth::Role;
use cms_core::extension::RuntimeFuture;
use cms_core::objects::{self, Actor};
use cms_core::preview::{self, PreviewFactory};
use common::{Session, TestApp};
use serde_json::json;

/// Opens a preview from another test schema (standing in for the preview DB).
struct Fake(AppState);

impl PreviewFactory for Fake {
    fn open<'a>(
        &'a self,
        _main: &'a AppState,
        _cr: &'a str,
        _bundle: &'a Path,
    ) -> RuntimeFuture<'a, anyhow::Result<AppState>> {
        let state = self.0.clone();
        Box::pin(async move { Ok(state) })
    }
}

async fn publish(state: &AppState, title: &str) {
    let admin = cms_core::users::create(
        &state.pool,
        cms_core::users::NewUser {
            email: &format!("{}@example.invalid", title.replace(' ', "-").to_lowercase()),
            display_name: "",
            role: Role::Admin,
            password: None,
        },
    )
    .await
    .unwrap();
    let actor = Actor {
        id: admin.id,
        role: Role::Admin,
    };
    let input = json!({ "title": title, "status": "published" });
    for ty in ["core.page", "core.article"] {
        objects::create(state, &actor, ty, input.as_object().unwrap())
            .await
            .unwrap();
    }
}

/// The main app with the preview routes merged in, plus a built bundle for `cr_1`.
async fn setup(name: &str) -> (TestApp, axum::Router) {
    let main = common::setup(&format!("{name}_main")).await;
    let preview_app = common::setup(&format!("{name}_prev")).await;
    publish(&main.state, "Production only").await;
    publish(&preview_app.state, "Preview only").await;
    let bundle = preview::bundle_dir(&main.state.config.data_root().releases(), "cr_1");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(bundle.join("preview.json"), r#"{"build_id":"b1"}"#).unwrap();
    let routes = preview::router(
        main.state.clone(),
        Arc::new(Fake(preview_app.state.clone())),
    )
    .unwrap();
    let app = main.app.clone().merge(routes);
    (main, app)
}

async fn send(app: &axum::Router, req: Request<Body>) -> common::Res {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let body = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    common::Res {
        status,
        headers,
        body,
    }
}

fn get(path: &str, cookies: &[&str]) -> Request<Body> {
    let mut req = Request::builder().method(Method::GET).uri(path);
    if !cookies.is_empty() {
        req = req.header(header::COOKIE, cookies.join("; "));
    }
    req.body(Body::empty()).unwrap()
}

async fn mint(app: &axum::Router, s: &Session, cr: &str) -> common::Res {
    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("/preview/{cr}"))
        .header(header::COOKIE, &s.cookie)
        .header("x-csrf-token", &s.csrf)
        .body(Body::empty())
        .unwrap();
    send(app, req).await
}

#[tokio::test]
async fn previews_need_an_editor_session_and_a_token() {
    let (t, app) = setup("prev_gate").await;
    // Anonymous: denied.
    let res = send(&app, get("/preview/cr_1/", &[])).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.headers["x-robots-tag"], "noindex, nofollow");
    assert_eq!(
        res.headers[header::CONTENT_SECURITY_POLICY],
        preview::PREVIEW_CSP
    );

    // An author can't mint or open previews.
    t.user("author@example.com", Role::Author).await;
    let author = t.login("author@example.com").await;
    assert_eq!(
        mint(&app, &author, "cr_1").await.status,
        StatusCode::FORBIDDEN
    );

    // An admin without a token: denied.
    let admin = t.admin().await;
    let res = send(&app, get("/preview/cr_1/", &[&admin.cookie])).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // Minting without CSRF: refused.
    let req = Request::builder()
        .method(Method::POST)
        .uri("/preview/cr_1")
        .header(header::COOKIE, &admin.cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, req).await.status, StatusCode::FORBIDDEN);

    // No build yet: 404.
    assert_eq!(
        mint(&app, &admin, "cr_2").await.status,
        StatusCode::NOT_FOUND
    );
    // A path-unsafe id: 404.
    assert_eq!(
        mint(&app, &admin, "..%2Fx").await.status,
        StatusCode::NOT_FOUND
    );

    // A token for cr_1 doesn't open cr_2.
    let minted = mint(&app, &admin, "cr_1").await;
    assert_eq!(minted.status, StatusCode::OK, "{}", minted.text());
    let url = minted.json()["url"].as_str().unwrap().to_string();
    let token = url.split("t=").nth(1).unwrap();
    let res = send(
        &app,
        get(&format!("/preview/cr_2/?t={token}"), &[&admin.cookie]),
    )
    .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_token_becomes_a_cookie_and_the_preview_shows_only_preview_data() {
    let (t, app) = setup("prev_flow").await;
    let admin = t.admin().await;
    let url = mint(&app, &admin, "cr_1").await.json()["url"]
        .as_str()
        .unwrap()
        .to_string();

    let res = send(&app, get(&url, &[&admin.cookie])).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), "/preview/cr_1/");
    let set_cookie = res.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(set_cookie.contains("Path=/preview/cr_1/") && set_cookie.contains("HttpOnly"));
    let preview_cookie = set_cookie.split(';').next().unwrap().to_string();

    let res = send(
        &app,
        get("/preview/cr_1/", &[&admin.cookie, &preview_cookie]),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.headers["x-robots-tag"], "noindex, nofollow");
    assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    // Sandboxed into an opaque origin: no `allow-same-origin`.
    let csp = res.headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(
        csp.starts_with("sandbox ") && !csp.contains("allow-same-origin"),
        "{csp}"
    );
    let html = res.text();
    assert!(html.contains("Preview only"), "{html}");
    assert!(
        !html.contains("Production only"),
        "production data leaked into the preview"
    );

    // The page itself, by its path inside the preview.
    let res = send(
        &app,
        get(
            "/preview/cr_1/preview-only/",
            &[&admin.cookie, &preview_cookie],
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let res = send(
        &app,
        get(
            "/preview/cr_1/production-only/",
            &[&admin.cookie, &preview_cookie],
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    // The cookie alone isn't enough: the editor session is still required.
    let res = send(&app, get("/preview/cr_1/", &[&preview_cookie])).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    // The production site is unaffected.
    let res = t.get("/production-only/").await;
    assert_eq!(res.status, StatusCode::OK);
}

/// E09b-05: a change-request preview never delivers email externally, even
/// when its state has SMTP configured and selected.
#[tokio::test]
async fn a_preview_never_delivers_email_even_with_smtp_configured() {
    use cms_core::email;
    use common::smtp::FakeSmtp;

    let smtp = FakeSmtp::start(&[], None).await;
    let port = smtp.port;
    let main = common::setup("prev_email_main").await;
    let preview_app =
        common::setup_with_config("prev_email_prev", |c| common::use_smtp(c, port, None)).await;
    let queue = |state: AppState| async move {
        let mut tx = state.pool.begin().await.unwrap();
        let id = email::enqueue(
            &mut tx,
            Some("events"),
            "core.test",
            "real.person@example.com",
            &json!({ "sent_by": "agent" }),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    };
    // Control: the same state sends through SMTP before it serves as a preview.
    let id = queue(preview_app.state.clone()).await;
    email::deliver(&preview_app.state, id, false).await.unwrap();
    assert_eq!(smtp.messages().len(), 1);

    let bundle = preview::bundle_dir(&main.state.config.data_root().releases(), "cr_1");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(bundle.join("preview.json"), r#"{"build_id":"b1"}"#).unwrap();
    let routes = preview::router(
        main.state.clone(),
        Arc::new(Fake(preview_app.state.clone())),
    )
    .unwrap();
    let app = main.app.clone().merge(routes);
    let admin = main.admin().await;
    let url = mint(&app, &admin, "cr_1").await.json()["url"]
        .as_str()
        .unwrap()
        .to_string();
    let res = send(&app, get(&url, &[&admin.cookie])).await;
    let preview_cookie = res.headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let res = send(
        &app,
        get("/preview/cr_1/", &[&admin.cookie, &preview_cookie]),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    // Once opened as a preview, the state only captures.
    assert!(preview_app.state.email_capture_only());
    let id = queue(preview_app.state.clone()).await;
    email::deliver(&preview_app.state, id, false).await.unwrap();
    let e = email::find(&preview_app.state.pool, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(e.status, "captured");
    assert_eq!(smtp.messages().len(), 1, "nothing more reached SMTP");
}
