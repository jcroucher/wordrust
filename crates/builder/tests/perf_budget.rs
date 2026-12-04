//! The perf budget (E11-11, DoD 2.5): a change request whose pages are more
//! than 15% slower (p95) than `main`'s fails the gate and so can't be
//! approved; only an admin with a fresh step-up can accept that, for that
//! commit, and it's audited.

mod common;

use std::sync::Arc;

use builder::checks::{PerfBudget, StepStatus};
use builder::service::Builder;
use builder::worktree::SiteRepo;
use cms_core::auth::{AuthUser, Role};

fn admin(id: uuid::Uuid, stepped_up: bool) -> AuthUser {
    AuthUser {
        id,
        email: "owner@example.invalid".into(),
        display_name: "Owner".into(),
        role: Role::Admin,
        csrf_token: String::new(),
        session_id: String::new(),
        stepped_up_at: stepped_up.then(chrono::Utc::now),
    }
}

#[tokio::test]
async fn a_slower_change_request_is_blocked_until_an_admin_accepts_it() {
    let pool = common::main_pool("perf_budget").await;
    let tmp = tempfile::tempdir().unwrap();
    let site_path = common::site_with_events(tmp.path());
    let mut checks = common::checks_config(&site_path);
    // Looser than the product's 15% / 2 ms: the slow change below is 10–20×
    // slower, and a shared 2-vCPU CI runner moved a page by 16% (3.6 ms) on
    // the harmless one. The default thresholds are unit-tested in checks.
    checks.perf = Some(PerfBudget {
        requests: 60,
        threshold: 0.5,
        min_delta_ms: 5.0,
        ..PerfBudget::new(&site_path, &common::repo_root().join("themes"))
    });
    let b = Builder {
        pool: pool.clone(),
        site: site_path.clone(),
        releases: tmp.path().join("releases"),
        core_schemas: common::repo_root().join("schemas"),
        preview_database_url: common::database_url(),
        backend: Arc::new(common::local_backend()),
        checks,
        masked_preview: None,
    };
    let types = cms_core::types::TypeRegistry::load(&common::repo_root().join("schemas")).unwrap();
    let state = cms_core::AppState::new(
        cms_core::Config {
            data_dir: tmp.path().join("data"),
            ..cms_core::Config::default()
        },
        pool.clone(),
        types,
    );
    let owner = cms_core::users::create(
        &pool,
        cms_core::users::NewUser {
            email: "owner@example.invalid",
            display_name: "Owner",
            role: Role::Admin,
            password: None,
        },
    )
    .await
    .unwrap();
    let site = SiteRepo::open(&site_path).unwrap();

    // As fast as main, but every page gains an image without alt text.
    let fine = cms_core::agent::create_from_chat(&state, &admin(owner.id, false), "Add a logo")
        .await
        .unwrap()
        .id;
    b.open(&fine).await.unwrap();
    let wt = site.worktree(&fine).unwrap();
    common::copy_tree(
        &common::repo_root().join("themes/default"),
        &wt.path.join("themes/default"),
    );
    let layout = wt.path.join("themes/default/layouts/default.jinja");
    let text = std::fs::read_to_string(&layout).unwrap();
    std::fs::write(
        &layout,
        text.replacen("</body>", "<img src=\"/logo.png\"></body>", 1),
    )
    .unwrap();
    let report = b.run_checks(&fine).await.unwrap();
    let perf = report.steps.iter().find(|s| s.name == "perf").unwrap();
    assert_eq!(
        perf.status,
        StepStatus::Passed,
        "{}\n{}",
        perf.summary,
        perf.log
    );
    let a11y = report.steps.iter().find(|s| s.name == "a11y").unwrap();
    assert_eq!(a11y.status, StepStatus::Failed, "{}", a11y.summary);
    assert!(
        a11y.diagnostics
            .iter()
            .all(|d| d.code.as_deref() == Some("image-alt")
                && d.message.contains("1 more than on main")),
        "{:?}",
        a11y.diagnostics
    );

    // A theme of its own whose layout loops on every page: slower than main.
    let slow = cms_core::agent::create_from_chat(
        &state,
        &admin(owner.id, false),
        "Print a long list on every page",
    )
    .await
    .unwrap()
    .id;
    b.open(&slow).await.unwrap();
    let wt = site.worktree(&slow).unwrap();
    common::copy_tree(
        &common::repo_root().join("themes/default"),
        &wt.path.join("themes/default"),
    );
    let layout = wt.path.join("themes/default/layouts/default.jinja");
    let text = std::fs::read_to_string(&layout).unwrap();
    std::fs::write(
        &layout,
        text.replacen(
            "</body>",
            "{% for i in range(40) %}<!-- {{ range(5000) | join(\",\") | length }} -->{% endfor %}</body>",
            1,
        ),
    )
    .unwrap();
    let report = b.run_checks(&slow).await.unwrap();
    assert!(!report.ok);
    let perf = report.steps.iter().find(|s| s.name == "perf").unwrap();
    assert_eq!(
        perf.status,
        StepStatus::Failed,
        "{}\n{}",
        perf.summary,
        perf.log
    );
    // Every page renders the layout, so every page is slower.
    let routes = perf
        .log
        .lines()
        .filter(|l| l.starts_with('/') && l.contains(" → "))
        .count();
    assert!(routes >= 10, "{}", perf.log);
    assert!(
        perf.diagnostics.len() == routes
            && perf
                .diagnostics
                .iter()
                .all(|d| d.message.contains("on main (+")),
        "{:?}\n{}",
        perf.diagnostics,
        perf.log
    );
    let others: Vec<&str> = report
        .failed_steps()
        .map(|s| s.name.as_str())
        .filter(|n| *n != "perf")
        .collect();
    assert!(others.is_empty(), "{others:?}");
    let a11y = report.steps.iter().find(|s| s.name == "a11y").unwrap();
    assert_eq!(a11y.status, StepStatus::Passed, "{:?}", a11y.diagnostics);
    assert!(b.green_report(&slow, &report.sha).await.unwrap().is_none());

    // Accepting it needs a step-up, and a slowdown alone to accept.
    let e = cms_core::agent::accept_perf(&state, &admin(owner.id, false), &slow, "worth it")
        .await
        .unwrap_err();
    assert_eq!(e.code, "step_up_required");
    let e = cms_core::agent::accept_perf(&state, &admin(owner.id, true), &fine, "worth it")
        .await
        .unwrap_err();
    assert_eq!(e.code, "not_perf_only");
    cms_core::agent::accept_perf(
        &state,
        &admin(owner.id, true),
        &slow,
        "The counter is the point of the change.",
    )
    .await
    .unwrap();
    let audited: (Option<uuid::Uuid>, serde_json::Value) = sqlx::query_as(
        "SELECT actor, details FROM audit_log WHERE action = 'checks.perf_accepted' AND target = $1",
    )
    .bind(&slow)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audited.0, Some(owner.id));
    assert_eq!(audited.1["sha"], report.sha);
    assert!(!audited.1["regressions"].as_array().unwrap().is_empty());

    // Green for that commit only, with the acceptance on the report.
    let green = b.green_report(&slow, &report.sha).await.unwrap().unwrap();
    assert!(green.ok);
    assert_eq!(green.perf_accepted.unwrap().by, owner.id);
    // A new commit is timed again.
    wt.write("docs/more.md", "# More\n").unwrap();
    let again = b.run_checks(&slow).await.unwrap();
    assert_ne!(again.sha, report.sha);
    assert!(b.green_report(&slow, &again.sha).await.unwrap().is_none());
}
