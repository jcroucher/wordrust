//! Email (E09b): SMTP and capture transports, templates, queue-backed
//! delivery with retries and dead-letter, the delivery log, and the
//! real-recipient guard. SMTP runs against a fault-injecting fake server.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{Method, StatusCode};
use cms_core::AppState;
use cms_core::auth::Role;
use cms_core::email;
use cms_core::jobs::worker::{Worker, WorkerConfig};
use common::smtp::{Behavior, FakeSmtp};
use common::{TestApp, setup_with_config, use_smtp};
use serde_json::json;
use uuid::Uuid;

fn fast_worker(state: &AppState) -> Worker {
    Worker::new(
        state.clone(),
        WorkerConfig {
            retry_base: Duration::ZERO,
            poll_interval: Duration::from_millis(10),
            ..WorkerConfig::default()
        },
    )
}

async fn smtp_app(name: &str, plan: &[Behavior]) -> (TestApp, FakeSmtp) {
    let smtp = FakeSmtp::start(plan, None).await;
    let port = smtp.port;
    let t = setup_with_config(name, |c| use_smtp(c, port, None)).await;
    (t, smtp)
}

async fn queue(t: &TestApp, template: &str, to: &str, data: serde_json::Value) -> Uuid {
    let mut tx = t.state.pool.begin().await.unwrap();
    let id = email::enqueue(&mut tx, None, template, to, &data)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    id
}

async fn row(t: &TestApp, id: Uuid) -> email::Email {
    email::find(&t.state.pool, id).await.unwrap().unwrap()
}

async fn job_status(t: &TestApp, id: Uuid) -> String {
    sqlx::query_scalar("SELECT status FROM jobs WHERE dedupe_key = $1")
        .bind(format!("email:{id}"))
        .fetch_one(&t.state.pool)
        .await
        .unwrap()
}

/// Ticks the worker until `id` leaves queued/failed, at most `max` times.
async fn drain(t: &TestApp, id: Uuid, max: usize) -> email::Email {
    let worker = fast_worker(&t.state);
    for _ in 0..max {
        worker.tick().await.unwrap();
        let e = row(t, id).await;
        if e.status != "queued" && e.status != "failed" {
            return e;
        }
    }
    row(t, id).await
}

#[tokio::test]
async fn a_transient_failure_retries_and_delivers_once() {
    let (t, smtp) = smtp_app(
        "email_transient",
        &[Behavior::Transient, Behavior::Transient],
    )
    .await;
    let id = queue(
        &t,
        "core.test",
        "guest@example.com",
        json!({ "sent_by": "Grace" }),
    )
    .await;

    let e = drain(&t, id, 10).await;
    assert_eq!(e.status, "sent", "{e:?}");
    assert_eq!(e.attempts, 3);
    assert_eq!(e.transport.as_deref(), Some("smtp"));
    assert_eq!(e.subject.as_deref(), Some("Test email from My Site"));
    // Sent email doesn't keep its body (it may hold single-use links).
    assert_eq!(e.body_text, None);
    assert_eq!(job_status(&t, id).await, "done");

    let messages = smtp.messages();
    assert_eq!(messages.len(), 1, "delivered exactly once");
    let m = &messages[0];
    assert!(m.contains("Subject: Test email from My Site"), "{m}");
    assert!(m.contains(&format!("Message-ID: <{id}@test.local>")), "{m}");
    assert!(m.contains("multipart/alternative"), "{m}");
    assert!(m.contains("sent by Grace"), "{m}");

    // More ticks, even a redelivered job, never send it again.
    let worker = fast_worker(&t.state);
    worker.tick().await.unwrap();
    email::deliver(&t.state, id, false).await.unwrap();
    assert_eq!(smtp.messages().len(), 1);
    assert_eq!(smtp.connections(), 3);
}

