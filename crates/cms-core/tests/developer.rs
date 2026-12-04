//! Developer → Health, Logs, Jobs (E07-10): a dead-lettered job is retried
//! from the API; logs carry module attribution; secrets are redacted.
mod common;

use axum::http::{Method, StatusCode};
use cms_core::auth::Role;
use cms_core::jobs::{self, NewJob};
use common::setup;
use serde_json::Value;

#[tokio::test]
async fn health_reports_db_jobs_release_and_disk() {
    let app = setup("dev_health").await;
    let admin = app.admin().await;
    app.user("ed@example.com", Role::Editor).await;
    let ed = app.login("ed@example.com").await;
    for path in [
        "/api/v1/developer/health",
        "/api/v1/developer/logs",
        "/api/v1/developer/jobs",
    ] {
        let res = app.call(Method::GET, path, Some(&ed), None).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }
    let h = app
        .call(Method::GET, "/api/v1/developer/health", Some(&admin), None)
        .await
        .json();
    assert_eq!(h["database"]["ok"], true);
    assert!(h["database"]["round_trip_ms"].as_f64().unwrap() >= 0.0);
    assert_eq!(h["jobs"]["dead"], 0);
    assert!(h["release"]["active"].is_null());
    #[cfg(unix)]
    assert!(h["disk"]["free_bytes"].as_u64().unwrap() > 0);
    assert!(h["warnings"].is_array());
}

