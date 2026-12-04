//! Forms (E16c-06): a submission is stored and its mail captured; the spam
//! traps refuse without saying so; validation, rate limits, files, the
//! admin API and retention.

mod common;

use std::net::SocketAddr;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use chrono::Utc;
use cms_core::auth::Role;
use cms_core::forms;
use cms_core::jobs::worker::{Worker, WorkerConfig};
use common::{Res, TestApp, setup};
use serde_json::{Value, json};

async fn contact(t: &TestApp) -> (common::Session, Value) {
    let s = t.admin().await;
    let res = t
        .call(
            Method::POST,
            "/api/v1/forms",
            Some(&s),
            Some(json!({
                "slug": "contact", "title": "Contact",
                "fields": [
                    { "name": "your_name", "type": "text", "label": "Your name", "required": true },
                    { "name": "your_email", "type": "email", "label": "Your email", "required": true },
                    { "name": "message", "type": "textarea", "label": "Message" },
                    { "name": "proof", "type": "file", "label": "Proof", "file_types": ["pdf"], "max_bytes": 100000 },
                ],
                "mail": [
                    { "to": "office@example.org", "subject": "[{{ site.title }}] {{ fields.your_name }}", "body": "From {{ fields.your_name }} <{{ fields.your_email }}>:\n{{ fields.message }}" },
                    { "to": "{{ fields.your_email }}", "subject": "Thanks", "body": "<p>Thanks {{ fields.your_name }}.</p>", "html": true },
                ],
            })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    (s, res.json())
}

fn token(t: &TestApp, age: i64) -> String {
    forms::token(
        &t.state,
        "contact",
        Utc::now() - chrono::Duration::seconds(age),
    )
    .unwrap()
}

async fn post(t: &TestApp, pairs: &[(&str, &str)], json: bool, from: Option<SocketAddr>) -> Res {
    let body: String = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/forms/contact")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if json {
        req = req.header(header::ACCEPT, "application/json");
    }
    let mut req = req.body(Body::from(body)).unwrap();
    if let Some(addr) = from {
        req.extensions_mut().insert(ConnectInfo(addr));
    }
    t.send(req).await
}

async fn count(t: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM form_submissions")
        .fetch_one(&t.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_submission_is_stored_and_its_mail_captured() {
    let t = setup("forms_submit").await;
    let (_, form) = contact(&t).await;
    let tok = token(&t, 10);
    let res = post(
        &t,
        &[
            ("your_name", "Ann"),
            ("your_email", "ann@example.org"),
            ("message", "Hello {{ 7*7 }}"),
            ("_t", &tok),
            ("_website", ""),
            ("_return", "/contact/"),
        ],
        false,
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), "/contact/#form-contact-sent");
    assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");

    let (items, total) = forms::submissions(
        &t.state.pool,
        forms::Of::Form(form["id"].as_str().unwrap().parse().unwrap()),
        10,
        0,
    )
    .await
    .unwrap();
    assert_eq!(total, 1);
    assert_eq!(
        items[0].data,
        json!({ "your_name": "Ann", "your_email": "ann@example.org", "message": "Hello {{ 7*7 }}" })
    );

    // Both mails, through the capture transport.
    let worker = Worker::new(
        t.state.clone(),
        WorkerConfig {
            retry_base: Duration::ZERO,
            poll_interval: Duration::from_millis(10),
            ..WorkerConfig::default()
        },
    );
    for _ in 0..6 {
        worker.tick().await.unwrap();
    }
    let mails: Vec<(String, String, String, Option<String>, String)> = sqlx::query_as(
        "SELECT to_addr, subject, body_text, body_html, status FROM emails ORDER BY to_addr",
    )
    .fetch_all(&t.state.pool)
    .await
    .unwrap();
    assert_eq!(mails.len(), 2, "{mails:#?}");
    let (to, subject, text, _, status) = &mails[0];
    assert_eq!(
        (to.as_str(), status.as_str()),
        ("ann@example.org", "captured")
    );
    assert_eq!(subject, "Thanks");
    assert_eq!(text.trim(), "Thanks Ann.");
    let (to, subject, text, _, _) = &mails[1];
    assert_eq!(to, "office@example.org");
    assert!(subject.ends_with("] Ann"), "{subject}");
    // A value is text, never template code.
    assert!(text.contains("Hello {{ 7*7 }}"), "{text}");
}

#[tokio::test]
async fn spam_traps_refuse_silently() {
    let t = setup("forms_traps").await;
    contact(&t).await;
    let good = [("your_name", "Bot"), ("your_email", "bot@example.org")];
    let tok = token(&t, 10);
    let fresh = token(&t, 0);
    let cases: Vec<Vec<(&str, &str)>> = vec![
        // The honeypot filled in.
        [
            &good[..],
            &[("_t", tok.as_str()), ("_website", "http://spam.example")],
        ]
        .concat(),
        // Sent the moment the form rendered.
        [&good[..], &[("_t", fresh.as_str())]].concat(),
        // No render time, or a forged one.
        good.to_vec(),
        [&good[..], &[("_t", "1.deadbeef")]].concat(),
    ];
    for pairs in &cases {
        let res = post(&t, pairs, true, None).await;
        assert_eq!(res.status, StatusCode::OK, "{pairs:?}");
        assert_eq!(res.json()["ok"], true, "the same answer as a success");
        let res = post(&t, pairs, false, None).await;
        assert_eq!(res.location(), "/#form-contact-sent");
    }
    assert_eq!(count(&t).await, 0);
    let mails: i64 = sqlx::query_scalar("SELECT count(*) FROM emails")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(mails, 0);
}

#[tokio::test]
async fn invalid_values_are_explained_and_addresses_rate_limited() {
    let t = setup("forms_invalid").await;
    contact(&t).await;
    let tok = token(&t, 10);
    let res = post(
        &t,
        &[("your_email", "not-an-address"), ("_t", &tok)],
        true,
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let body = res.json();
    assert_eq!(body["errors"]["your_name"], "Please fill in Your name.");
    assert_eq!(
        body["errors"]["your_email"],
        "Please enter an email address."
    );
    let res = post(
        &t,
        &[("_t", &tok), ("_return", "//evil.example")],
        false,
        None,
    )
    .await;
    assert_eq!(
        res.location(),
        "/#form-contact-invalid",
        "only local return paths"
    );

    // Ten a minute per address; the eleventh is refused.
    let addr: SocketAddr = "192.0.2.7:4000".parse().unwrap();
    for _ in 0..10 {
        assert_eq!(
            post(&t, &[("_t", &tok)], true, Some(addr)).await.status,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    let res = post(&t, &[("_t", &tok)], true, Some(addr)).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(res.headers.contains_key(header::RETRY_AFTER));
    let other: SocketAddr = "192.0.2.8:4000".parse().unwrap();
    assert_eq!(
        post(&t, &[("_t", &tok)], true, Some(other)).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    assert_eq!(
        t.get("/forms/contact").await.status,
        StatusCode::METHOD_NOT_ALLOWED
    );
    let res = t.call(Method::POST, "/forms/nope", None, None).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

fn multipart(fields: &[(&str, &str)], file: (&str, &str, &[u8])) -> (String, Vec<u8>) {
    let b = "XFORMBOUNDARYX";
    let mut body = Vec::new();
    for (k, v) in fields {
        body.extend_from_slice(
            format!("--{b}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    let (name, filename, bytes) = file;
    body.extend_from_slice(
        format!("--{b}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={b}"), body)
}

#[tokio::test]
async fn files_are_kept_with_the_submission_and_go_with_it() {
    let t = setup("forms_files").await;
    let (s, _) = contact(&t).await;
    let tok = token(&t, 10);
    let fields = [
        ("your_name", "Ann"),
        ("your_email", "ann@example.org"),
        ("_t", tok.as_str()),
    ];
    let send = |ct: String, body: Vec<u8>| {
        Request::builder()
            .method(Method::POST)
            .uri("/forms/contact")
            .header(header::CONTENT_TYPE, ct)
            .header(header::ACCEPT, "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    let (ct, body) = multipart(&fields, ("proof", "proof.exe", b"MZ..."));
    let res = t.send(send(ct, body)).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        res.json()["errors"]["proof"],
        "The file must be one of: pdf."
    );

    // Not run through the media library: kept as sent, beside the row.
    let pdf = b"%PDF-1.4\n<svg onload=alert(1)>";
    let (ct, body) = multipart(&fields, ("proof", "../../Proof;1.pdf", pdf));
    let res = t.send(send(ct, body)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let (id, files): (uuid::Uuid, Value) = sqlx::query_as("SELECT id, files FROM form_submissions")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(files["proof"]["name"], "Proof1.pdf");
    let media: i64 = sqlx::query_scalar("SELECT count(*) FROM media")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(media, 0);
    let dir = forms::files_dir(&t.state, id);
    assert_eq!(std::fs::read(dir.join("proof")).unwrap(), pdf);

    // Editors download it, never inline.
    let url = format!("/api/v1/form-submissions/{id}/files/proof");
    let res = t.call(Method::GET, &url, Some(&s), None).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body, pdf);
    assert_eq!(
        res.headers[header::CONTENT_TYPE],
        "application/octet-stream"
    );
    assert!(
        res.headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("attachment; filename=\"Proof1.pdf\"")
    );
    assert_eq!(t.get(&url).await.status, StatusCode::UNAUTHORIZED);
    let res = t
        .call(
            Method::GET,
            &format!("/api/v1/form-submissions/{id}/files/..%2Fx"),
            Some(&s),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    // Deleting the submission deletes its files.
    let res = t
        .call(
            Method::DELETE,
            &format!("/api/v1/form-submissions/{id}"),
            Some(&s),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert!(!dir.exists());

    // So does the retention purge.
    let tok = token(&t, 10);
    let fields = [
        ("your_name", "Ben"),
        ("your_email", "ben@example.org"),
        ("_t", tok.as_str()),
    ];
    let (ct, body) = multipart(&fields, ("proof", "p.pdf", pdf));
    assert_eq!(t.send(send(ct, body)).await.status, StatusCode::OK);
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM form_submissions")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert!(forms::files_dir(&t.state, id).exists());
    sqlx::query("UPDATE form_submissions SET created_at = now() - interval '400 days'")
        .execute(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(forms::purge(&t.state, Utc::now()).await.unwrap(), 1);
    assert!(!forms::files_dir(&t.state, id).exists());
}

#[tokio::test]
async fn one_form_stores_at_most_its_cap_a_minute_from_everyone() {
    let t = setup("forms_site_cap").await;
    contact(&t).await;
    let tok = token(&t, 10);
    // Junk doesn't count: invalid and trapped requests leave the cap alone.
    for _ in 0..(forms::DEFAULT_SITE_RATE + 5) {
        let res = post(&t, &[("_t", &tok)], true, None).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
        post(&t, &[("_t", "1.00")], true, None).await;
    }
    // No address at all (behind a proxy): the per-form cap still holds.
    let good = [
        ("your_name", "Ann"),
        ("your_email", "ann@example.org"),
        ("_t", tok.as_str()),
    ];
    for _ in 0..forms::DEFAULT_SITE_RATE {
        assert_eq!(post(&t, &good, true, None).await.status, StatusCode::OK);
    }
    let res = post(&t, &good, true, None).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(count(&t).await, i64::from(forms::DEFAULT_SITE_RATE));
    // While it's over, a trapped request gets the same answer: the 429
    // doesn't tell a bot it got past the traps.
    let trapped = [
        ("your_name", "Bot"),
        ("your_email", "bot@example.org"),
        ("_t", "1.00"),
    ];
    assert_eq!(
        post(&t, &trapped, true, None).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn a_form_without_files_takes_no_multipart_and_bodies_are_capped() {
    let t = setup("forms_bodies").await;
    let (s, _) = contact(&t).await;
    let res = t
        .call(
            Method::POST,
            "/api/v1/forms",
            Some(&s),
            Some(json!({ "slug": "plain", "title": "Plain", "fields": [{ "name": "message", "type": "textarea" }] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
    let (ct, body) = multipart(&[("message", "hi")], ("x", "x.pdf", b"%PDF"));
    let req = Request::builder()
        .method(Method::POST)
        .uri("/forms/plain")
        .header(header::CONTENT_TYPE, ct)
        .body(Body::from(body))
        .unwrap();
    assert_eq!(t.send(req).await.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    // A file field's bytes are capped while reading: the contact form's
    // proof field takes 100000.
    let big = vec![b'x'; 100_001];
    let (ct, body) = multipart(&[("your_name", "Ann")], ("proof", "p.pdf", &big));
    let req = Request::builder()
        .method(Method::POST)
        .uri("/forms/contact")
        .header(header::CONTENT_TYPE, ct)
        .body(Body::from(body))
        .unwrap();
    assert_eq!(t.send(req).await.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn the_admin_api_lists_and_deletes_and_old_submissions_are_purged() {
    let t = setup("forms_admin").await;
    let (s, form) = contact(&t).await;
    let id = form["id"].as_str().unwrap();

    // Definitions are checked; slugs are unique.
    let bad = t
        .call(
            Method::POST,
            "/api/v1/forms",
            Some(&s),
            Some(json!({ "slug": "Bad Slug", "title": "x" })),
        )
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let dup = t
        .call(
            Method::POST,
            "/api/v1/forms",
            Some(&s),
            Some(json!({ "slug": "contact", "title": "Again" })),
        )
        .await;
    assert_eq!(dup.status, StatusCode::CONFLICT);

    let tok = token(&t, 10);
    post(
        &t,
        &[
            ("your_name", "Ann"),
            ("your_email", "ann@example.org"),
            ("_t", &tok),
        ],
        true,
        None,
    )
    .await;
    let list = t
        .call(Method::GET, "/api/v1/forms", Some(&s), None)
        .await
        .json();
    assert_eq!(list["items"][0]["submissions"], 1);
    let subs = t
        .call(
            Method::GET,
            &format!("/api/v1/form-submissions?form={id}"),
            Some(&s),
            None,
        )
        .await
        .json();
    assert_eq!(subs["total"], 1);
    assert_eq!(subs["items"][0]["data"]["your_name"], "Ann");

    // Authors don't see personal data.
    t.user("author@example.com", Role::Author).await;
    let author = t.login("author@example.com").await;
    let res = t
        .call(
            Method::GET,
            &format!("/api/v1/form-submissions?form={id}"),
            Some(&author),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let sub = subs["items"][0]["id"].as_str().unwrap();
    let res = t
        .call(
            Method::DELETE,
            &format!("/api/v1/form-submissions/{sub}"),
            Some(&s),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(count(&t).await, 0);

    // Retention: a submission past the form's days goes; a recent one stays.
    for age in [400, 10] {
        sqlx::query(
            "INSERT INTO form_submissions (id, form_id, form_title, data, created_at)
             VALUES ($1, $2, 'Contact', '{}', now() - make_interval(days => $3))",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(id.parse::<uuid::Uuid>().unwrap())
        .bind(age)
        .execute(&t.state.pool)
        .await
        .unwrap();
    }
    assert_eq!(forms::purge(&t.state, Utc::now()).await.unwrap(), 1);
    assert_eq!(count(&t).await, 1);

    // Deleting the form keeps its submissions, unfiled.
    let res = t
        .call(
            Method::DELETE,
            &format!("/api/v1/forms/{id}"),
            Some(&s),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let subs = t
        .call(
            Method::GET,
            "/api/v1/form-submissions?form=none",
            Some(&s),
            None,
        )
        .await
        .json();
    assert_eq!(subs["total"], 1);
}