#[tokio::test]
async fn a_permanent_failure_dead_letters_without_retrying() {
    let (t, smtp) = smtp_app("email_permanent", &[Behavior::Permanent]).await;
    let id = queue(
        &t,
        "core.test",
        "nobody@example.com",
        json!({ "sent_by": "G" }),
    )
    .await;
    let e = drain(&t, id, 3).await;
    assert_eq!(e.status, "dead");
    assert_eq!(e.attempts, 1);
    let error = e.error.unwrap();
    assert!(error.contains("550"), "{error}");
    // The SMTP reply echoed an address; the stored error masks it.
    assert!(!error.contains("someone@example.com"), "{error}");
    assert!(error.contains("s***@e***.com"), "{error}");
    assert_eq!(job_status(&t, id).await, "done", "the job isn't retried");
    fast_worker(&t.state).tick().await.unwrap();
    assert_eq!(smtp.connections(), 1);
    assert!(smtp.messages().is_empty());
}

#[tokio::test]
async fn the_last_transient_failure_dead_letters_the_email_and_the_job() {
    let plan = vec![Behavior::Transient; email::MAX_ATTEMPTS as usize + 2];
    let (t, smtp) = smtp_app("email_exhausted", &plan).await;
    let id = queue(
        &t,
        "core.test",
        "guest@example.com",
        json!({ "sent_by": "G" }),
    )
    .await;
    let e = drain(&t, id, email::MAX_ATTEMPTS as usize + 2).await;
    assert_eq!(e.status, "dead");
    assert_eq!(e.attempts, email::MAX_ATTEMPTS);
    assert!(e.error.unwrap().contains("451"));
    assert_eq!(job_status(&t, id).await, "dead");
    assert_eq!(smtp.connections(), email::MAX_ATTEMPTS as usize);
}

#[tokio::test]
async fn an_idempotency_key_suppresses_duplicates() {
    let (t, smtp) = smtp_app("email_dupes", &[]).await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        let mut tx = t.state.pool.begin().await.unwrap();
        ids.push(
            email::enqueue_with_key(
                &mut tx,
                Some("events"),
                "core.test",
                "guest@example.com",
                &json!({ "sent_by": "G" }),
                Some("rsvp:42:confirmation"),
            )
            .await
            .unwrap(),
        );
        tx.commit().await.unwrap();
    }
    assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM emails")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    let e = drain(&t, ids[0], 3).await;
    assert_eq!(e.status, "sent");
    fast_worker(&t.state).tick().await.unwrap();
    assert_eq!(smtp.messages().len(), 1);
}

#[tokio::test]
async fn capture_keeps_the_rendered_email_including_the_rsvp_confirmation() {
    let t = common::setup("email_capture").await;
    let id = queue(
        &t,
        "events.rsvp-confirmation",
        "bob@example.com",
        json!({ "event_title": "Rust <meetup>", "starts_at": "2026-11-01T18:00:00Z" }),
    )
    .await;
    let e = drain(&t, id, 2).await;
    assert_eq!(e.status, "captured");
    assert_eq!(e.subject.as_deref(), Some("You're going to Rust <meetup>"));
    assert!(
        e.body_text
            .unwrap()
            .contains("Rust <meetup> on 2026-11-01T18:00:00Z")
    );
    assert!(
        e.body_html
            .unwrap()
            .contains("<strong>Rust &lt;meetup&gt;</strong>")
    );

    // A template nobody provides is still captured (readable as data) ...
    let id = queue(&t, "events/unknown", "bob@example.com", json!({ "n": 1 })).await;
    let e = drain(&t, id, 2).await;
    assert_eq!(e.status, "captured");
    assert_eq!(e.subject.as_deref(), Some("events/unknown"));
}

#[tokio::test]
async fn smtp_never_sends_a_missing_template_or_a_missing_variable() {
    let (t, smtp) = smtp_app("email_strict", &[]).await;
    let missing = queue(&t, "events/unknown", "bob@example.com", json!({})).await;
    let e = drain(&t, missing, 2).await;
    assert_eq!(e.status, "dead");
    assert!(e.error.unwrap().contains("no email template"));
    let undefined = queue(&t, "core.test", "bob@example.com", json!({})).await;
    let e = drain(&t, undefined, 2).await;
    assert_eq!(e.status, "dead");
    assert!(e.error.unwrap().contains("undefined"));
    assert!(smtp.messages().is_empty());
}

