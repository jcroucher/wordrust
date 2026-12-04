//! E02-10 with real hashes: the M5 fixture's users, hashed by WordPress 7.1.3
//! in every format it accepts ($wp$2y$, phpass $P$, bcrypt $2y$, MD5), log in
//! with their WordPress passwords and are rehashed to argon2id; wrong
//! passwords fail and change nothing.
mod common;

use axum::http::{Method, StatusCode};
use common::setup;
use regex::Regex;
use serde_json::{Value, json};

const SITE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/wp-site");

/// (login, hash) from the dump's `wpfx_users` INSERT.
fn dump_hashes() -> Vec<(String, String)> {
    let sql = std::fs::read_to_string(format!("{SITE}/site.sql")).unwrap();
    let line = sql
        .lines()
        .find(|l| l.starts_with("INSERT INTO `wpfx_users` VALUES"))
        .unwrap();
    Regex::new(r"\((\d+),'([^']*)','([^']*)'")
        .unwrap()
        .captures_iter(line)
        .map(|c| (c[2].to_string(), c[3].to_string()))
        .collect()
}

fn users() -> Vec<Value> {
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string(format!("{SITE}/users.json")).unwrap())
            .unwrap();
    assert_eq!(v["wordpress_version"], "7.1.3");
    v["users"].as_array().unwrap().clone()
}

#[test]
fn every_wordpress_format_verifies() {
    let hashes = dump_hashes();
    let mut formats = std::collections::BTreeSet::new();
    for u in users() {
        let login = u["login"].as_str().unwrap();
        let hash = &hashes.iter().find(|(l, _)| l == login).unwrap().1;
        let pw = u["password"].as_str().unwrap();
        assert!(cms_wp::verify_wp_password(pw, hash), "{login}: {hash}");
        assert!(
            !cms_wp::verify_wp_password(&format!("{pw}x"), hash),
            "{login}: wrong password"
        );
        formats.insert(u["hash_format"].as_str().unwrap().to_string());
    }
    assert_eq!(
        formats.into_iter().collect::<Vec<_>>(),
        ["bcrypt", "md5", "phpass", "wp"]
    );
}

#[tokio::test]
async fn imported_users_log_in_and_are_rehashed() {
    let app = setup("wp_passwords_login").await;
    let hashes = dump_hashes();
    for u in users() {
        let login = u["login"].as_str().unwrap();
        let email = u["email"].as_str().unwrap();
        let wp_hash = hashes.iter().find(|(l, _)| l == login).unwrap().1.clone();
        let id = uuid::Uuid::now_v7();
        sqlx::query("INSERT INTO users (id, email, display_name, role, password_hash, status) VALUES ($1, $2, $3, 'author', $4, 'active')")
            .bind(id)
            .bind(email)
            .bind(login)
            .bind(&wp_hash)
            .execute(&app.state.pool)
            .await
            .unwrap();
        let stored = || async {
            sqlx::query_scalar::<_, String>("SELECT password_hash FROM users WHERE id = $1")
                .bind(id)
                .fetch_one(&app.state.pool)
                .await
                .unwrap()
        };

        // A wrong password fails and leaves the WordPress hash alone.
        let res = app
            .call(
                Method::POST,
                "/api/v1/auth/login",
                None,
                Some(json!({"email": email, "password": "not it"})),
            )
            .await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{login}");
        assert_eq!(stored().await, wp_hash);

        // The WordPress password works, and the hash is argon2id afterwards.
        let pw = u["password"].as_str().unwrap();
        let res = app
            .call(
                Method::POST,
                "/api/v1/auth/login",
                None,
                Some(json!({"email": email, "password": pw})),
            )
            .await;
        assert_eq!(
            res.status,
            StatusCode::OK,
            "{login} ({}): {}",
            u["hash_format"],
            res.text()
        );
        let now = stored().await;
        assert!(now.starts_with("$argon2id$"), "{login}: {now}");
        assert!(cms_core::auth::password::verify(pw, &now));

        // And again, now on argon2id.
        let res = app
            .call(
                Method::POST,
                "/api/v1/auth/login",
                None,
                Some(json!({"email": email, "password": pw})),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{login} second login");
        let audits: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_log WHERE actor = $1 AND action = 'auth.password_rehashed'",
        )
        .bind(id)
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
        assert_eq!(audits, 1, "{login}: rehashed once");
    }
}

#[tokio::test]
async fn step_up_also_rehashes() {
    let app = setup("wp_passwords_step_up").await;
    let s = app.admin().await;
    // The admin's hash swapped for WordPress's legacy MD5 of the same password.
    sqlx::query("UPDATE users SET password_hash = '88e4ddd2402d92d50e1879d6ecd9ffd4' WHERE email = 'admin@example.com'")
        .execute(&app.state.pool)
        .await
        .unwrap();
    app.step_up(&s).await;
    let now: String =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE email = 'admin@example.com'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert!(now.starts_with("$argon2id$"), "{now}");
}

