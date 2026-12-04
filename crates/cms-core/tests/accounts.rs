//! Accounts (E02-06..09): rate limits, password reset, registration with
//! email verification, and the users admin. Email goes through the capture
//! transport, read back from the `emails` table like a test mailbox.

mod common;

use std::net::SocketAddr;
use std::time::Instant;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::accounts;
use cms_core::auth::Role;
use cms_core::jobs::worker::{Worker, WorkerConfig};
use cms_core::mcp::tokens;
use common::{PASSWORD, Res, Session, TestApp, setup};
use serde_json::{Value, json};

const NEW_PASSWORD: &str = "a brand new passphrase";

/// A JSON request from `ip`, as `cms serve` sees it (with the peer address).
async fn from_ip(t: &TestApp, ip: &str, method: Method, path: &str, body: Value) -> Res {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let addr: SocketAddr = format!("{ip}:40000").parse().unwrap();
    req.extensions_mut().insert(ConnectInfo(addr));
    t.send(req).await
}

async fn post(t: &TestApp, path: &str, body: Value) -> Res {
    t.call(Method::POST, path, None, Some(body)).await
}

async fn login_with(t: &TestApp, email: &str, password: &str) -> Res {
    post(
        t,
        "/api/v1/auth/login",
        json!({ "email": email, "password": password }),
    )
    .await
}

