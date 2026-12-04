//! "Ask AI about this" (E16a-11): a change request asked from the visual
//! editor is scoped to the selected element's files. The checks gate passes
//! changes inside the scope, fails one outside it, and passes again once the
//! user widens the scope.

mod common;

use std::sync::Arc;

use builder::checks::StepStatus;
use builder::service::Builder;
use builder::worktree::SiteRepo;
use cms_core::auth::{AuthUser, Role};
use cms_core::config::Config;
use cms_core::{AppState, agent, users};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scoped_request_may_change_only_the_selection() {
    let pool = common::main_pool("scoped_ai").await;
    let tmp = tempfile::tempdir().unwrap();
    let site_path = common::site(tmp.path());
    let root = common::repo_root();
    let config = Config {
        data_dir: tmp.path().to_path_buf(),
        base_url: "http://test.local".into(),
        schemas_dir: root.join("schemas"),
        themes_dir: root.join("themes"),
        admin_dir: root.join("target/no-admin-in-tests"),
        ..Config::default()
    };
    let types = cms_core::types::TypeRegistry::load(&root.join("schemas")).unwrap();
    let renderer =
        Arc::new(cms_theme::ThemeRenderer::load(&site_path.join("themes/default")).unwrap());
    let state = AppState::with_renderer(config, pool.clone(), types, renderer);
    let id = users::create(
        &pool,
        users::NewUser {
            email: "admin@example.com",
            display_name: "Admin",
            role: Role::Admin,
            password: Some("correct horse battery staple"),
        },
    )
    .await
    .unwrap()
    .id;
    let admin = AuthUser {
        id,
        email: "admin@example.com".into(),
        display_name: "Admin".into(),
        role: Role::Admin,
        csrf_token: String::new(),
        session_id: String::new(),
        stepped_up_at: None,
    };

    // The footer is a part: its scope holds every template that has it.
    let cr = agent::create_scoped(
        &state,
        &admin,
        "Make the footer links stack on mobile.",
        "home",
        "part/footer",
    )
    .await
    .unwrap();
    let scope = cr.scope.clone().unwrap();
    assert_eq!(scope["section"], "site-footer");
    assert_eq!(scope["label"], "Site footer");
    let files: Vec<&str> = scope["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for f in [
        "themes/default/sections/site-footer.jinja",
        "themes/default/blocks/footer-link.jinja",
        "themes/default/templates/home.json",
        "themes/default/templates/404.json",
        "themes/default/overrides.json",
        "themes/default/assets/theme.css",
    ] {
        assert!(files.contains(&f), "{f} not in {files:?}");
    }
    assert!(!files.contains(&"themes/default/sections/hero.jinja"));
    let request = cr.request.as_deref().unwrap();
    assert!(request.starts_with("Make the footer links stack on mobile."));
    assert!(
        request.contains("Scope (asked from the visual editor): the Site footer (`part/footer`)")
    );
    assert!(cr.title.starts_with("Site footer: Make the footer links"));

    // An element that isn't in the template, or a page's own section: no scope.
    for bad in ["home/nope", "page:019a/intro"] {
        let err = agent::create_scoped(&state, &admin, "x", "home", bad)
            .await
            .unwrap_err();
        assert_eq!(
            err.status,
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}"
        );
    }

    let b = Builder {
        pool: pool.clone(),
        site: site_path.clone(),
        releases: tmp.path().join("releases"),
        core_schemas: root.join("schemas"),
        preview_database_url: common::database_url(),
        backend: Arc::new(common::local_backend()),
        checks: common::checks_config(&site_path),
        masked_preview: None,
    };
    b.open(&cr.id).await.unwrap();
    let site = SiteRepo::open(&site_path).unwrap();
    let wt = site.worktree(&cr.id).unwrap();
    let css = std::fs::read_to_string(site_path.join("themes/default/assets/theme.css")).unwrap();
    wt.write(
        "themes/default/assets/theme.css",
        &format!("{css}\n@media (max-width: 40rem) {{ .footer-links {{ display: block; }} }}\n"),
    )
    .unwrap();
    let scope_step = |report: &builder::checks::ChecksReport| {
        report.steps.iter().find(|s| s.name == "scope").cloned()
    };
    let report = b.run_checks(&cr.id).await.unwrap();
    let step = scope_step(&report).unwrap();
    assert_eq!(step.status, StepStatus::Passed, "{step:#?}");
    assert!(
        report.ok,
        "{:#?}",
        report.failed_steps().collect::<Vec<_>>()
    );

    // A file outside the selection fails the gate.
    wt.write("docs/notes.md", "Unrelated.\n").unwrap();
    let report = b.run_checks(&cr.id).await.unwrap();
    let step = scope_step(&report).unwrap();
    assert_eq!(step.status, StepStatus::Failed);
    assert!(!report.ok);
    assert_eq!(step.diagnostics[0].file.as_deref(), Some("docs/notes.md"));

    // Widened, the same tree passes.
    let widened = agent::widen_scope(&state, &admin, &cr.id).await.unwrap();
    assert!(widened.scope.is_none());
    let report = b.run_checks(&cr.id).await.unwrap();
    assert!(scope_step(&report).is_none());
    assert!(
        report.ok,
        "{:#?}",
        report.failed_steps().collect::<Vec<_>>()
    );
}