/// E14-10: importing the fixture with its database dump brings the accounts
/// over with their WordPress hashes and mapped roles; they log in with their
/// WordPress passwords and are rehashed. Contributors and subscribers aren't
/// imported by default (our authors can publish; WordPress contributors can't).
#[tokio::test]
async fn importing_the_dump_brings_accounts_that_log_in() {
    let app = setup("wp_passwords_import").await;
    app.user("owner@example.com", cms_core::auth::Role::Admin)
        .await;
    let site = std::path::Path::new(SITE);
    let (_, report) = cms_core::import::run_local_with(
        &app.state,
        Some("owner@example.com"),
        &site.join("site.xml"),
        Some(&site.join("uploads")),
        Some(&site.join("site.sql")),
        cms_core::import::Options::default(),
    )
    .await
    .expect("import");
    assert_eq!(
        report.counts.get("users_skipped"),
        Some(&3),
        "{:?}",
        report.counts
    );
    assert_eq!(report.counts.get("users_with_password"), Some(&3));

    let roles: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT email, role, password_hash IS NOT NULL FROM users WHERE email LIKE '%@example.test' ORDER BY email",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap();
    assert_eq!(
        roles,
        [
            ("admin@example.test".into(), "admin".into(), true),
            // Bree wrote a post, so the WXR author exists, without a password.
            ("bree@example.test".into(), "author".into(), false),
            ("eddie@example.test".into(), "editor".into(), true),
            ("phil@example.test".into(), "author".into(), true),
        ]
    );
    let skipped: Vec<&str> = report
        .skipped
        .iter()
        .map(|s| s.reason.as_str())
        .filter(|r| r.starts_with("The account"))
        .collect();
    assert!(
        skipped
            .iter()
            .any(|r| r.contains("mona") && r.contains("subscriber")),
        "{skipped:?}"
    );
    assert!(
        skipped
            .iter()
            .any(|r| r.contains("bree") && r.contains("contributor"))
    );

    for u in users()
        .iter()
        .filter(|u| ["admin", "eddie", "phil"].contains(&u["login"].as_str().unwrap()))
    {
        let email = u["email"].as_str().unwrap();
        let res = app
            .call(
                Method::POST,
                "/api/v1/auth/login",
                None,
                Some(json!({"email": email, "password": u["password"]})),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{email}: {}", res.text());
        let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE email = $1")
            .bind(email)
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
        assert!(hash.starts_with("$argon2id$"), "{email}");
    }
    // The posts kept their authors.
    let phil_posts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM obj_core_article a JOIN users u ON u.id = a.author_id WHERE u.email = 'phil@example.test'",
    )
    .fetch_one(&app.state.pool)
    .await
    .unwrap();
    assert!(phil_posts >= 60, "{phil_posts}");
}

/// An account that already exists here never gets a password from the dump,
/// unless an earlier import of the same site created it (a WXR author made
/// without one): whoever made the dump mustn't choose a password for an
/// invited or deactivated account of this site.
#[tokio::test]
async fn existing_accounts_keep_their_own_sign_in() {
    let app = setup("wp_passwords_existing").await;
    app.user("owner@example.com", cms_core::auth::Role::Admin)
        .await;
    // An invited editor of this site, no password yet, with phil's address.
    sqlx::query("INSERT INTO users (id, email, display_name, role, password_hash, status) VALUES ($1, 'phil@example.test', 'Invited', 'editor', NULL, 'active')")
        .bind(uuid::Uuid::now_v7())
        .execute(&app.state.pool)
        .await
        .unwrap();
    let site = std::path::Path::new(SITE);
    // First the export alone: its authors (admin, bree, eddie) are created without passwords.
    cms_core::import::run_local(
        &app.state,
        Some("owner@example.com"),
        &site.join("site.xml"),
        None,
        cms_core::import::Options::default(),
    )
    .await
    .expect("wxr import");
    let (_, report) = cms_core::import::run_local_with(
        &app.state,
        Some("owner@example.com"),
        &site.join("site.xml"),
        None,
        Some(&site.join("site.sql")),
        cms_core::import::Options::default(),
    )
    .await
    .expect("import with the dump");
    let hash = |email: &'static str| {
        let pool = app.state.pool.clone();
        async move {
            sqlx::query_scalar::<_, Option<String>>(
                "SELECT password_hash FROM users WHERE email = $1",
            )
            .bind(email)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(
        hash("phil@example.test").await,
        None,
        "the invited account keeps no password"
    );
    assert!(report.skipped.iter().any(|s| {
        s.reason
            .contains("phil@example.test already had an account")
    }));
    // The authors the first import created get their WordPress hashes.
    assert!(
        hash("eddie@example.test")
            .await
            .unwrap()
            .starts_with("$wp$2y$")
    );
    assert!(
        hash("admin@example.test")
            .await
            .unwrap()
            .starts_with("$wp$2y$")
    );
    let role: String =
        sqlx::query_scalar("SELECT role FROM users WHERE email = 'phil@example.test'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(role, "editor", "and its role");
}