/// Delivers queued email (capture), then returns the newest `template` sent
/// to `to` as (data, body_text).
async fn mailbox(t: &TestApp, to: &str, template: &str) -> Option<(Value, String)> {
    Worker::new(t.state.clone(), WorkerConfig::default())
        .tick()
        .await
        .unwrap();
    sqlx::query_as(
        "SELECT data, coalesce(body_text, '') FROM emails
          WHERE to_addr = $1 AND template = $2 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(to)
    .bind(template)
    .fetch_optional(&t.state.pool)
    .await
    .unwrap()
}

async fn count_emails(t: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM emails")
        .fetch_one(&t.state.pool)
        .await
        .unwrap()
}

/// The token of the link in a captured body. The link is never in `data`.
fn token_in(body: &str) -> String {
    body.split("token=").nth(1).expect("a link in the body")[..64].to_string()
}

async fn audit_count(t: &TestApp, action: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = $1")
        .bind(action)
        .fetch_one(&t.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_eleventh_failed_login_from_one_ip_gets_429() {
    let t = setup("acct_ip_limit").await;
    t.user("a@example.com", Role::Author).await;
    // Ten different (mostly unknown) accounts, so the per-account limit never trips.
    for i in 0..10 {
        let res = from_ip(
            &t,
            "203.0.113.7",
            Method::POST,
            "/api/v1/auth/login",
            json!({ "email": format!("u{i}@example.com"), "password": "wrong-password" }),
        )
        .await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "attempt {}", i + 1);
        assert_eq!(res.json()["error"]["code"], "invalid_credentials");
    }
    let res = from_ip(
        &t,
        "203.0.113.7",
        Method::POST,
        "/api/v1/auth/login",
        json!({ "email": "a@example.com", "password": PASSWORD }),
    )
    .await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    // Another address is unaffected.
    let res = from_ip(
        &t,
        "203.0.113.8",
        Method::POST,
        "/api/v1/auth/login",
        json!({ "email": "a@example.com", "password": PASSWORD }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
}

#[tokio::test]
async fn unknown_accounts_take_as_long_and_answer_the_same() {
    let t = setup("acct_timing").await;
    t.user("known@example.com", Role::Author).await;
    let mut known = Vec::new();
    let mut unknown = Vec::new();
    for i in 0..3 {
        let start = Instant::now();
        let res = login_with(&t, "known@example.com", "wrong-password").await;
        known.push(start.elapsed());
        let a = res.json();
        let start = Instant::now();
        let res = login_with(&t, &format!("nobody{i}@example.com"), "wrong-password").await;
        unknown.push(start.elapsed());
        assert_eq!(a, res.json(), "identical answers");
    }
    let (k, u) = (known.iter().min().unwrap(), unknown.iter().min().unwrap());
    // The unknown path verifies against a dummy hash: same order of magnitude.
    assert!(
        u.as_secs_f64() >= k.as_secs_f64() / 3.0,
        "known {k:?}, unknown {u:?}"
    );
}

#[tokio::test]
async fn password_reset_works_once_and_signs_out_everywhere() {
    let t = setup("acct_reset").await;
    let id = t.user("ada@example.com", Role::Editor).await;
    let s1 = t.login("ada@example.com").await;
    let s2 = t.login("ada@example.com").await;

    // Unknown addresses get the same answer and no email.
    let res = post(
        &t,
        "/api/v1/auth/password-reset",
        json!({ "email": "nobody@example.com" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::ACCEPTED);
    let unknown_answer = res.json();
    let res = post(
        &t,
        "/api/v1/auth/password-reset",
        json!({ "email": "ADA@example.com" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::ACCEPTED);
    assert_eq!(res.json(), unknown_answer);
    let (data, body) = mailbox(&t, "ada@example.com", "core.password-reset")
        .await
        .unwrap();
    assert_eq!(count_emails(&t).await, 1);
    let token = token_in(&body);
    // The live link is in the captured body only: never in the logged data,
    // and the secret value it was rendered from is redacted.
    assert!(data.get("url").is_none(), "{data}");
    assert!(!data.to_string().contains(&token));
    let secret: Value = sqlx::query_scalar("SELECT secret FROM emails")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(secret, json!({ "url": "[redacted]" }));
    assert!(
        body.contains(&format!(
            "http://test.local/admin/reset-password?token={token}"
        )),
        "{body}"
    );
    // Only the token's hash is stored.
    let stored: String = sqlx::query_scalar("SELECT token_hash FROM account_tokens")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_ne!(stored, token);

    // Too short a password: refused, and the token is still good.
    let res = post(
        &t,
        "/api/v1/auth/password-reset/confirm",
        json!({ "token": token, "password": "short" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    let res = post(
        &t,
        "/api/v1/auth/password-reset/confirm",
        json!({ "token": token, "password": NEW_PASSWORD }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    // Every session is gone.
    for s in [&s1, &s2] {
        let res = t.call(Method::GET, "/api/v1/auth/me", Some(s), None).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        login_with(&t, "ada@example.com", PASSWORD).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login_with(&t, "ada@example.com", NEW_PASSWORD).await.status,
        StatusCode::OK
    );

    // The token works once.
    let res = post(
        &t,
        "/api/v1/auth/password-reset/confirm",
        json!({ "token": token, "password": "yet another passphrase" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json()["error"]["code"], "invalid_token");
    assert_eq!(audit_count(&t, "auth.password_reset").await, 1);
    assert_eq!(audit_count(&t, "auth.password_reset_requested").await, 1);

    // An expired token fails.
    post(
        &t,
        "/api/v1/auth/password-reset",
        json!({ "email": "ada@example.com" }),
    )
    .await;
    let (_, body) = mailbox(&t, "ada@example.com", "core.password-reset")
        .await
        .unwrap();
    let token = token_in(&body);
    sqlx::query("UPDATE account_tokens SET expires_at = now() - interval '1 second' WHERE user_id = $1 AND used_at IS NULL")
        .bind(id)
        .execute(&t.state.pool)
        .await
        .unwrap();
    let res = post(
        &t,
        "/api/v1/auth/password-reset/confirm",
        json!({ "token": token, "password": "yet another passphrase" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);

    // A newer link replaces an older one.
    post(
        &t,
        "/api/v1/auth/password-reset",
        json!({ "email": "ada@example.com" }),
    )
    .await;
    let (_, old) = mailbox(&t, "ada@example.com", "core.password-reset")
        .await
        .unwrap();
    post(
        &t,
        "/api/v1/auth/password-reset",
        json!({ "email": "ada@example.com" }),
    )
    .await;
    let (_, new) = mailbox(&t, "ada@example.com", "core.password-reset")
        .await
        .unwrap();
    let confirm = |token: String| {
        post(
            &t,
            "/api/v1/auth/password-reset/confirm",
            json!({ "token": token, "password": "yet another passphrase" }),
        )
    };
    assert_eq!(
        confirm(token_in(&old)).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(confirm(token_in(&new)).await.status, StatusCode::OK);
}

#[tokio::test]
async fn reset_requests_are_rate_limited_per_address_and_ip() {
    let t = setup("acct_reset_limit").await;
    t.user("ada@example.com", Role::Author).await;
    for _ in 0..5 {
        let res = post(
            &t,
            "/api/v1/auth/password-reset",
            json!({ "email": "ada@example.com" }),
        )
        .await;
        assert_eq!(res.status, StatusCode::ACCEPTED);
    }
    let res = post(
        &t,
        "/api/v1/auth/password-reset",
        json!({ "email": "ada@example.com" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    // An unknown address is limited the same way (nothing to tell them apart).
    for _ in 0..5 {
        post(
            &t,
            "/api/v1/auth/password-reset",
            json!({ "email": "x@example.com" }),
        )
        .await;
    }
    let res = post(
        &t,
        "/api/v1/auth/password-reset",
        json!({ "email": "x@example.com" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);

    for i in 0..10 {
        let res = from_ip(
            &t,
            "198.51.100.1",
            Method::POST,
            "/api/v1/auth/password-reset",
            json!({ "email": format!("u{i}@example.com") }),
        )
        .await;
        assert_eq!(res.status, StatusCode::ACCEPTED);
    }
    let res = from_ip(
        &t,
        "198.51.100.1",
        Method::POST,
        "/api/v1/auth/password-reset",
        json!({ "email": "fresh@example.com" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn deactivated_accounts_get_no_reset_email() {
    let t = setup("acct_reset_deactivated").await;
    let admin = t.admin().await;
    let id = t.user("gone@example.com", Role::Author).await;
    t.step_up(&admin).await;
    let res = t
        .call(
            Method::POST,
            &format!("/api/v1/users/{id}/deactivate"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let res = post(
        &t,
        "/api/v1/auth/password-reset",
        json!({ "email": "gone@example.com" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::ACCEPTED);
    assert!(
        mailbox(&t, "gone@example.com", "core.password-reset")
            .await
            .is_none()
    );
}

async fn enable_registration(t: &TestApp) {
    cms_core::settings::set(&t.state.pool, accounts::REGISTRATION_SETTING, &json!(true))
        .await
        .unwrap();
}

#[tokio::test]
async fn admins_turn_registration_on_and_off() {
    let t = setup("acct_reg_toggle").await;
    let admin = t.admin().await;
    t.user("ed@example.com", Role::Editor).await;
    let ed = t.login("ed@example.com").await;
    let toggle = |s: &Session, enabled: bool| {
        let s = s.clone();
        let t = &t;
        async move {
            t.call(
                Method::PUT,
                "/api/v1/users/registration",
                Some(&s),
                Some(json!({ "enabled": enabled })),
            )
            .await
        }
    };
    assert_eq!(toggle(&ed, true).await.status, StatusCode::FORBIDDEN);
    assert_eq!(toggle(&admin, true).await.status, StatusCode::OK);
    assert_eq!(t.get("/api/v1/auth/register").await.status, StatusCode::OK);
    assert_eq!(toggle(&admin, false).await.status, StatusCode::OK);
    assert_eq!(
        t.get("/api/v1/auth/register").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(audit_count(&t, "auth.registration_changed").await, 2);
}

/// A form token issued `age` seconds ago.
fn aged_form_token(t: &TestApp, age: i64) -> String {
    let key = accounts::form_key(&t.state).unwrap();
    accounts::form_token(&key, chrono::Utc::now().timestamp() - age)
}

async fn user_count(t: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&t.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn registration_is_off_by_default() {
    let t = setup("acct_reg_off").await;
    assert_eq!(
        t.get("/api/v1/auth/register").await.status,
        StatusCode::NOT_FOUND
    );
    let res = post(
        &t,
        "/api/v1/auth/register",
        json!({ "email": "new@example.com", "password": NEW_PASSWORD }),
    )
    .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(
        t.get("/api/v1/auth/options").await.json()["registration"],
        false
    );
    assert_eq!(user_count(&t).await, 0);
}

#[tokio::test]
async fn registration_traps_bots_and_needs_email_verification() {
    let t = setup("acct_register").await;
    enable_registration(&t).await;
    assert_eq!(
        t.get("/api/v1/auth/options").await.json()["registration"],
        true
    );
    let form = t.get("/api/v1/auth/register").await;
    assert_eq!(form.status, StatusCode::OK);
    let fresh = form.json()["form_token"].as_str().unwrap().to_string();

    let body = |email: &str, form_token: &str, website: &str| {
        json!({
            "email": email, "password": NEW_PASSWORD, "display_name": "New Person",
            "form_token": form_token, "website": website,
        })
    };
    // Posted at once (time trap) or with the honeypot filled: 202, silently dropped.
    let res = post(
        &t,
        "/api/v1/auth/register",
        body("bot1@example.com", &fresh, ""),
    )
    .await;
    assert_eq!(res.status, StatusCode::ACCEPTED);
    let accepted = res.json();
    let ok_token = aged_form_token(&t, 10);
    let res = post(
        &t,
        "/api/v1/auth/register",
        body("bot2@example.com", &ok_token, "http://spam"),
    )
    .await;
    assert_eq!(res.status, StatusCode::ACCEPTED);
    assert_eq!(res.json(), accepted);
    let res = post(
        &t,
        "/api/v1/auth/register",
        body("bot3@example.com", "forged.token", ""),
    )
    .await;
    assert_eq!(res.status, StatusCode::ACCEPTED);
    assert_eq!(user_count(&t).await, 0);

    // A person: an unverified subscriber and a verification email.
    let res = post(
        &t,
        "/api/v1/auth/register",
        body("new@example.com", &ok_token, ""),
    )
    .await;
    assert_eq!(res.status, StatusCode::ACCEPTED);
    assert_eq!(res.json(), accepted);
    let user = cms_core::users::find_by_email(&t.state.pool, "new@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (user.role.as_str(), user.status.as_str()),
        ("subscriber", "unverified")
    );
    let (data, body_text) = mailbox(&t, "new@example.com", "core.verify-email")
        .await
        .unwrap();
    assert!(
        body_text.contains("/admin/verify-email?token="),
        "{body_text}"
    );
    // The address isn't proved yet: nothing the registrant typed is echoed.
    assert!(!body_text.contains("New Person"), "{body_text}");
    assert!(data.get("url").is_none() && data.get("display_name").is_none());

    // Login before verification is refused (after the right password only).
    let res = login_with(&t, "new@example.com", NEW_PASSWORD).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.json()["error"]["code"], "email_unverified");
    let res = login_with(&t, "new@example.com", "wrong-password").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    let token = token_in(&body_text);
    let res = post(&t, "/api/v1/auth/verify-email", json!({ "token": token })).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let res = post(&t, "/api/v1/auth/verify-email", json!({ "token": token })).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "single use");

    // Registering a verified address again: same answer, nothing new.
    let before = count_emails(&t).await;
    let res = post(
        &t,
        "/api/v1/auth/register",
        body("NEW@example.com", &ok_token, ""),
    )
    .await;
    assert_eq!(res.json(), accepted);
    assert_eq!(count_emails(&t).await, before);

    let res = login_with(&t, "new@example.com", NEW_PASSWORD).await;
    assert_eq!(res.status, StatusCode::OK);
    let s = Session {
        cookie: res.headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string(),
        csrf: res.json()["csrf_token"].as_str().unwrap().to_string(),
    };
    // A subscriber may use /auth but nothing in the admin API.
    let me = t.call(Method::GET, "/api/v1/auth/me", Some(&s), None).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["user"]["role"], "subscriber");
    for path in [
        "/api/v1/objects/core.article",
        "/api/v1/media",
        "/api/v1/types",
        "/api/v1/tokens",
    ] {
        let res = t.call(Method::GET, path, Some(&s), None).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(audit_count(&t, "auth.email_verified").await, 1);
}

#[tokio::test]
async fn registration_is_limited_per_ip() {
    let t = setup("acct_register_limit").await;
    enable_registration(&t).await;
    let token = aged_form_token(&t, 10);
    for i in 0..10 {
        let res = from_ip(
            &t,
            "192.0.2.9",
            Method::POST,
            "/api/v1/auth/register",
            json!({ "email": format!("p{i}@example.com"), "password": NEW_PASSWORD, "form_token": token }),
        )
        .await;
        assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    }
    let res = from_ip(
        &t,
        "192.0.2.9",
        Method::POST,
        "/api/v1/auth/register",
        json!({ "email": "p11@example.com", "password": NEW_PASSWORD, "form_token": token }),
    )
    .await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
}

/// Re-registering an unverified address cancels its older links, so it's
/// also limited per address (from any IP): the fourth try in a window gets the
/// same 202 but sends nothing, and trapped (bot) tries don't use the budget.
#[tokio::test]
async fn registration_is_limited_per_address() {
    let t = setup("acct_register_limit_addr").await;
    enable_registration(&t).await;
    let token = aged_form_token(&t, 10);
    // Trapped tries (honeypot filled) don't count against the address.
    for i in 0..5 {
        let res = from_ip(
            &t,
            &format!("192.0.2.{}", 40 + i),
            Method::POST,
            "/api/v1/auth/register",
            json!({ "email": "pending@example.com", "password": NEW_PASSWORD, "form_token": token, "website": "spam" }),
        )
        .await;
        assert_eq!(res.status, StatusCode::ACCEPTED);
    }
    // Invalid passwords are refused and don't count either.
    for i in 0..5 {
        let res = from_ip(
            &t,
            &format!("192.0.2.{}", 60 + i),
            Method::POST,
            "/api/v1/auth/register",
            json!({ "email": "pending@example.com", "password": "x", "form_token": token }),
        )
        .await;
        assert_eq!(
            res.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            res.text()
        );
    }
    for i in 0..3 {
        let res = from_ip(
            &t,
            &format!("192.0.2.{}", 20 + i),
            Method::POST,
            "/api/v1/auth/register",
            json!({ "email": "Pending@example.com", "password": NEW_PASSWORD, "form_token": token }),
        )
        .await;
        assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    }
    let res = from_ip(
        &t,
        "192.0.2.99",
        Method::POST,
        "/api/v1/auth/register",
        json!({ "email": "pending@example.com", "password": NEW_PASSWORD, "form_token": token }),
    )
    .await;
    let sent = count_emails(&t).await;
    assert_eq!(res.status, StatusCode::ACCEPTED);
    assert_eq!(
        sent, 3,
        "one link per counted try; the fourth sends nothing"
    );
}

#[tokio::test]
async fn admins_list_and_invite_users() {
    let t = setup("acct_users_invite").await;
    let admin = t.admin().await;
    t.user("ed@example.com", Role::Editor).await;
    let ed = t.login("ed@example.com").await;

    let res = t
        .call(Method::GET, "/api/v1/users", Some(&admin), None)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let items = res.json()["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|u| u.get("password_hash").is_none()));
    assert_eq!(
        t.call(Method::GET, "/api/v1/users", Some(&ed), None)
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    async fn invite(t: &TestApp, s: &Session, email: &str, role: &str) -> Res {
        t.call(
            Method::POST,
            "/api/v1/users",
            Some(s),
            Some(json!({ "email": email, "display_name": "Newbie", "role": role })),
        )
        .await
    }
    assert_eq!(
        invite(&t, &ed, "x@example.com", "author").await.status,
        StatusCode::FORBIDDEN
    );
    // Inviting an admin needs step-up; other roles don't.
    let res = invite(&t, &admin, "boss@example.com", "admin").await;
    assert_eq!(res.json()["error"]["code"], "step_up_required");
    let res = invite(&t, &admin, "new@example.com", "author").await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    assert_eq!(res.json()["role"], "author");
    assert_eq!(
        invite(&t, &admin, "NEW@example.com", "author").await.status,
        StatusCode::CONFLICT
    );

    let (data, body) = mailbox(&t, "new@example.com", "core.user-invite")
        .await
        .unwrap();
    assert!(body.contains("invited you to My Site as author"), "{body}");
    assert!(body.contains("&invite=1"), "{body}");
    assert!(data.get("url").is_none(), "{data}");
    // No password yet: login fails until the invite is accepted.
    assert_eq!(
        login_with(&t, "new@example.com", NEW_PASSWORD).await.status,
        StatusCode::UNAUTHORIZED
    );
    let res = post(
        &t,
        "/api/v1/auth/password-reset/confirm",
        json!({ "token": token_in(&body), "password": NEW_PASSWORD }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(
        login_with(&t, "new@example.com", NEW_PASSWORD).await.status,
        StatusCode::OK
    );
    assert_eq!(audit_count(&t, "user.invited").await, 1);
    assert_eq!(audit_count(&t, "auth.invite_accepted").await, 1);
}

#[tokio::test]
async fn role_changes_need_step_up_and_keep_an_admin() {
    let t = setup("acct_users_roles").await;
    let admin = t.admin().await;
    let admin_id = cms_core::users::find_by_email(&t.state.pool, "admin@example.com")
        .await
        .unwrap()
        .unwrap()
        .id;
    let ed = t.user("ed@example.com", Role::Editor).await;
    async fn set_role(t: &TestApp, s: &Session, id: uuid::Uuid, role: &str) -> Res {
        t.call(
            Method::PATCH,
            &format!("/api/v1/users/{id}"),
            Some(s),
            Some(json!({ "role": role })),
        )
        .await
    }
    // Assigning admin without step-up fails.
    let res = set_role(&t, &admin, ed, "admin").await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.json()["error"]["code"], "step_up_required");
    // So does any role change.
    assert_eq!(
        set_role(&t, &admin, ed, "author").await.json()["error"]["code"],
        "step_up_required"
    );
    // A display name alone doesn't need it.
    let res = t
        .call(
            Method::PATCH,
            &format!("/api/v1/users/{ed}"),
            Some(&admin),
            Some(json!({ "display_name": "Eddie" })),
        )
        .await;
    assert_eq!(res.json()["display_name"], "Eddie");

    // The last admin can't be demoted.
    t.step_up(&admin).await;
    let res = set_role(&t, &admin, admin_id, "editor").await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.json()["error"]["code"], "last_admin");

    let res = set_role(&t, &admin, ed, "admin").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["role"], "admin");
    let (details,): (Value,) = sqlx::query_as(
        "SELECT details FROM audit_log WHERE action = 'user.role_changed' AND target = $1",
    )
    .bind(ed.to_string())
    .fetch_one(&t.state.pool)
    .await
    .unwrap();
    assert_eq!(details, json!({ "from": "editor", "to": "admin" }));
    assert_eq!(
        set_role(&t, &admin, ed, "nonsense").await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    // With another admin, demoting the first one (yourself) works, and takes
    // effect on the very next request.
    assert_eq!(
        set_role(&t, &admin, admin_id, "editor").await.status,
        StatusCode::OK
    );
    let res = t
        .call(Method::GET, "/api/v1/users", Some(&admin), None)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn deactivating_revokes_sessions_and_tokens() {
    let t = setup("acct_users_deactivate").await;
    let admin = t.admin().await;
    let admin_id = cms_core::users::find_by_email(&t.state.pool, "admin@example.com")
        .await
        .unwrap()
        .unwrap()
        .id;
    let ed = t.user("ed@example.com", Role::Editor).await;
    let ed_session = t.login("ed@example.com").await;
    let pat = tokens::create(
        &t.state.pool,
        ed,
        Role::Editor,
        tokens::NewToken {
            name: "laptop",
            role: None,
            scopes: vec![tokens::Scope::ContentRead],
            days: None,
        },
    )
    .await
    .unwrap();
    assert!(
        tokens::authenticate(&t.state.pool, &pat.token)
            .await
            .unwrap()
            .is_ok()
    );

    let path = format!("/api/v1/users/{ed}/deactivate");
    let res = t.call(Method::POST, &path, Some(&admin), None).await;
    assert_eq!(res.json()["error"]["code"], "step_up_required");
    t.step_up(&admin).await;
    let res = t.call(Method::POST, &path, Some(&admin), None).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["status"], "deactivated");

    let me = t
        .call(Method::GET, "/api/v1/auth/me", Some(&ed_session), None)
        .await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);
    assert!(
        tokens::authenticate(&t.state.pool, &pat.token)
            .await
            .unwrap()
            .is_err()
    );
    // A deactivated account answers like a wrong password.
    let res = login_with(&t, "ed@example.com", PASSWORD).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.json()["error"]["code"], "invalid_credentials");
    let (details,): (Value,) =
        sqlx::query_as("SELECT details FROM audit_log WHERE action = 'user.deactivated'")
            .fetch_one(&t.state.pool)
            .await
            .unwrap();
    assert_eq!(
        details,
        json!({ "sessions_revoked": 1, "tokens_revoked": 1 })
    );

    // You can't deactivate yourself, or the last admin.
    let res = t
        .call(
            Method::POST,
            &format!("/api/v1/users/{admin_id}/deactivate"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.json()["error"]["code"], "cannot_deactivate_self");

    // Reactivation lets them log in again; old tokens stay revoked.
    let res = t
        .call(
            Method::POST,
            &format!("/api/v1/users/{ed}/reactivate"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.json()["status"], "active");
    assert_eq!(
        login_with(&t, "ed@example.com", PASSWORD).await.status,
        StatusCode::OK
    );
    assert!(
        tokens::authenticate(&t.state.pool, &pat.token)
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(audit_count(&t, "user.reactivated").await, 1);
}

#[tokio::test]
async fn the_last_admin_cant_be_deactivated() {
    let t = setup("acct_users_last_admin").await;
    let admin = t.admin().await;
    let other = t.user("second@example.com", Role::Admin).await;
    let second = t.login("second@example.com").await;
    let first = cms_core::users::find_by_email(&t.state.pool, "admin@example.com")
        .await
        .unwrap()
        .unwrap()
        .id;
    t.step_up(&admin).await;
    t.step_up(&second).await;
    let res = t
        .call(
            Method::POST,
            &format!("/api/v1/users/{other}/deactivate"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    // `second` is gone, so `admin` is the only active admin: not even another
    // actor may deactivate them.
    let res = cms_core::users::deactivate(&t.state.pool, other, first).await;
    assert_eq!(res.unwrap_err().code, "last_admin");
}

/// Registers `email` through the API (a form token old enough for the trap).
async fn register(t: &TestApp, email: &str, password: &str, name: &str) -> Res {
    let token = aged_form_token(t, 10);
    post(
        t,
        "/api/v1/auth/register",
        json!({ "email": email, "password": password, "display_name": name, "form_token": token }),
    )
    .await
}

async fn user_row(t: &TestApp, email: &str) -> cms_core::users::User {
    cms_core::users::find_by_email(&t.state.pool, email)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn reregistering_an_unverified_address_lets_the_mailbox_owner_choose_the_password() {
    let t = setup("acct_squat").await;
    enable_registration(&t).await;
    // A squatter registers the victim's address first.
    let squatter_pw = "the squatter's passphrase";
    assert_eq!(
        register(
            &t,
            "victim@example.com",
            squatter_pw,
            "Win a prize at spam.example"
        )
        .await
        .status,
        StatusCode::ACCEPTED
    );
    let (_, first) = mailbox(&t, "victim@example.com", "core.verify-email")
        .await
        .unwrap();
    assert!(!first.contains("spam.example"), "{first}");

    // The owner registers too: same answer, and a fresh link.
    assert_eq!(
        register(&t, "victim@example.com", NEW_PASSWORD, "Victor")
            .await
            .status,
        StatusCode::ACCEPTED
    );
    let (_, second) = mailbox(&t, "victim@example.com", "core.verify-email")
        .await
        .unwrap();
    assert_ne!(token_in(&first), token_in(&second));
    assert!(
        second.contains("/admin/reset-password?token=") && second.contains("&verify=1"),
        "{second}"
    );
    let user = user_row(&t, "victim@example.com").await;
    assert_eq!(user.status, "unverified");
    assert!(
        user.password_hash.is_none(),
        "no registrant's password survives"
    );

    // The squatter's link (had they intercepted it) is dead; so is their password.
    let res = post(
        &t,
        "/api/v1/auth/verify-email",
        json!({ "token": token_in(&first) }),
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);

    // The mailbox owner confirms and chooses the password in one step.
    let res = post(
        &t,
        "/api/v1/auth/password-reset/confirm",
        json!({ "token": token_in(&second), "password": NEW_PASSWORD }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let user = user_row(&t, "victim@example.com").await;
    assert_eq!(user.status, "active");
    assert!(user.email_verified_at.is_some());
    assert_eq!(
        login_with(&t, "victim@example.com", squatter_pw)
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login_with(&t, "victim@example.com", NEW_PASSWORD)
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(audit_count(&t, "auth.verification_resent").await, 1);
}

#[tokio::test]
async fn a_reset_request_for_an_unverified_account_sends_a_fresh_confirmation() {
    let t = setup("acct_reset_unverified").await;
    enable_registration(&t).await;
    register(&t, "late@example.com", NEW_PASSWORD, "Late").await;
    let (_, first) = mailbox(&t, "late@example.com", "core.verify-email")
        .await
        .unwrap();
    let res = post(
        &t,
        "/api/v1/auth/password-reset",
        json!({ "email": "late@example.com" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::ACCEPTED);
    // Not a reset email (the account can't log in yet): a new confirmation.
    assert!(
        mailbox(&t, "late@example.com", "core.password-reset")
            .await
            .is_none()
    );
    let (_, second) = mailbox(&t, "late@example.com", "core.verify-email")
        .await
        .unwrap();
    assert_ne!(token_in(&first), token_in(&second));
    assert!(second.contains("&verify=1"), "{second}");
    let res = post(
        &t,
        "/api/v1/auth/verify-email",
        json!({ "token": token_in(&first) }),
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "the old link is dead");
    let chosen = "chosen after the reset request";
    let res = post(
        &t,
        "/api/v1/auth/password-reset/confirm",
        json!({ "token": token_in(&second), "password": chosen }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(user_row(&t, "late@example.com").await.status, "active");
    assert_eq!(
        login_with(&t, "late@example.com", chosen).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn reactivating_restores_the_previous_status() {
    let t = setup("acct_reactivate_status").await;
    enable_registration(&t).await;
    let admin = t.admin().await;
    t.step_up(&admin).await;
    register(&t, "pending@example.com", NEW_PASSWORD, "").await;
    let id = user_row(&t, "pending@example.com").await.id;
    for action in ["deactivate", "reactivate"] {
        let res = t
            .call(
                Method::POST,
                &format!("/api/v1/users/{id}/{action}"),
                Some(&admin),
                None,
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    }
    assert_eq!(
        user_row(&t, "pending@example.com").await.status,
        "unverified"
    );
    let res = login_with(&t, "pending@example.com", NEW_PASSWORD).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.json()["error"]["code"], "email_unverified");

    // An active account comes back active.
    let ed = t.user("ed@example.com", Role::Editor).await;
    let admin_id = user_row(&t, "admin@example.com").await.id;
    cms_core::users::deactivate(&t.state.pool, admin_id, ed)
        .await
        .unwrap();
    let back = cms_core::users::reactivate(&t.state.pool, admin_id, ed)
        .await
        .unwrap();
    assert_eq!(back.status, "active");
}

#[tokio::test]
async fn a_password_reset_revokes_mcp_tokens_and_clears_the_lockout() {
    let t = setup("acct_reset_revokes").await;
    let id = t.user("ada@example.com", Role::Editor).await;
    let pat = tokens::create(
        &t.state.pool,
        id,
        Role::Editor,
        tokens::NewToken {
            name: "laptop",
            role: None,
            scopes: vec![tokens::Scope::ContentRead],
            days: None,
        },
    )
    .await
    .unwrap();
    // Someone guesses until the account is locked out.
    for _ in 0..10 {
        assert_eq!(
            login_with(&t, "ada@example.com", "wrong-password")
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        login_with(&t, "ada@example.com", PASSWORD).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );

    post(
        &t,
        "/api/v1/auth/password-reset",
        json!({ "email": "ada@example.com" }),
    )
    .await;
    let (_, body) = mailbox(&t, "ada@example.com", "core.password-reset")
        .await
        .unwrap();
    let res = post(
        &t,
        "/api/v1/auth/password-reset/confirm",
        json!({ "token": token_in(&body), "password": NEW_PASSWORD }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(
        tokens::authenticate(&t.state.pool, &pat.token)
            .await
            .unwrap()
            .is_err(),
        "the PAT is revoked"
    );
    let (details,): (Value,) =
        sqlx::query_as("SELECT details FROM audit_log WHERE action = 'auth.password_reset'")
            .fetch_one(&t.state.pool)
            .await
            .unwrap();
    assert_eq!(details["tokens_revoked"], 1);
    // The owner proved the inbox: the lockout is lifted.
    assert_eq!(
        login_with(&t, "ada@example.com", NEW_PASSWORD).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn account_requests_use_their_own_limiter() {
    let t = setup("acct_own_limiter").await;
    enable_registration(&t).await;
    for i in 0..5 {
        post(
            &t,
            "/api/v1/auth/password-reset",
            json!({ "email": format!("nobody{i}@example.com") }),
        )
        .await;
    }
    register(&t, "someone@example.com", NEW_PASSWORD, "").await;
    assert_eq!(
        t.state.login_limiter.tracked_keys(),
        0,
        "reset and registration keys never reach the login limiter"
    );
    assert!(t.state.account_limiter.tracked_keys() >= 5);
}

#[tokio::test]
async fn invited_admins_without_a_password_dont_count_as_another_admin() {
    let t = setup("acct_invited_admin").await;
    let admin = t.admin().await;
    t.step_up(&admin).await;
    let res = t
        .call(
            Method::POST,
            "/api/v1/users",
            Some(&admin),
            Some(json!({ "email": "boss@example.com", "role": "admin" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let admin_id = user_row(&t, "admin@example.com").await.id;
    let res = t
        .call(
            Method::PATCH,
            &format!("/api/v1/users/{admin_id}"),
            Some(&admin),
            Some(json!({ "role": "editor" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
    assert_eq!(res.json()["error"]["code"], "last_admin");
}

#[tokio::test]
async fn a_refused_role_change_leaves_the_display_name_alone() {
    let t = setup("acct_patch_atomic").await;
    let admin = t.admin().await;
    t.step_up(&admin).await;
    let me = user_row(&t, "admin@example.com").await;
    let res = t
        .call(
            Method::PATCH,
            &format!("/api/v1/users/{}", me.id),
            Some(&admin),
            Some(json!({ "display_name": "Renamed", "role": "editor" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.json()["error"]["code"], "last_admin");
    let after = user_row(&t, "admin@example.com").await;
    assert_eq!(after.display_name, me.display_name, "nothing changed");
    assert_eq!(after.role, "admin");
    // Both together succeed when allowed.
    let ed = t.user("ed@example.com", Role::Editor).await;
    let res = t
        .call(
            Method::PATCH,
            &format!("/api/v1/users/{ed}"),
            Some(&admin),
            Some(json!({ "display_name": "Eddie", "role": "author" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(
        (
            res.json()["display_name"].clone(),
            res.json()["role"].clone()
        ),
        (json!("Eddie"), json!("author"))
    );
}
