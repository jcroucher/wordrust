//! The install wizard (E07-09, DoD 1.2): a fresh install completes; it can't
//! finish without the key backup; it refuses on populated data.
mod common;

use axum::http::{Method, StatusCode, header};
use cms_core::auth::Role;
use common::{TestApp, setup};
use serde_json::{Value, json};

fn code(app: &TestApp) -> String {
    std::fs::read_to_string(app.state.config.data_root().secrets().join("install.token"))
        .unwrap()
        .trim()
        .to_string()
}

fn answers(code: &str, key_backup: Value) -> Value {
    json!({
        "code": code,
        "site": {"title": "Harbour Arts", "tagline": "By the sea", "timezone": "Australia/Sydney", "locale": "en-AU"},
        "admin": {"email": "owner@example.com", "name": "Owner", "password": "a long enough passphrase"},
        "theme": "ledger",
        "ai": {"provider": "none"},
        "key_backup": key_backup,
    })
}

#[tokio::test]
async fn a_fresh_install_completes_only_after_the_key_backup() {
    let app = setup("wizard_fresh").await;
    // `cms serve` does this at startup; no request creates the code.
    cms_core::wizard::prepare(&app.state).await.unwrap();
    let res = app.get("/api/v1/install").await;
    assert_eq!(res.status, StatusCode::OK);
    let info = res.json();
    assert_eq!(info["status"], "fresh");
    assert_eq!(info["site"]["url"], "http://test.local");
    assert!(
        info["themes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == "ledger")
    );
    let code = code(&app);
    assert_eq!(code.len(), 14, "{code}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = app.state.config.data_root().secrets().join("install.token");
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // The key step needs the setup code.
    let res = app
        .call(
            Method::POST,
            "/api/v1/install/key",
            None,
            Some(json!({"code": "WRONG-CODE-0000"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let key = app
        .call(
            Method::POST,
            "/api/v1/install/key",
            None,
            Some(json!({"code": code.to_lowercase()})),
        )
        .await;
    assert_eq!(key.status, StatusCode::OK, "{}", key.text());
    let key = key.json();
    assert!(key["key"].as_str().unwrap().starts_with("wrk1-"));
    let fingerprint = key["fingerprint"].as_str().unwrap().to_string();

    // It can't finish without the key backup, or with the wrong one.
    for backup in [
        Value::Null,
        json!({"acknowledged": false, "fingerprint": fingerprint}),
        json!({"acknowledged": true, "fingerprint": "0000-0000-0000-0000"}),
    ] {
        let res = app
            .call(
                Method::POST,
                "/api/v1/install",
                None,
                Some(answers(&code, backup.clone())),
            )
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{backup}");
        assert_eq!(res.json()["error"]["code"], "key_backup_required");
    }
    let ok_backup = json!({"acknowledged": true, "fingerprint": fingerprint});
    // Bad answers are refused before anything is written.
    let mut weak = answers(&code, ok_backup.clone());
    weak["admin"]["password"] = json!("short");
    let res = app
        .call(Method::POST, "/api/v1/install", None, Some(weak))
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.json()["error"]["fields"]["password"].is_string());
    let res = app
        .call(
            Method::POST,
            "/api/v1/install",
            None,
            Some(answers("AAAA-BBBB-CCCC", ok_backup.clone())),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(app.get("/api/v1/install").await.json()["status"], "fresh");

    let res = app
        .call(
            Method::POST,
            "/api/v1/install",
            None,
            Some(answers(&code, ok_backup.clone())),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let done = res.json();
    assert_eq!(done["user"]["role"], "admin");
    // No release loader in this test process: the theme switch is reported, not fatal.
    assert!(done["warning"].as_str().unwrap().contains("ledger"));
    // The new admin is signed in.
    let cookie = res.headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let me = app
        .send(
            axum::http::Request::builder()
                .uri("/api/v1/auth/me")
                .header(header::COOKIE, &cookie)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(me.json()["user"]["email"], "owner@example.com");
    // Settings applied; the setup code is gone; the wizard won't run again.
    assert!(app.get("/feed").await.text().contains("Harbour Arts"));
    assert!(
        !app.state
            .config
            .data_root()
            .secrets()
            .join("install.token")
            .exists()
    );
    let info = app.get("/api/v1/install").await.json();
    assert_eq!(info["status"], "installed");
    let again = app
        .call(
            Method::POST,
            "/api/v1/install",
            None,
            Some(answers(&code, ok_backup)),
        )
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    assert_eq!(again.json()["error"]["code"], "already_installed");
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(users, 1);
}

#[tokio::test]
async fn the_wizard_refuses_populated_data() {
    let app = setup("wizard_populated").await;
    app.user("someone@example.com", Role::Editor).await;
    let info = app.get("/api/v1/install").await.json();
    assert_eq!(info["status"], "populated");
    let message = info["message"].as_str().unwrap();
    assert!(message.contains("1 account(s)"), "{message}");
    assert!(message.contains("never writes over existing data"));
    assert!(info.get("themes").is_none(), "nothing else is offered");
    // No setup code is made for a populated site, and every step refuses.
    assert!(
        !app.state
            .config
            .data_root()
            .secrets()
            .join("install.token")
            .exists()
    );
    let res = app
        .call(
            Method::POST,
            "/api/v1/install/key",
            None,
            Some(json!({"code": "X"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.json()["error"]["code"], "existing_data");
    let res = app
        .call(
            Method::POST,
            "/api/v1/install",
            None,
            Some(answers(
                "X",
                json!({"acknowledged": true, "fingerprint": "x"}),
            )),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE role = 'admin'")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(users, 0, "no admin was created");
}

fn token_path(app: &TestApp) -> std::path::PathBuf {
    app.state.config.data_root().secrets().join("install.token")
}

async fn key_with(app: &TestApp, code: &str) -> common::Res {
    app.call(
        Method::POST,
        "/api/v1/install/key",
        None,
        Some(json!({ "code": code })),
    )
    .await
}

#[tokio::test]
async fn the_setup_code_check_fails_closed() {
    let app = setup("wizard_failclosed").await;
    // No code file (prepare never ran): nothing is accepted, and a request
    // doesn't create one.
    for code in ["", "   ", "AAAA-BBBB-CCCC"] {
        let res = key_with(&app, code).await;
        assert!(!res.status.is_success(), "{code:?}: {}", res.text());
    }
    assert_eq!(app.get("/api/v1/install").await.json()["status"], "fresh");
    assert!(!token_path(&app).exists(), "requests never create the code");

    // An empty or truncated file (a crash, a racing reader in the old code):
    // empty and partial answers are refused, never compared against "".
    std::fs::create_dir_all(token_path(&app).parent().unwrap()).unwrap();
    for contents in ["", "\n", "ABCD-EF"] {
        std::fs::write(token_path(&app), contents).unwrap();
        for code in ["", " ", "\t", contents.trim(), "ABCD-EFGH-JKMN"] {
            let res = key_with(&app, code).await;
            assert!(
                !res.status.is_success(),
                "file {contents:?}, code {code:?}: {}",
                res.text()
            );
            let done = app
                .call(
                    Method::POST,
                    "/api/v1/install",
                    None,
                    Some(answers(
                        code,
                        json!({"acknowledged": true, "fingerprint": "x"}),
                    )),
                )
                .await;
            assert!(!done.status.is_success(), "{}", done.text());
        }
        // Startup refuses to trust a malformed file, rather than repairing it silently.
        assert!(cms_core::wizard::prepare(&app.state).await.is_err());
    }
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(users, 0);

    // With a good file, only the exact code works.
    std::fs::remove_file(token_path(&app)).unwrap();
    cms_core::wizard::prepare(&app.state).await.unwrap();
    let real = code(&app);
    assert!(cms_core::wizard::valid_code_format(&real));
    assert!(!key_with(&app, "").await.status.is_success());
    assert!(!key_with(&app, &real[..13]).await.status.is_success());
    assert_eq!(key_with(&app, &real).await.status, StatusCode::OK);
}

#[test]
fn concurrent_first_writers_agree_on_one_complete_code() {
    for round in 0..20 {
        let dir = std::env::temp_dir().join(format!("wordrust-test/wizard-race-{round}"));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("secrets/install.token");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(16));
        let handles: Vec<_> = (0..16)
            .map(|_| {
                let (path, barrier) = (path.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    cms_core::wizard::ensure_code_file(&path).unwrap()
                })
            })
            .collect();
        let codes: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(
            cms_core::wizard::valid_code_format(&codes[0]),
            "{}",
            codes[0]
        );
        assert!(codes.iter().all(|c| *c == codes[0]), "{codes:?}");
        // No temporary files are left behind.
        let left: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