/// Captures log output while `f` runs on this thread.
async fn with_logs<F: std::future::Future>(f: F) -> (F::Output, String) {
    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let buf = Buf::default();
    let writer = buf.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let out = f.await;
    drop(guard);
    let logs = String::from_utf8_lossy(&buf.0.lock().unwrap()).into_owned();
    (out, logs)
}

#[tokio::test]
async fn test_send_reports_bad_credentials_readably_and_never_logs_them() {
    const PASSWORD: &str = "s3cret-smtp-password-xyz";
    let smtp = FakeSmtp::start(&[], Some(("site", "the-right-one"))).await;
    let port = smtp.port;
    let t = setup_with_config("email_test_send", |c| {
        use_smtp(c, port, Some(("site", PASSWORD)))
    })
    .await;
    let s = t.admin().await;
    let (res, logs) = with_logs(t.call(
        Method::POST,
        "/api/v1/email/test",
        Some(&s),
        Some(json!({ "to": "ops@example.com" })),
    ))
    .await;
    assert_eq!(res.status, StatusCode::BAD_GATEWAY, "{}", res.text());
    let body = res.json();
    assert_eq!(body["error"]["code"], "send_failed");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("rejected the username or password"),
        "{message}"
    );
    assert_eq!(smtp.auth_attempts(), ["site"]);
    for text in [&logs, &res.text(), &format!("{:?}", t.state.config)] {
        assert!(!text.contains(PASSWORD), "the SMTP password leaked: {text}");
    }
    // The failed test send is in the log as dead, not retried.
    let log = email::log(&t.state.pool, Some("dead"), 10).await.unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].template, "core.test");

    // Editors can't test-send.
    t.user("ed@example.com", Role::Editor).await;
    let ed = t.login("ed@example.com").await;
    let res = t
        .call(
            Method::POST,
            "/api/v1/email/test",
            Some(&ed),
            Some(json!({})),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_send_through_smtp_succeeds() {
    let smtp = FakeSmtp::start(&[], Some(("site", "pw-ok"))).await;
    let port = smtp.port;
    let t = setup_with_config("email_test_ok", |c| {
        use_smtp(c, port, Some(("site", "pw-ok")))
    })
    .await;
    let s = t.admin().await;
    let res = t
        .call(
            Method::POST,
            "/api/v1/email/test",
            Some(&s),
            Some(json!({})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["status"], "sent");
    let m = &smtp.messages()[0];
    assert!(m.contains("To: admin@example.com"), "{m}");
    assert!(
        m.contains("From: \"Test Site\" <site@test.local>")
            || m.contains("From: Test Site <site@test.local>"),
        "{m}"
    );
}

#[tokio::test]
async fn the_transport_setting_selects_smtp_only_after_step_up() {
    let smtp = FakeSmtp::start(&[], None).await;
    let port = smtp.port;
    let t = setup_with_config("email_settings", |c| {
        use_smtp(c, port, None);
        c.email.transport = "capture".into();
    })
    .await;
    let s = t.admin().await;
    let res = t
        .call(Method::GET, "/api/v1/email/settings", Some(&s), None)
        .await;
    assert_eq!(res.json()["transport"], "capture");
    assert_eq!(res.json()["smtp"]["password_set"], false);

    let set = |transport: &'static str| {
        t.call(
            Method::PATCH,
            "/api/v1/email/settings",
            Some(&s),
            Some(json!({ "transport": transport })),
        )
    };
    let res = set("smtp").await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.json()["error"]["code"], "step_up_required");
    common_step_up(&t, &s).await;
    let res = set("smtp").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["transport"], "smtp");

    let id = queue(&t, "core.test", "x@example.com", json!({ "sent_by": "G" })).await;
    assert_eq!(drain(&t, id, 2).await.status, "sent");
    assert_eq!(smtp.messages().len(), 1);

    // Back to capture: no step-up needed to stop sending.
    let res = set("capture").await;
    assert_eq!(res.status, StatusCode::OK);
    let id = queue(&t, "core.test", "x@example.com", json!({ "sent_by": "G" })).await;
    assert_eq!(drain(&t, id, 2).await.status, "captured");
    assert_eq!(smtp.messages().len(), 1);
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'email.transport_changed'",
    )
    .fetch_one(&t.state.pool)
    .await
    .unwrap();
    assert_eq!(audited, 2);
}

