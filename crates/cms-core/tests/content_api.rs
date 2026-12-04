//! E04-12: the content REST API. The OpenAPI document lists every content
//! type's endpoints and every response here validates against it (the
//! contract test); visitors see only public content; sessions and personal
//! access tokens get the same role checks, tokens also their scopes.

mod common;

use std::time::Instant;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::auth::Role;
use cms_core::mcp::tokens::{self, NewToken, Scope};
use common::{Res, TestApp, setup};
use serde_json::{Value, json};
use uuid::Uuid;

/// Replaces `$ref`s to `#/components/schemas/*` with the schemas themselves.
fn resolve(doc: &Value, schema: &Value) -> Value {
    match schema {
        Value::Object(m) => {
            if let Some(Value::String(r)) = m.get("$ref") {
                let name = r.strip_prefix("#/components/schemas/").expect("local ref");
                return resolve(doc, &doc["components"]["schemas"][name]);
            }
            Value::Object(
                m.iter()
                    .map(|(k, v)| (k.clone(), resolve(doc, v)))
                    .collect(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(|v| resolve(doc, v)).collect()),
        other => other.clone(),
    }
}

/// Asserts `res` matches the documented response for `path` + `method`.
fn conforms(doc: &Value, path: &str, method: &str, res: &Res) {
    let op = &doc["paths"][path][method];
    assert!(op.is_object(), "{method} {path} is documented");
    let code = res.status.as_u16().to_string();
    let documented = &op["responses"][&code];
    assert!(
        documented.is_object(),
        "{method} {path} answered {code}, which isn't documented: {}",
        res.text()
    );
    if let Some(schema) = documented["content"]["application/json"].get("schema") {
        let schema = resolve(doc, schema);
        let validator = jsonschema::validator_for(&schema).expect("valid schema");
        let body = res.json();
        let errors: Vec<String> = validator
            .iter_errors(&body)
            .map(|e| e.to_string())
            .collect();
        assert!(
            errors.is_empty(),
            "{method} {path} {code}: {errors:?}\n{body}"
        );
    }
}

async fn send(t: &TestApp, method: Method, path: &str, auth: Auth<'_>, body: Option<Value>) -> Res {
    let mut req = Request::builder().method(method).uri(path);
    match auth {
        Auth::None => {}
        Auth::Session(s) => {
            req = req
                .header(header::COOKIE, &s.cookie)
                .header("x-csrf-token", &s.csrf);
        }
        Auth::SessionNoCsrf(s) => {
            req = req.header(header::COOKIE, &s.cookie);
        }
        Auth::Bearer(token) => {
            req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
    }
    let body = match body {
        Some(v) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    t.send(req.body(body).unwrap()).await
}

#[derive(Clone, Copy)]
enum Auth<'a> {
    None,
    Session(&'a common::Session),
    SessionNoCsrf(&'a common::Session),
    Bearer(&'a str),
}

async fn pat(t: &TestApp, user: Uuid, role: Role, scopes: &[Scope]) -> String {
    tokens::create(
        &t.state.pool,
        user,
        role,
        NewToken {
            name: "rest",
            role: None,
            scopes: scopes.to_vec(),
            days: None,
        },
    )
    .await
    .unwrap()
    .token
}

#[tokio::test]
async fn openapi_lists_every_type_and_responses_conform() {
    let t = setup("content_api_contract").await;
    let res = t.get("/api/v1/openapi.json").await;
    assert_eq!(res.status, StatusCode::OK);
    let doc = res.json();
    assert_eq!(doc["openapi"], "3.1.0");
    let content_types: Vec<String> = t
        .state
        .types()
        .content_types()
        .map(|t| t.id.clone())
        .collect();
    assert!(content_types.contains(&"core.article".to_string()));
    for id in &content_types {
        let list = &doc["paths"][format!("/api/v1/content/{id}")];
        let one = &doc["paths"][format!("/api/v1/content/{id}/{{id}}")];
        for (m, p) in [
            ("get", list),
            ("post", list),
            ("get", one),
            ("patch", one),
            ("delete", one),
        ] {
            assert!(p[m]["operationId"].is_string(), "{m} for {id}");
        }
    }
    // Taxonomies have no content endpoints.
    assert!(doc["paths"].get("/api/v1/content/core.tag").is_none());

    let admin = t.admin().await;
    let a = Auth::Session(&admin);
    let list_path = "/api/v1/content/core.article";
    let one_path = "/api/v1/content/core.article/{id}";

    let res = send(
        &t,
        Method::POST,
        list_path,
        a,
        Some(json!({ "title": "Hello REST", "status": "published" })),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    conforms(&doc, list_path, "post", &res);
    let created = res.json();
    let id = created["id"].as_str().unwrap().to_string();
    assert!(created["url"].as_str().unwrap().contains("/hello-rest"));

    let res = send(&t, Method::POST, list_path, a, Some(json!({ "title": "" }))).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    conforms(&doc, list_path, "post", &res);

    let res = send(&t, Method::GET, list_path, Auth::None, None).await;
    assert_eq!(res.status, StatusCode::OK);
    conforms(&doc, list_path, "get", &res);
    assert_eq!(res.json()["items"][0]["id"], json!(id));
    assert_eq!(res.json()["items"][0]["categories"], json!([]));

    let item = format!("/api/v1/content/core.article/{id}");
    let res = send(&t, Method::GET, &item, Auth::None, None).await;
    conforms(&doc, one_path, "get", &res);

    let res = send(
        &t,
        Method::PATCH,
        &item,
        a,
        Some(json!({ "title": "Hello again", "version": 1 })),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    conforms(&doc, one_path, "patch", &res);
    let res = send(
        &t,
        Method::PATCH,
        &item,
        a,
        Some(json!({ "title": "Stale", "version": 1 })),
    )
    .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    conforms(&doc, one_path, "patch", &res);

    let res = send(&t, Method::DELETE, &item, a, None).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    conforms(&doc, one_path, "delete", &res);
    let res = send(&t, Method::GET, &item, Auth::None, None).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    conforms(&doc, one_path, "get", &res);
}

#[tokio::test]
async fn visitors_see_only_public_content_and_cannot_write() {
    let t = setup("content_api_visibility").await;
    let admin = t.admin().await;
    let a = Auth::Session(&admin);
    let path = "/api/v1/content/core.page";
    let draft = send(
        &t,
        Method::POST,
        path,
        a,
        Some(json!({ "title": "Secret plans" })),
    )
    .await
    .json();
    let public = send(
        &t,
        Method::POST,
        path,
        a,
        Some(json!({ "title": "About", "status": "published" })),
    )
    .await
    .json();
    let future = send(
        &t,
        Method::POST,
        path,
        a,
        Some(json!({ "title": "Soon", "status": "scheduled", "published_at": "2099-01-01T00:00:00Z" })),
    )
    .await
    .json();

    let res = send(&t, Method::GET, path, Auth::None, None).await;
    let ids: Vec<Value> = res.json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].clone())
        .collect();
    assert_eq!(ids, [public["id"].clone()], "only the published page");
    for hidden in [&draft, &future] {
        let res = send(
            &t,
            Method::GET,
            &format!("{path}/{}", hidden["id"].as_str().unwrap()),
            Auth::None,
            None,
        )
        .await;
        assert_eq!(res.status, StatusCode::NOT_FOUND);
    }
    let res = send(
        &t,
        Method::GET,
        &format!("{path}?status=draft"),
        Auth::None,
        None,
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "visitors can't ask for drafts"
    );

    // Staff see all three; the status filter works for them.
    let res = send(&t, Method::GET, path, a, None).await;
    assert_eq!(res.json()["items"].as_array().unwrap().len(), 3);
    let res = send(&t, Method::GET, &format!("{path}?status=draft"), a, None).await;
    assert_eq!(res.json()["items"][0]["id"], draft["id"]);

    let res = send(
        &t,
        Method::POST,
        path,
        Auth::None,
        Some(json!({ "title": "x" })),
    )
    .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    let res = send(
        &t,
        Method::POST,
        path,
        Auth::SessionNoCsrf(&admin),
        Some(json!({ "title": "x" })),
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::FORBIDDEN,
        "cookies still need the CSRF header"
    );

    let res = send(
        &t,
        Method::GET,
        "/api/v1/content/core.tag",
        Auth::None,
        None,
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::NOT_FOUND,
        "taxonomies aren't content"
    );
}

#[tokio::test]
async fn tokens_need_scopes_and_keep_role_checks() {
    let t = setup("content_api_tokens").await;
    let author = t.user("author@example.com", Role::Author).await;
    let editor = t.user("editor@example.com", Role::Editor).await;
    let path = "/api/v1/content/core.article";

    let reader = pat(&t, editor, Role::Editor, &[Scope::ContentRead]).await;
    let writer = pat(
        &t,
        author,
        Role::Author,
        &[Scope::ContentRead, Scope::ContentWrite],
    )
    .await;
    let publisher = pat(
        &t,
        editor,
        Role::Editor,
        &[Scope::ContentWrite, Scope::ContentPublish],
    )
    .await;

    let res = send(&t, Method::GET, path, Auth::Bearer("wrpat_nope"), None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(res.headers.contains_key(header::WWW_AUTHENTICATE));

    let res = send(
        &t,
        Method::POST,
        path,
        Auth::Bearer(&reader),
        Some(json!({ "title": "x" })),
    )
    .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.json()["error"]["code"], "insufficient_scope");

    // No cookie, no CSRF header: a token isn't ambient.
    let res = send(
        &t,
        Method::POST,
        path,
        Auth::Bearer(&writer),
        Some(json!({ "title": "Draft by token" })),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let draft = res.json();
    assert_eq!(draft["author_id"], json!(author.to_string()));
    let res = send(
        &t,
        Method::POST,
        path,
        Auth::Bearer(&writer),
        Some(json!({ "title": "Live", "status": "published" })),
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::FORBIDDEN,
        "publishing needs content:publish"
    );

    let res = send(
        &t,
        Method::GET,
        &format!("{path}?status=draft"),
        Auth::Bearer(&reader),
        None,
    )
    .await;
    assert_eq!(
        res.json()["items"][0]["id"],
        draft["id"],
        "content:read sees drafts"
    );
    // Without content:read a token reads like a visitor would be refused.
    let res = send(&t, Method::GET, path, Auth::Bearer(&publisher), None).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let item = format!("{path}/{}", draft["id"].as_str().unwrap());
    let res = send(
        &t,
        Method::PATCH,
        &item,
        Auth::Bearer(&publisher),
        Some(json!({ "status": "published", "version": 1 })),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    // Now live: the author's write-only token can't change it.
    let res = send(
        &t,
        Method::PATCH,
        &item,
        Auth::Bearer(&writer),
        Some(json!({ "title": "Edited", "version": 2 })),
    )
    .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = send(&t, Method::DELETE, &item, Auth::Bearer(&writer), None).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

/// §7: a 20-row list stays within budget. The reference-box gate is the E15 perf
/// job; here the in-process p95 over 200 rows is printed and bounded loosely
/// (debug build, shared CI runner).
#[tokio::test]
async fn twenty_row_page_latency() {
    let t = setup("content_api_perf").await;
    let admin = t.admin().await;
    let a = Auth::Session(&admin);
    for i in 0..200 {
        let res = send(
            &t,
            Method::POST,
            "/api/v1/content/core.article",
            a,
            Some(json!({ "title": format!("Post {i}"), "status": "published", "body": { "type": "doc", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Some words about jazz." }] }] } })),
        )
        .await;
        assert_eq!(res.status, StatusCode::CREATED);
    }
    let mut times = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..60 {
        let path = match &cursor {
            Some(c) => format!(
                "/api/v1/content/core.article?per_page=20&cursor={}",
                urlencode(c)
            ),
            None => "/api/v1/content/core.article?per_page=20".to_string(),
        };
        let start = Instant::now();
        let res = send(&t, Method::GET, &path, Auth::None, None).await;
        times.push(start.elapsed());
        assert_eq!(res.status, StatusCode::OK);
        let body = res.json();
        assert_eq!(body["items"].as_array().unwrap().len(), 20);
        // After the last page, start again from the first.
        cursor = body["next_cursor"].as_str().map(str::to_string);
    }
    times.sort();
    let p95 = times[(times.len() * 95) / 100 - 1];
    println!("content list p95 (20 rows, debug, in-process): {p95:?}");
    assert!(p95.as_millis() < 100, "p95 {p95:?}");
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

#[tokio::test]
async fn cursor_pagination_walks_every_item_once() {
    let t = setup("content_api_cursor").await;
    let admin = t.admin().await;
    let a = Auth::Session(&admin);
    let mut made = Vec::new();
    for i in 0..7 {
        let res = send(
            &t,
            Method::POST,
            "/api/v1/content/core.page",
            a,
            Some(json!({ "title": format!("P{i}"), "status": "published" })),
        )
        .await;
        made.push(res.json()["id"].as_str().unwrap().to_string());
    }
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let path = match &cursor {
            Some(c) => format!(
                "/api/v1/content/core.page?per_page=3&cursor={}",
                urlencode(c)
            ),
            None => "/api/v1/content/core.page?per_page=3".into(),
        };
        let body = send(&t, Method::GET, &path, Auth::None, None).await.json();
        seen.extend(
            body["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["id"].as_str().unwrap().to_string()),
        );
        match body["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_string()),
            None => break,
        }
    }
    made.reverse();
    assert_eq!(seen, made);
}

/// A content type whose read permission isn't `public…` is a 404 to visitors,
/// even for published items (list and read); staff still see it, and public
/// types are unaffected.
#[tokio::test]
async fn visitors_never_reach_non_public_types() {
    let base = setup("content_api_private_type").await;
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join("wordrust-test/content_api_private_type_schemas");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for e in std::fs::read_dir(root.join("schemas/core")).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), dir.join(e.file_name())).unwrap();
    }
    std::fs::write(
        dir.join("test.memo.toml"),
        r#"id = "test.memo"
version = 1
class = "editorial"
label = { one = "Memo", many = "Memos" }
permissions = { read = "editor", write = "content.manage" }

[fields]
title = { type = "text", required = true, max = 300 }
"#,
    )
    .unwrap();
    let types = cms_core::types::TypeRegistry::load(&dir).unwrap();
    cms_core::db::migrate(&base.state.pool, &types)
        .await
        .unwrap();
    let state = cms_core::AppState::new(base.state.config.clone(), base.state.pool.clone(), types);
    let t = TestApp {
        app: cms_core::server::app(state.clone()),
        state,
    };
    let admin = t.admin().await;
    let memo = send(
        &t,
        Method::POST,
        "/api/v1/content/test.memo",
        Auth::Session(&admin),
        Some(json!({ "title": "Salaries", "status": "published" })),
    )
    .await;
    assert_eq!(memo.status, StatusCode::CREATED, "{}", memo.text());
    let id = memo.json()["id"].as_str().unwrap().to_string();

    let list = send(
        &t,
        Method::GET,
        "/api/v1/content/test.memo",
        Auth::None,
        None,
    )
    .await;
    assert_eq!(list.status, StatusCode::NOT_FOUND);
    let one = format!("/api/v1/content/test.memo/{id}");
    let res = send(&t, Method::GET, &one, Auth::None, None).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(!res.text().contains("Salaries"));

    let res = send(&t, Method::GET, &one, Auth::Session(&admin), None).await;
    assert_eq!(res.status, StatusCode::OK);
    let res = send(
        &t,
        Method::GET,
        "/api/v1/content/core.page",
        Auth::None,
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
}
