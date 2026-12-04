//! The goldens gate (E16c-11, E16c-13): a converted plugin's goldens,
//! recorded from WordPress by the oracle, are replayed against the change
//! request's site with the module. The reference conversions of Press Titles
//! (a title filter) and Table of Contents Plus (a content filter) score 100%;
//! a broken one fails the step, naming the golden and what differs.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use builder::checks::{StepReport, StepStatus};
use builder::service::Builder;
use builder::worktree::SiteRepo;
use cms_core::auth::{AuthUser, Role};

struct Setup {
    b: Builder,
    state: cms_core::AppState,
    owner: uuid::Uuid,
    site: PathBuf,
    _tmp: tempfile::TempDir,
}

async fn setup(name: &str) -> Setup {
    let pool = common::main_pool(name).await;
    let tmp = tempfile::tempdir().unwrap();
    let site = common::site_with_events(tmp.path());
    let b = Builder {
        pool: pool.clone(),
        site: site.clone(),
        releases: tmp.path().join("releases"),
        core_schemas: common::repo_root().join("schemas"),
        preview_database_url: common::database_url(),
        backend: Arc::new(common::local_backend()),
        checks: common::checks_config(&site),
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
    .unwrap()
    .id;
    Setup {
        b,
        state,
        owner,
        site,
        _tmp: tmp,
    }
}

/// The reference module `name` in the change request's worktree, with
/// `from` replaced by `to` in its code.
fn add_module(worktree: &Path, name: &str, from: &str, to: &str) {
    let dir = worktree.join("modules").join(name);
    common::copy_tree(
        &common::repo_root().join("examples/modules").join(name),
        &dir,
    );
    let sdk = common::repo_root()
        .join("crates/cms-sdk")
        .display()
        .to_string();
    let manifest = dir.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("\"../../../crates/cms-sdk\"", &format!("\"{sdk}\""));
    std::fs::write(&manifest, text).unwrap();
    let lib = dir.join("src/lib.rs");
    let text = std::fs::read_to_string(&lib).unwrap().replace(from, to);
    std::fs::write(&lib, text).unwrap();
}

/// Opens a change request adding module `name` (edited), runs the checks
/// and returns its goldens step.
async fn goldens_step(s: &Setup, request: &str, name: &str, from: &str, to: &str) -> StepReport {
    let user = AuthUser {
        id: s.owner,
        email: "owner@example.invalid".into(),
        display_name: "Owner".into(),
        role: Role::Admin,
        csrf_token: String::new(),
        session_id: String::new(),
        stepped_up_at: None,
    };
    let cr = cms_core::agent::create_from_chat(&s.state, &user, request)
        .await
        .unwrap()
        .id;
    s.b.open(&cr).await.unwrap();
    let worktree = SiteRepo::open(&s.site).unwrap().worktree(&cr).unwrap().path;
    add_module(&worktree, name, from, to);
    let report = s.b.run_checks(&cr).await.unwrap();
    // The events module has no goldens: one step, for this module.
    let steps: Vec<&StepReport> = report
        .steps
        .iter()
        .filter(|s| s.name == "goldens")
        .collect();
    assert_eq!(
        steps.len(),
        1,
        "{:#?}",
        report
            .steps
            .iter()
            .map(|s| (&s.name, &s.status, &s.summary))
            .collect::<Vec<_>>()
    );
    steps[0].clone()
}

#[tokio::test]
async fn the_reference_conversion_passes_and_a_broken_one_is_caught() {
    let s = setup("goldens_gate").await;
    let good = goldens_step(
        &s,
        "Convert Press Titles",
        "press-titles",
        " (Press)",
        " (Press)",
    )
    .await;
    assert_eq!(good.module.as_deref(), Some("press_titles"));
    assert_eq!(
        good.status,
        StepStatus::Passed,
        "{}\n{}",
        good.summary,
        good.log
    );
    assert_eq!(good.summary, "2 of 2 goldens pass (100.0%).");

    let broken = goldens_step(
        &s,
        "Convert Press Titles, badly",
        "press-titles",
        " (Press)",
        " (News)",
    )
    .await;
    assert_eq!(broken.status, StepStatus::Failed, "{}", broken.summary);
    assert_eq!(broken.summary, "0 of 2 goldens pass (0.0%).");
    assert_eq!(broken.diagnostics.len(), 2);
    assert!(
        broken
            .diagnostics
            .iter()
            .any(|d| d.message.contains("Opening night (News)")),
        "{:?}",
        broken.diagnostics
    );
}

/// E16c-13: a content filter converts Table of Contents Plus, held to the
/// real plugin's oracle goldens.
#[tokio::test]
async fn the_table_of_contents_conversion_passes_its_plugins_goldens() {
    let s = setup("goldens_gate_toc").await;
    let good = goldens_step(&s, "Convert Table of Contents Plus", "toc-plus", "", "").await;
    assert_eq!(good.module.as_deref(), Some("toc_plus"));
    assert_eq!(
        good.status,
        StepStatus::Passed,
        "{}\n{}",
        good.summary,
        good.log
    );
    assert_eq!(good.summary, "4 of 4 goldens pass (100.0%).");
    // Without anchors on the headings, the table's links lead nowhere.
    let broken = goldens_step(
        &s,
        "Convert it without anchors",
        "toc-plus",
        "nodes[i][\"attrs\"][\"id\"] = json!(id);",
        "",
    )
    .await;
    assert_eq!(broken.status, StepStatus::Failed, "{}", broken.summary);
    assert_eq!(broken.summary, "2 of 4 goldens pass (50.0%).");
}