async fn common_step_up(t: &TestApp, s: &common::Session) {
    t.step_up(s).await;
}

#[tokio::test]
async fn a_capture_only_state_never_delivers_even_with_smtp_selected() {
    let (t, smtp) = smtp_app("email_guard", &[]).await;
    t.state.force_email_capture();
    let id = queue(
        &t,
        "core.test",
        "real@example.com",
        json!({ "sent_by": "G" }),
    )
    .await;
    let e = drain(&t, id, 2).await;
    assert_eq!(e.status, "captured");
    assert_eq!(smtp.connections(), 0);
    let s = t.admin().await;
    let res = t
        .call(Method::GET, "/api/v1/email/settings", Some(&s), None)
        .await;
    assert_eq!(res.json()["transport"], "capture");
    assert_eq!(res.json()["capture_only"], true);

    // Configured capture-only (sandbox and CI hosts) works the same way.
    let smtp2 = FakeSmtp::start(&[], None).await;
    let port = smtp2.port;
    let t2 = setup_with_config("email_guard_cfg", |c| {
        use_smtp(c, port, None);
        c.email.capture_only = true;
    })
    .await;
    let id = queue(
        &t2,
        "core.test",
        "real@example.com",
        json!({ "sent_by": "G" }),
    )
    .await;
    assert_eq!(drain(&t2, id, 2).await.status, "captured");
    assert_eq!(smtp2.connections(), 0);
}

#[tokio::test]
async fn the_delivery_log_masks_recipients_and_shows_detail_to_admins_only() {
    let t = common::setup("email_log").await;
    let id = queue(
        &t,
        "core.test",
        "john.doe@example.com",
        json!({ "sent_by": "G" }),
    )
    .await;
    drain(&t, id, 2).await;
    let s = t.admin().await;
    let res = t.call(Method::GET, "/api/v1/emails", Some(&s), None).await;
    assert_eq!(res.status, StatusCode::OK);
    let item = &res.json()["items"][0];
    assert_eq!(item["to"], "j***@e***.com");
    assert_eq!(item["status"], "captured");
    assert!(
        item.get("data").is_none() && item.get("body_text").is_none(),
        "{item}"
    );
    assert!(!res.text().contains("john.doe"));

    let res = t
        .call(Method::GET, "/api/v1/emails?status=dead", Some(&s), None)
        .await;
    assert_eq!(res.json()["items"].as_array().unwrap().len(), 0);

    let res = t
        .call(Method::GET, &format!("/api/v1/emails/{id}"), Some(&s), None)
        .await;
    assert_eq!(res.json()["to_addr"], "john.doe@example.com");
    assert!(
        res.json()["body_text"]
            .as_str()
            .unwrap()
            .contains("sent by G")
    );

    for role in [Role::Editor, Role::Author] {
        let email = format!("{}@example.com", role.as_str());
        t.user(&email, role).await;
        let other = t.login(&email).await;
        for path in ["/api/v1/emails".to_string(), format!("/api/v1/emails/{id}")] {
            let res = t.call(Method::GET, &path, Some(&other), None).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN, "{role:?} {path}");
        }
    }

    // What the agent's `email.deliveries` tool gets: status only.
    let d = email::deliveries(&t.state, &email::DeliveryFilter::default())
        .await
        .unwrap();
    let v = serde_json::to_value(&d).unwrap();
    let text = v.to_string();
    assert_eq!(v[0]["status"], "captured");
    assert_eq!(v[0]["template"], "core.test");
    assert_eq!(v[0]["recipient_hash"].as_str().unwrap().len(), 16);
    for leak in ["john", "example.com", "subject", "body", "data", "to_addr"] {
        assert!(!text.contains(leak), "{leak} in {text}");
    }
}