#[tokio::test]
async fn a_dead_job_is_retried_and_its_error_redacted() {
    let app = setup("dev_jobs").await;
    let admin = app.admin().await;
    let mut job = NewJob::new("events.send-reminder", b"{}".to_vec());
    job.module = Some("events".into());
    let id = jobs::enqueue(&app.state.pool, job).await.unwrap().unwrap();
    let ok = jobs::enqueue(&app.state.pool, NewJob::new("core.other", vec![]))
        .await
        .unwrap()
        .unwrap();
    sqlx::query(
        "UPDATE jobs SET status = 'dead', attempts = 5, finished_at = now(),
                last_error = 'smtp refused: password=hunter2 Bearer abcdefghijklmnop' WHERE id = $1",
    )
    .bind(id)
    .execute(&app.state.pool)
    .await
    .unwrap();

    let list = app
        .call(
            Method::GET,
            "/api/v1/developer/jobs?status=dead",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(!list.text().contains("hunter2") && !list.text().contains("abcdefghijklmnop"));
    let list = list.json();
    assert_eq!(list["counts"]["dead"], 1);
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["module"], "events");
    assert!(
        items[0]["last_error"]
            .as_str()
            .unwrap()
            .contains("password=[redacted]")
    );
    assert!(
        items[0].get("payload").is_none(),
        "payloads are never shown"
    );
    // Module filter: `core` means no module.
    let core = app
        .call(
            Method::GET,
            "/api/v1/developer/jobs?module=core",
            Some(&admin),
            None,
        )
        .await
        .json();
    let ids: Vec<&str> = core["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [ok.to_string()]);

    let health = app
        .call(Method::GET, "/api/v1/developer/health", Some(&admin), None)
        .await
        .json();
    assert_eq!(health["jobs"]["dead"], 1);
    assert_eq!(health["ok"], false);

    // Retry: back in the queue with fresh attempts; only dead jobs qualify.
    let retry = |id: String| {
        let (app, admin) = (&app, &admin);
        async move {
            app.call(
                Method::POST,
                &format!("/api/v1/developer/jobs/{id}/retry"),
                Some(admin),
                None,
            )
            .await
        }
    };
    let res = retry(id.to_string()).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let (status, attempts): (String, i32) =
        sqlx::query_as("SELECT status, attempts FROM jobs WHERE id = $1")
            .bind(id)
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!((status.as_str(), attempts), ("queued", 0));
    assert_eq!(retry(id.to_string()).await.status, StatusCode::CONFLICT);
    assert_eq!(
        retry(uuid::Uuid::now_v7().to_string()).await.status,
        StatusCode::NOT_FOUND
    );
    let audit: Vec<Value> =
        sqlx::query_scalar("SELECT details FROM audit_log WHERE action = 'job.retried'")
            .fetch_all(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(audit.len(), 1);
    // A worker picks it up again.
    let claimed = jobs::JobQueue::claim(
        &jobs::PgJobQueue {
            pool: app.state.pool.clone(),
        },
        "w1",
        std::time::Duration::from_secs(30),
        10,
    )
    .await
    .unwrap();
    assert!(claimed.iter().any(|j| j.id == id));
}

#[tokio::test]
async fn logs_show_modules_and_hide_secrets() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    // The binary installs the layer globally; so does this test process.
    let _ = tracing_subscriber::registry()
        .with(cms_core::diagnostics::LogLayer)
        .try_init();
    let app = setup("dev_logs").await;
    let admin = app.admin().await;
    tracing::warn!(target: "module", module = "events", "reminder failed api_key=sk-abcdefghijklmnopqrstuv uniq-81c2");
    tracing::info!("core started uniq-81c3");

    let res = app
        .call(
            Method::GET,
            "/api/v1/developer/logs?q=uniq-81c",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(!res.text().contains("sk-abcdefghijklmnop"));
    let body = res.json();
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let event = items
        .iter()
        .find(|e| e["message"].as_str().unwrap().contains("81c2"))
        .unwrap();
    assert_eq!(event["module"], "events");
    assert_eq!(event["level"], "WARN");
    assert!(event["message"].as_str().unwrap().contains("[redacted]"));
    assert!(
        body["modules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == "events")
    );
    let only = app
        .call(
            Method::GET,
            "/api/v1/developer/logs?q=uniq-81c&module=events",
            Some(&admin),
            None,
        )
        .await
        .json();
    assert_eq!(only["items"].as_array().unwrap().len(), 1);
}

/// E12-13: warnings and errors are also written to `log_events`, redacted,
/// for the builder's diagnose tools; info lines and the database layer's own
/// warnings aren't.
#[tokio::test]
async fn warnings_are_persisted_redacted() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    let _ = tracing_subscriber::registry()
        .with(cms_core::diagnostics::LogLayer)
        .try_init();
    let app = setup("dev_logs_persist").await;
    cms_core::diagnostics::persist(app.state.pool.clone());
    tracing::warn!(target: "module", module = "events", "send failed token=abcdef123456 uniq-p91a");
    tracing::error!("core broke uniq-p91b");
    tracing::info!("just info uniq-p91c");
    tracing::warn!(target: "sqlx::query", "slow statement uniq-p91d");
    let mut rows: Vec<(String, String, Option<String>, String)> = Vec::new();
    for _ in 0..50 {
        rows = sqlx::query_as(
            "SELECT level, target, module, message FROM log_events WHERE message LIKE '%uniq-p91%' ORDER BY id",
        )
        .fetch_all(&app.state.pool)
        .await
        .unwrap();
        if rows.len() >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let messages: Vec<&str> = rows.iter().map(|r| r.3.as_str()).collect();
    assert_eq!(messages.len(), 2, "{rows:?}");
    assert!(messages[0].contains("token=[redacted]") && !messages[0].contains("abcdef123456"));
    assert_eq!(rows[0].2.as_deref(), Some("events"));
    assert_eq!(
        (rows[1].0.as_str(), rows[1].3.as_str()),
        ("ERROR", "core broke uniq-p91b")
    );
}

/// E07-12: Developer → Performance reads the harness report from the data
/// root and the gate's perf steps from the builder's checks.
#[tokio::test]
async fn perf_shows_the_harness_report_and_the_gates_budgets() {
    let app = setup("dev_perf").await;
    let admin = app.admin().await;
    let path = cms_core::diagnostics::perf_report_path(&app.state);
    let none = app
        .call(Method::GET, "/api/v1/developer/perf", Some(&admin), None)
        .await
        .json();
    assert!(none["harness"].is_null());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        serde_json::json!({
            "scenarios": {
                "uncached_article": { "label": "P2 Uncached article page", "rps": 2418.0, "p50_ms": 26.1, "p95_ms": 45.1, "p99_ms": 59.0, "error_rate": 0.0,
                                      "checks": [{ "pass": false }] }
            },
            "rss_mb_max": 151.0, "targets_pass": false
        })
        .to_string(),
    )
    .unwrap();
    sqlx::query(
        "INSERT INTO change_requests (id, title, status, source, branch) VALUES ('cr_perfpage', 'x', 'implementing', 'chat', 'cr/cr_perfpage')",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO builder_checks (id, change_request, sha, ok, report) VALUES ($1, 'cr_perfpage', 'abc', false, $2)")
        .bind(uuid::Uuid::now_v7())
        .bind(serde_json::json!({ "steps": [
            { "name": "fmt", "status": "passed", "summary": "Passed." },
            { "name": "perf", "status": "failed", "summary": "Failed: 3 pages are slower than main." }
        ]}))
        .execute(&app.state.pool)
        .await
        .unwrap();
    let p = app
        .call(Method::GET, "/api/v1/developer/perf", Some(&admin), None)
        .await
        .json();
    let s = &p["harness"]["scenarios"][0];
    assert_eq!(s["key"], "uncached_article");
    assert_eq!(s["p95_ms"], 45.1);
    assert_eq!(s["pass"], false);
    assert_eq!(p["gate"][0]["change_request"], "cr_perfpage");
    assert_eq!(p["gate"][0]["status"], "failed");
    assert_eq!(p["gate"].as_array().unwrap().len(), 1, "only perf steps");
}
