//! REST API and public-route integration tests against Postgres.
mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::auth::Role;
use cms_core::routes::{self, RedirectTarget};
use common::{Session, TestApp, setup};
use serde_json::{Value, json};

const PNG_1X1: [u8; 67] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn doc(text: &str) -> Value {
    json!({"type": "doc", "content": [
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

async fn patch(app: &TestApp, s: &Session, item: &Value, body: Value) -> common::Res {
    let path = format!(
        "/api/v1/objects/{}/{}",
        item["type"].as_str().unwrap(),
        item["id"].as_str().unwrap()
    );
    app.call(Method::PATCH, &path, Some(s), Some(body)).await
}

#[tokio::test]
async fn login_logout_and_csrf() {
    let app = setup("auth").await;
    app.user("ed@example.com", Role::Editor).await;

    let bad = app
        .call(
            Method::POST,
            "/api/v1/auth/login",
            None,
            Some(json!({"email": "ed@example.com", "password": "nope"})),
        )
        .await;
    assert_eq!(bad.status, StatusCode::UNAUTHORIZED);
    assert_eq!(bad.json()["error"]["code"], "invalid_credentials");

    let s = app.login("ED@example.com").await;
    let me = app
        .call(Method::GET, "/api/v1/auth/me", Some(&s), None)
        .await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["user"]["role"], "editor");
    assert_eq!(me.json()["csrf_token"], s.csrf.as_str());

    // A write without the CSRF header is refused, even with a valid session.
    let no_csrf = Session {
        csrf: String::new(),
        ..s.clone()
    };
    let res = app
        .call(
            Method::POST,
            "/api/v1/objects/core.page",
            Some(&no_csrf),
            Some(json!({"title": "x"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let out = app
        .call(Method::POST, "/api/v1/auth/logout", Some(&s), None)
        .await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    assert!(
        out.headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    let me = app
        .call(Method::GET, "/api/v1/auth/me", Some(&s), None)
        .await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);
    let anon = app.get("/api/v1/objects/core.page").await;
    assert_eq!(anon.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn crud_with_version_conflict_and_validation() {
    let app = setup("crud").await;
    let s = app.admin().await;
    let item = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Hello World", "body": doc("Searchable words")}),
    )
    .await;
    assert_eq!(item["slug"], "hello-world");
    assert_eq!(item["status"], "draft");
    assert_eq!(item["version"], 1);

    let res = patch(
        &app,
        &s,
        &item,
        json!({"version": 1, "title": "Hello again"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["version"], 2);
    assert_eq!(
        res.json()["slug"],
        "hello-world",
        "an existing slug is kept"
    );

    let stale = patch(
        &app,
        &s,
        &item,
        json!({"version": 1, "title": "Lost update"}),
    )
    .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.json()["error"]["code"], "version_conflict");

    let invalid = patch(
        &app,
        &s,
        &item,
        json!({"version": 2, "title": "", "slug": "Not A Slug", "nope": 1}),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    let fields = invalid.json()["error"]["fields"].clone();
    for f in ["title", "slug", "nope"] {
        assert!(fields.get(f).is_some(), "missing error for {f}: {fields}");
    }

    let list = app
        .call(
            Method::GET,
            "/api/v1/objects/core.article?q=searchable",
            Some(&s),
            None,
        )
        .await;
    assert_eq!(list.json()["total"], 1);
    assert_eq!(list.json()["items"][0]["title"], "Hello again");

    let path = format!(
        "/api/v1/objects/core.article/{}",
        item["id"].as_str().unwrap()
    );
    let del = app.call(Method::DELETE, &path, Some(&s), None).await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    let list = app
        .call(Method::GET, "/api/v1/objects/core.article", Some(&s), None)
        .await;
    assert_eq!(list.json()["total"], 0);
    let trash = app
        .call(
            Method::GET,
            "/api/v1/objects/core.article?status=trash",
            Some(&s),
            None,
        )
        .await;
    assert_eq!(trash.json()["total"], 1);

    let revisions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM revisions WHERE object_id = $1::uuid")
            .bind(item["id"].as_str().unwrap())
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(revisions, 3, "create, update, trash");
}

#[tokio::test]
async fn drafts_are_hidden_and_published_items_render() {
    let app = setup("visibility").await;
    let s = app.admin().await;
    let page = create(
        &app,
        &s,
        "core.page",
        json!({"title": "About", "body": doc("hi")}),
    )
    .await;
    assert_eq!(page["path"], "/about");
    assert_eq!(app.get("/about").await.status, StatusCode::NOT_FOUND);

    let res = patch(
        &app,
        &s,
        &page,
        json!({"version": 1, "status": "published"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let public = app.get("/about/").await;
    assert_eq!(public.status, StatusCode::OK);
    assert!(public.text().contains("About"));

    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Dated", "status": "published", "published_at": "2024-02-03T10:00:00Z"}),
    )
    .await;
    assert_eq!(post["path"], "/2024/02/dated");
    assert_eq!(app.get("/2024/02/dated").await.status, StatusCode::OK);

    let scheduled = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Later", "status": "scheduled", "published_at": "2999-01-01T00:00:00Z"}),
    )
    .await;
    assert_eq!(
        app.get(scheduled["path"].as_str().unwrap()).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(app.get("/no/such/page").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn child_pages_nest_and_follow_parent_renames() {
    let app = setup("pages").await;
    let s = app.admin().await;
    let parent = create(
        &app,
        &s,
        "core.page",
        json!({"title": "About", "status": "published"}),
    )
    .await;
    let child = create(
        &app,
        &s,
        "core.page",
        json!({"title": "Team", "status": "published", "parent": parent["id"]}),
    )
    .await;
    assert_eq!(child["path"], "/about/team");
    assert_eq!(app.get("/about/team").await.status, StatusCode::OK);

    let res = patch(&app, &s, &parent, json!({"version": 1, "slug": "about-us"})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(app.get("/about-us/team").await.status, StatusCode::OK);
    let old = app.get("/about/team").await;
    assert_eq!(old.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(old.location(), "/about-us/team");

    // A page can't become its own grandparent.
    let cycle = patch(
        &app,
        &s,
        &parent,
        json!({"version": 2, "parent": child["id"]}),
    )
    .await;
    assert_eq!(
        cycle.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        cycle.text()
    );

    // A redirect gives way to a new page; a live path gets a suffixed slug.
    let reuse = create(&app, &s, "core.page", json!({"title": "About"})).await;
    assert_eq!(reuse["slug"], "about");
    let again = create(&app, &s, "core.page", json!({"title": "About Us"})).await;
    assert_eq!(again["slug"], "about-us-2");
    // An explicit slug that's taken is a conflict, not a silent rename.
    let res = app
        .call(
            Method::POST,
            "/api/v1/objects/core.page",
            Some(&s),
            Some(json!({"title": "X", "slug": "about-us"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
}

fn multipart(name: &str, bytes: &[u8]) -> (String, Vec<u8>) {
    let boundary = "XBOUNDARYX";
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"alt\"\r\n\r\nA dot\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn upload(app: &TestApp, s: &Session, name: &str, bytes: &[u8]) -> common::Res {
    let (ct, body) = multipart(name, bytes);
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/media")
        .header(header::COOKIE, &s.cookie)
        .header("x-csrf-token", &s.csrf)
        .header(header::CONTENT_TYPE, ct)
        .body(Body::from(body))
        .unwrap();
    app.send(req).await
}

#[tokio::test]
async fn media_uploads_dedupe_and_serve() {
    let app = setup("media").await;
    let s = app.admin().await;
    let first = upload(&app, &s, "My Dot.png", &PNG_1X1).await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.text());
    let m = first.json();
    assert_eq!(m["mime"], "image/png");
    assert_eq!(m["width"], 1);
    assert_eq!(m["alt"], "A dot");
    assert_eq!(m["filename"], "My-Dot.png");

    let second = upload(&app, &s, "copy.png", &PNG_1X1).await;
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(second.json()["id"], m["id"]);

    let file = app.get(m["path"].as_str().unwrap()).await;
    assert_eq!(file.status, StatusCode::OK);
    // Re-encoded on upload (E05-02): the same picture, not the same bytes.
    assert!(file.body.starts_with(b"\x89PNG\r\n\x1a\n"));
    let img = image::load_from_memory(&file.body).unwrap();
    assert_eq!((img.width(), img.height()), (1, 1));
    assert_eq!(file.headers[header::CONTENT_TYPE], "image/png");
    assert!(
        file.headers[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );

    let bad = upload(&app, &s, "x.png", b"<?php echo 1; ?>").await;
    assert_eq!(bad.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let one = app
        .call(
            Method::GET,
            &format!("/api/v1/media/{}", m["id"].as_str().unwrap()),
            Some(&s),
            None,
        )
        .await;
    assert_eq!(one.status, StatusCode::OK);
    let list = app.call(Method::GET, "/api/v1/media", Some(&s), None).await;
    assert_eq!(list.json()["items"].as_array().unwrap().len(), 1);

    // The media id is accepted as a featured image.
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Pic", "featured_image": m["id"]}),
    )
    .await;
    assert_eq!(post["featured_image"], m["id"]);
}

#[tokio::test]
async fn redirects_and_wordpress_ids() {
    let app = setup("redirects").await;
    let s = app.admin().await;
    let page = create(
        &app,
        &s,
        "core.page",
        json!({"title": "Contact", "status": "published"}),
    )
    .await;
    let id: uuid::Uuid = page["id"].as_str().unwrap().parse().unwrap();
    let mut conn = app.state.pool.acquire().await.unwrap();
    assert!(
        routes::add_redirect(
            &mut conn,
            "/contact-us/",
            RedirectTarget::Object {
                type_id: "core.page",
                id
            }
        )
        .await
        .unwrap()
    );
    assert!(
        !routes::add_redirect(
            &mut conn,
            "/contact",
            RedirectTarget::Location("/elsewhere")
        )
        .await
        .unwrap(),
        "a redirect never replaces a live route"
    );
    routes::add_redirect(
        &mut conn,
        "/old-feed",
        RedirectTarget::Location("https://example.com/feed"),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO import_id_map (source, wp_type, wp_id, target_type, target_id) VALUES ('https://old.example', 'page', 42, 'core.page', $1)",
    )
    .bind(id)
    .execute(&mut *conn)
    .await
    .unwrap();
    drop(conn);

    let r = app.get("/contact-us").await;
    assert_eq!(r.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(r.location(), "/contact");
    assert_eq!(
        app.get("/old-feed").await.location(),
        "https://example.com/feed"
    );
    let r = app.get("/?page_id=42").await;
    assert_eq!(r.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(r.location(), "/contact");
    assert_eq!(
        app.get("/?p=999").await.status,
        StatusCode::OK,
        "unknown ids show the home page"
    );
}

#[tokio::test]
async fn authors_edit_only_their_own_posts() {
    let app = setup("authors").await;
    let admin = app.admin().await;
    app.user("author@example.com", Role::Author).await;
    let author = app.login("author@example.com").await;

    let theirs = create(&app, &admin, "core.article", json!({"title": "Admin post"})).await;
    let mine = create(
        &app,
        &author,
        "core.article",
        json!({"title": "My post", "status": "published"}),
    )
    .await;

    let res = patch(
        &app,
        &author,
        &theirs,
        json!({"version": 1, "title": "Hijack"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = patch(
        &app,
        &author,
        &mine,
        json!({"version": 1, "title": "Still mine"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let res = app
        .call(
            Method::POST,
            "/api/v1/objects/core.page",
            Some(&author),
            Some(json!({"title": "Page"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = patch(
        &app,
        &author,
        &mine,
        json!({"version": 2, "author_id": theirs["author_id"]}),
    )
    .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn terms_attach_to_posts_and_have_archives() {
    let app = setup("terms").await;
    let s = app.admin().await;
    let res = app
        .call(
            Method::POST,
            "/api/v1/terms/core.category",
            Some(&s),
            Some(json!({"name": "News & Views"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let term = res.json();
    assert_eq!(term["slug"], "news-and-views");

    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Tagged", "status": "published", "categories": [term["id"]]}),
    )
    .await;
    assert_eq!(post["categories"], json!([term["id"]]));

    let list = app
        .call(Method::GET, "/api/v1/terms/core.category", Some(&s), None)
        .await;
    assert_eq!(list.json()[0]["name"], "News & Views");
    assert!(list.json()[0].get("parent").is_some());

    assert_eq!(
        app.get("/category/news-and-views").await.status,
        StatusCode::OK
    );
    assert_eq!(
        app.get("/category/nope").await.status,
        StatusCode::NOT_FOUND
    );

    let bad = app
        .call(
            Method::POST,
            "/api/v1/objects/core.article",
            Some(&s),
            Some(json!({"title": "Bad", "categories": [uuid::Uuid::now_v7()]})),
        )
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn health_types_and_templates() {
    let app = setup("health").await;
    assert_eq!(app.get("/healthz").await.status, StatusCode::OK);
    assert_eq!(app.get("/readyz").await.status, StatusCode::OK);
    let s = app.admin().await;
    let types = app
        .call(Method::GET, "/api/v1/types", Some(&s), None)
        .await
        .json();
    let article = types
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "core.article")
        .unwrap()
        .clone();
    let featured = article["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "featured_image")
        .unwrap()
        .clone();
    assert_eq!(featured["type"], "ref");
    assert_eq!(featured["to"], "core.media");
    let templates = app
        .call(
            Method::GET,
            "/api/v1/theme/templates?type=core.page",
            Some(&s),
            None,
        )
        .await;
    assert!(
        templates
            .json()
            .as_array()
            .unwrap()
            .contains(&json!("default"))
    );
    assert_eq!(
        app.get("/admin/").await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
}