#[tokio::test]
async fn deliveries_filter_hash_recipients_and_mask_errors() {
    let t = common::setup("email_deliveries").await;
    let a = queue(
        &t,
        "core.test",
        "Ann@Example.com",
        json!({ "sent_by": "G" }),
    )
    .await;
    drain(&t, a, 2).await;
    let b = queue(
        &t,
        "core.test",
        "ann@example.com",
        json!({ "sent_by": "G" }),
    )
    .await;
    drain(&t, b, 2).await;
    let c = queue(
        &t,
        "core.test",
        "bob@example.org",
        json!({ "sent_by": "G" }),
    )
    .await;
    drain(&t, c, 2).await;
    sqlx::query(
        "UPDATE emails SET status = 'dead', error = '550 5.1.1 <bob@example.org>: user unknown' WHERE id = $1",
    )
    .bind(c)
    .execute(&t.state.pool)
    .await
    .unwrap();

    let all = email::deliveries(&t.state, &email::DeliveryFilter::default())
        .await
        .unwrap();
    assert_eq!(all.len(), 3);
    let hash = |id: Uuid| {
        all.iter()
            .find(|d| d.id == id)
            .unwrap()
            .recipient_hash
            .clone()
    };
    // The same address (any case) hashes alike; another doesn't.
    assert_eq!(hash(a), hash(b));
    assert_ne!(hash(a), hash(c));
    let dead = email::deliveries(
        &t.state,
        &email::DeliveryFilter {
            status: Some("dead".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(dead.len(), 1);
    assert_eq!(
        dead[0].error.as_deref(),
        Some("550 5.1.1 <b***@e***.org>: user unknown")
    );
    let none = email::deliveries(
        &t.state,
        &email::DeliveryFilter {
            template: Some("core.password-reset".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(none.is_empty());
    let later = email::deliveries(
        &t.state,
        &email::DeliveryFilter {
            since: Some(chrono::Utc::now() + chrono::Duration::minutes(1)),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(later.is_empty());
    let bad = email::deliveries(
        &t.state,
        &email::DeliveryFilter {
            status: Some("bounced; DROP".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn the_delivery_log_is_purged_after_the_retention() {
    let t = common::setup("email_purge").await;
    let old = queue(
        &t,
        "core.test",
        "old@example.com",
        json!({ "sent_by": "G" }),
    )
    .await;
    drain(&t, old, 2).await;
    let recent = queue(
        &t,
        "core.test",
        "new@example.com",
        json!({ "sent_by": "G" }),
    )
    .await;
    drain(&t, recent, 2).await;
    // An old email still queued is never purged.
    let waiting = queue(
        &t,
        "core.test",
        "wait@example.com",
        json!({ "sent_by": "G" }),
    )
    .await;
    for id in [old, waiting] {
        sqlx::query("UPDATE emails SET created_at = now() - interval '31 days' WHERE id = $1")
            .bind(id)
            .execute(&t.state.pool)
            .await
            .unwrap();
    }
    let ids = || async {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM emails ORDER BY created_at")
            .fetch_all(&t.state.pool)
            .await
            .unwrap()
    };
    assert_eq!(email::purge(&t.state, chrono::Utc::now()).await.unwrap(), 1);
    let left = ids().await;
    assert!(!left.contains(&old) && left.contains(&recent) && left.contains(&waiting));
    let audited: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'email.purge'")
            .fetch_one(&t.state.pool)
            .await
            .unwrap();
    assert_eq!(audited, 1);
    // The setting: 0 keeps everything; 1 day drops the recent one a week on.
    cms_core::settings::set(&t.state.pool, "email.retention_days", &json!(0))
        .await
        .unwrap();
    let week = chrono::Utc::now() + chrono::Duration::days(7);
    assert_eq!(email::purge(&t.state, week).await.unwrap(), 0);
    cms_core::settings::set(&t.state.pool, "email.retention_days", &json!(1))
        .await
        .unwrap();
    assert_eq!(email::purge(&t.state, week).await.unwrap(), 1);
    assert_eq!(ids().await, [waiting]);
    // It's a core cron job.
    assert!(
        cms_core::jobs::CORE_CRON
            .iter()
            .any(|(name, _)| *name == email::PURGE_JOB)
    );
}

/// The token in a link `…?token=<64 hex>` inside `text`.
fn token_in(text: &str) -> String {
    text.split("token=").nth(1).expect("a link")[..64].to_string()
}

/// Everything the row holds, as text.
async fn row_text(t: &TestApp, id: Uuid) -> String {
    sqlx::query_scalar("SELECT row_to_json(e)::text FROM emails e WHERE id = $1")
        .bind(id)
        .fetch_one(&t.state.pool)
        .await
        .unwrap()
}

async fn newest_email(t: &TestApp) -> Uuid {
    sqlx::query_scalar("SELECT id FROM emails ORDER BY created_at DESC LIMIT 1")
        .fetch_one(&t.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_sent_account_link_leaves_no_token_in_the_database() {
    let (t, smtp) = smtp_app("email_secret_sent", &[Behavior::Accept]).await;
    t.user("ada@example.com", Role::Editor).await;
    cms_core::accounts::request_reset(&t.state, "ada@example.com")
        .await
        .unwrap();
    let id = newest_email(&t).await;
    let e = drain(&t, id, 3).await;
    assert_eq!(e.status, "sent");
    let messages = smtp.messages();
    assert_eq!(messages.len(), 1);
    let token = token_in(&messages[0]);
    let stored = row_text(&t, id).await;
    assert!(!stored.contains(&token), "{stored}");
    assert_eq!(e.secret, Some(json!({ "url": "[redacted]" })));
    assert!(e.data.get("url").is_none());
}

#[tokio::test]
async fn a_dead_account_link_is_redacted_too() {
    let (t, _smtp) = smtp_app("email_secret_dead", &[Behavior::Permanent]).await;
    t.user("ada@example.com", Role::Editor).await;
    cms_core::accounts::request_reset(&t.state, "ada@example.com")
        .await
        .unwrap();
    let id = newest_email(&t).await;
    let e = drain(&t, id, 3).await;
    assert_eq!(e.status, "dead");
    assert_eq!(e.secret, Some(json!({ "url": "[redacted]" })));
    assert!(!row_text(&t, id).await.contains("token="));
}

#[tokio::test]
async fn captured_account_links_show_in_the_dev_mailbox_only_while_capturing() {
    let t = common::setup("email_secret_capture").await;
    let s = t.admin().await;
    t.user("ada@example.com", Role::Editor).await;
    cms_core::accounts::request_reset(&t.state, "ada@example.com")
        .await
        .unwrap();
    let id = newest_email(&t).await;
    let e = drain(&t, id, 3).await;
    assert_eq!(e.status, "captured");
    let token = token_in(e.body_text.as_deref().unwrap());

    // The admin log never shows it, list or detail.
    let res = t
        .call(Method::GET, &format!("/api/v1/emails/{id}"), Some(&s), None)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(!res.text().contains(&token), "{}", res.text());
    assert_eq!(res.json()["body_redacted"], true);
    assert_eq!(res.json()["body_text"], serde_json::Value::Null);
    assert!(res.json()["data"].get("url").is_none());
    let res = t.call(Method::GET, "/api/v1/emails", Some(&s), None).await;
    assert!(!res.text().contains(&token));

    // The dev mailbox shows the captured body while capture is the transport.
    let res = t
        .call(Method::GET, "/api/v1/dev/emails", Some(&s), None)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.text().contains(&token));
    assert!(res.json()["items"][0]["data"].get("url").is_none());

    // Once a real transport is selected, it doesn't.
    cms_core::settings::set(&t.state.pool, email::TRANSPORT_SETTING, &json!("smtp"))
        .await
        .unwrap();
    let res = t
        .call(Method::GET, "/api/v1/dev/emails", Some(&s), None)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(!res.text().contains(&token), "{}", res.text());
}
