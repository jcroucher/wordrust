//! The external-commit gate (E09c-04, DoD 2.2 `git/external-commit`): commits
//! the builder didn't make, pulled from the remote or committed to the site
//! repo directly, become change requests that run the full checks gate, show
//! their capability diff, and need a step-up approval before release.
//!
//! The first test runs real cargo builds of the example events module on the
//! local (unsandboxed) backend, like `flow.rs`.

mod common;

use std::time::Duration;

use builder::merge::parse_trailers;
use builder::worktree::SiteRepo;
use cms_core::auth::{AuthUser, Role};
use cms_core::releases::{approval, change_requests};
use cms_core::{agent, remote};
use common::remote_env::{
    Site, bare_remote, configure, developer_pushes, remote_file, remote_main, run_builder_jobs,
    run_builder_jobs_limit, setup, status_of,
};
use serde_json::json;

/// Waits until change request `cr` is in one of `states` (the deploy runs in
/// the background after an approval).
async fn wait_for(s: &Site, cr: &str, states: &[&str]) -> String {
    let started = tokio::time::Instant::now();
    loop {
        let status = status_of(s, cr).await;
        if states.contains(&status.as_str()) {
            return status;
        }
        let failure: Option<String> =
            sqlx::query_scalar("SELECT failure FROM change_requests WHERE id = $1")
                .bind(cr)
                .fetch_one(&s.state.pool)
                .await
                .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(300),
            "{cr} is {status} ({failure:?}), not {states:?}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn latest_pull_change_request(s: &Site) -> String {
    remote::status(&s.state).await.unwrap()["runs"][0]["change_request"]
        .as_str()
        .expect("the pull opened a change request")
        .to_string()
}

fn ok_names(jobs: &[(String, Result<(), String>)]) -> Vec<&str> {
    for (name, r) in jobs {
        assert!(r.is_ok(), "{name}: {r:?}");
    }
    jobs.iter().map(|(n, _)| n.as_str()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_external_commit_passes_the_same_checks_and_approval_before_release() {
    let s = setup("m2d_external", common::site_with_events).await;
    let bare = bare_remote("external");
    configure(
        &s,
        json!({ "url": bare.to_str().unwrap(), "push_on_release": true }),
    )
    .await;
    remote::request_push(&s.state, Some(&s.admin))
        .await
        .unwrap();
    assert_eq!(
        ok_names(&run_builder_jobs(&s).await),
        ["builder.remote.push"]
    );

    // A developer gives the events module a new capability and pushes it.
    let manifest = remote_file(&bare, "modules/events/module.toml");
    let widened = manifest.replace(
        r#""email:send"]"#,
        r#""email:send", "objects:core.page:r"]"#,
    );
    assert_ne!(widened, manifest, "the fixture's capabilities line moved");
    let theirs = developer_pushes(
        &bare,
        &[
            ("modules/events/module.toml", widened.as_str()),
            ("docs/events.md", "# Events\n"),
        ],
        "Events: read pages",
    );

    // Pulled: the full gate runs, and the review shows the new capability.
    let releases_before: i64 = sqlx::query_scalar("SELECT count(*) FROM releases")
        .fetch_one(&s.state.pool)
        .await
        .unwrap();
    remote::request_pull(&s.state, &s.admin).await.unwrap();
    assert_eq!(
        ok_names(&run_builder_jobs(&s).await),
        ["builder.remote.pull", "builder.external.review"]
    );
    let cr = latest_pull_change_request(&s).await;
    assert_eq!(status_of(&s, &cr).await, "ready");
    let card = agent::card(&s.state, &cr).await.unwrap();
    assert_eq!(card["change_request"]["source"], "external");
    assert_eq!(card["change_request"]["commit_sha"], theirs.as_str());
    let checks = &card["checks"];
    assert_eq!(checks["ok"], true, "{checks:#}");
    let steps: Vec<&str> = checks["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["status"] == "passed")
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    for step in [
        "fmt",
        "clippy",
        "test-native",
        "build-wasm",
        "test-host",
        "migrations",
        "contracts",
    ] {
        assert!(steps.contains(&step), "{step} didn't pass: {steps:?}");
    }
    let caps = card["change_request"]["review"]["capabilities"]
        .as_array()
        .unwrap();
    assert_eq!(caps.len(), 1, "{caps:#?}");
    assert_eq!(caps[0]["module"], "events");
    assert_eq!(caps[0]["status"], "changed");
    assert_eq!(caps[0]["added"][0]["raw"], "objects:core.page:r");
    assert!(!caps[0]["added"][0]["label"].as_str().unwrap().is_empty());
    assert_eq!(caps[0]["removed"], json!([]));

    // Nothing is live yet, and only a stepped-up admin can approve it.
    let releases_now: i64 = sqlx::query_scalar("SELECT count(*) FROM releases")
        .fetch_one(&s.state.pool)
        .await
        .unwrap();
    assert_eq!(releases_now, releases_before);
    let stale = AuthUser {
        stepped_up_at: None,
        ..s.admin.clone()
    };
    let err = agent::approve_and_deploy(&s.state, &stale, &cr, &[])
        .await
        .unwrap_err();
    assert_eq!(err.code, "step_up_required");
    let editor = AuthUser {
        role: Role::Editor,
        ..s.admin.clone()
    };
    assert!(
        agent::approve_and_deploy(&s.state, &editor, &cr, &[])
            .await
            .is_err()
    );
    assert_eq!(status_of(&s, &cr).await, "ready");

    // Approved: the builder merges it with trailers naming the author, the
    // deployer releases it, and the remote gets the merge.
    agent::approve_and_deploy(&s.state, &s.admin, &cr, &[])
        .await
        .unwrap();
    assert_eq!(ok_names(&run_builder_jobs(&s).await), ["builder.cr.merge"]);
    wait_for(&s, &cr, &["released", "monitored"]).await;
    let site = SiteRepo::open(&s.site).unwrap();
    let merged = site.main_head().unwrap();
    let repo = git2::Repository::open(&s.site).unwrap();
    let head = repo
        .find_commit(git2::Oid::from_str(&merged).unwrap())
        .unwrap();
    let trailers = parse_trailers(head.message().unwrap());
    assert_eq!(trailers["Change-Request"], cr);
    assert_eq!(
        trailers["Agent"],
        "external (Jane Developer <jane@example.invalid>)"
    );
    assert_eq!(trailers["Model"], "none");
    assert!(
        std::fs::read_to_string(s.site.join("modules/events/module.toml"))
            .unwrap()
            .contains("objects:core.page:r")
    );
    assert_eq!(
        ok_names(&run_builder_jobs(&s).await),
        ["builder.remote.push"]
    );
    assert_eq!(remote_main(&bare), Some(merged.clone()));

    // A commit that breaks the build: red checks, so it can't be approved.
    let lib = remote_file(&bare, "modules/events/src/lib.rs");
    let broken = format!("{lib}\npub fn unused_binding() {{\n    let x = 1;\n}}\n");
    developer_pushes(
        &bare,
        &[("modules/events/src/lib.rs", broken.as_str())],
        "Events: a helper",
    );
    remote::request_pull(&s.state, &s.admin).await.unwrap();
    assert_eq!(
        ok_names(&run_builder_jobs(&s).await),
        ["builder.remote.pull", "builder.external.review"]
    );
    let red = latest_pull_change_request(&s).await;
    assert_eq!(status_of(&s, &red).await, "failed");
    let card = agent::card(&s.state, &red).await.unwrap();
    assert_eq!(card["checks"]["ok"], false);
    assert!(
        card["change_request"]["failure"]
            .as_str()
            .unwrap()
            .contains("clippy"),
        "{card:#}"
    );
    let err = agent::approve_and_deploy(&s.state, &s.admin, &red, &[])
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_ready");
    assert!(approval::mint(&s.state, &s.admin, &red, &[]).await.is_err());
    // The agent doesn't rework someone else's commits.
    let err = agent::request_changes(&s.state, &s.admin, &red, "Fix clippy")
        .await
        .unwrap_err();
    assert_eq!(err.code, "external_change");
    assert_eq!(site.main_head().unwrap(), merged, "main didn't move");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commits_made_directly_on_main_become_an_external_change_request() {
    let s = setup("m2d_direct", common::site).await;
    let bare = bare_remote("direct");
    configure(&s, json!({ "url": bare.to_str().unwrap() })).await;
    // The builder's first look trusts main as it is.
    assert_eq!(s.builder.adopt_external_main().await.unwrap(), None);
    let site = SiteRepo::open(&s.site).unwrap();
    let trusted = site.main_head().unwrap();

    // Someone with access to the repo commits behind the builder's back.
    std::fs::write(s.site.join("docs/direct.md"), "# Direct\n").unwrap();
    let direct = common::commit_main(&s.site, "Edit the site repo by hand");

    // A push never publishes it: the builder moves it off main first.
    remote::request_push(&s.state, Some(&s.admin))
        .await
        .unwrap();
    assert_eq!(
        ok_names(&run_builder_jobs_limit(&s, 1).await),
        ["builder.remote.push"]
    );
    assert_eq!(site.main_head().unwrap(), trusted);
    assert_eq!(remote_main(&bare), Some(trusted.clone()));
    assert!(
        !s.site.join("docs/direct.md").exists(),
        "main is checked out"
    );
    let cr: String = sqlx::query_scalar(
        "SELECT id FROM change_requests WHERE source = 'external' ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&s.state.pool)
    .await
    .unwrap();
    assert_eq!(status_of(&s, &cr).await, "open");
    assert_eq!(site.worktree(&cr).unwrap().head().unwrap(), direct);
    let agent_name: String = sqlx::query_scalar("SELECT agent FROM change_requests WHERE id = $1")
        .bind(&cr)
        .fetch_one(&s.state.pool)
        .await
        .unwrap();
    assert_eq!(agent_name, "external (Site Owner <owner@example.invalid>)");

    // Even with an artifact recorded, `open` isn't approvable: only the gate
    // moves an external change request on.
    change_requests::set_artifact(&s.state.pool, &cr, &direct, &"ab".repeat(32))
        .await
        .unwrap();
    let err = approval::mint(&s.state, &s.admin, &cr, &[])
        .await
        .unwrap_err();
    assert_eq!(err.code, "checks_required", "{}", err.message);

    // The gate (queued by the move) runs; green, it waits for approval.
    assert_eq!(
        ok_names(&run_builder_jobs(&s).await),
        ["builder.external.review"]
    );
    assert_eq!(status_of(&s, &cr).await, "ready");
    let card = agent::card(&s.state, &cr).await.unwrap();
    let files = card["change_request"]["review"]["files"]
        .as_array()
        .unwrap();
    assert!(
        files.iter().any(|f| f["path"] == "docs/direct.md"),
        "{files:?}"
    );

    // Approved and released like any other change; main now has it, merged.
    agent::approve_and_deploy(&s.state, &s.admin, &cr, &[])
        .await
        .unwrap();
    assert_eq!(ok_names(&run_builder_jobs(&s).await), ["builder.cr.merge"]);
    wait_for(&s, &cr, &["released", "monitored"]).await;
    assert!(s.site.join("docs/direct.md").is_file());
    assert_eq!(s.builder.adopt_external_main().await.unwrap(), None);
}

async fn trusted_row(s: &Site) -> Option<String> {
    remote::trusted_main(&s.state.pool).await.unwrap()
}

async fn external_count(s: &Site) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM change_requests WHERE source = 'external'")
        .fetch_one(&s.state.pool)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trust_lives_in_the_database_and_fails_closed_without_it() {
    let s = setup("m2d_trust", common::site).await;
    let site = SiteRepo::open(&s.site).unwrap();
    // A fresh site: the first look trusts main as it is, with an audit row.
    assert_eq!(s.builder.adopt_external_main().await.unwrap(), None);
    let first = site.main_head().unwrap();
    assert_eq!(trusted_row(&s).await, Some(first.clone()));

    // Pointing a repo-side ref at a direct commit grants nothing.
    std::fs::write(s.site.join("docs/a.md"), "a\n").unwrap();
    let a = common::commit_main(&s.site, "Direct A");
    let repo = git2::Repository::open(&s.site).unwrap();
    let oid = git2::Oid::from_str(&a).unwrap();
    for name in ["refs/wordrust/main", "refs/wordrust/trusted"] {
        repo.reference(name, oid, true, "pretend").unwrap();
    }
    assert!(s.builder.adopt_external_main().await.unwrap().is_some());
    assert_eq!(site.main_head().unwrap(), first, "main went back");
    assert_eq!(trusted_row(&s).await, Some(first.clone()));

    // A site the builder has committed to (a merged change request), whose
    // row is gone: it falls back to the last merged commit and treats the
    // rest as external, instead of trusting main.
    let cr = change_requests::create(&s.state.pool, "Earlier change", None)
        .await
        .unwrap();
    sqlx::query("UPDATE change_requests SET merged_sha = $2 WHERE id = $1")
        .bind(&cr.id)
        .bind(&first)
        .execute(&s.state.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM builder_trusted_main")
        .execute(&s.state.pool)
        .await
        .unwrap();
    std::fs::write(s.site.join("docs/b.md"), "b\n").unwrap();
    common::commit_main(&s.site, "Direct B");
    let before = external_count(&s).await;
    assert!(s.builder.adopt_external_main().await.unwrap().is_some());
    assert_eq!(external_count(&s).await, before + 1);
    assert_eq!(site.main_head().unwrap(), first);
    assert_eq!(trusted_row(&s).await, Some(first.clone()));

    // No row and no commit of the builder's in the repo: refuse, until an
    // admin re-trusts main with a step-up.
    sqlx::query("DELETE FROM builder_trusted_main")
        .execute(&s.state.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE change_requests SET merged_sha = $1 WHERE merged_sha IS NOT NULL")
        .bind("0".repeat(40))
        .execute(&s.state.pool)
        .await
        .unwrap();
    std::fs::write(s.site.join("docs/c.md"), "c\n").unwrap();
    let c = common::commit_main(&s.site, "Direct C");
    let err = s.builder.adopt_external_main().await.unwrap_err();
    assert!(format!("{err:#}").contains("re-trust"), "{err:#}");
    let blocked = change_requests::create(&s.state.pool, "Blocked", None)
        .await
        .unwrap();
    assert!(
        s.builder.open(&blocked.id).await.is_err(),
        "nothing proceeds"
    );
    assert_eq!(trusted_row(&s).await, None);
    let stale = AuthUser {
        stepped_up_at: None,
        ..s.admin.clone()
    };
    let e = remote::retrust_main(&s.state, &stale).await.unwrap_err();
    assert_eq!(e.code, "step_up_required");
    assert_eq!(
        remote::retrust_main(&s.state, &s.admin).await.unwrap()["sha"],
        c.as_str()
    );
    assert_eq!(s.builder.adopt_external_main().await.unwrap(), None);
    let audits: Vec<(serde_json::Value, Option<uuid::Uuid>)> = sqlx::query_as(
        "SELECT details, actor FROM audit_log WHERE action = 'builder.trusted_main' ORDER BY id",
    )
    .fetch_all(&s.state.pool)
    .await
    .unwrap();
    assert!(audits.len() >= 3, "{audits:?}");
    let (last, actor) = audits.last().unwrap();
    assert_eq!(last["reason"], "re-trusted by an admin");
    assert_eq!(*actor, Some(s.admin.id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_merge_commit_is_trusted_exactly_and_a_commit_after_it_is_external() {
    let s = setup("m2d_toctou", common::site).await;
    let site = SiteRepo::open(&s.site).unwrap();
    let cr = change_requests::create(&s.state.pool, "Add a colophon", Some(s.admin.id))
        .await
        .unwrap();
    s.builder.open(&cr.id).await.unwrap();
    site.worktree(&cr.id)
        .unwrap()
        .write("docs/colophon.md", "# Colophon\n")
        .unwrap();
    let report = s.builder.run_checks(&cr.id).await.unwrap();
    assert!(report.ok);
    let merged = s
        .builder
        .merge(&cr.id, &report.sha, "Add a colophon", "human", "none")
        .await
        .unwrap();
    assert_eq!(trusted_row(&s).await, Some(merged.clone()));

    // A commit lands on main right after the merge: it isn't trusted.
    std::fs::write(s.site.join("docs/late.md"), "late\n").unwrap();
    let late = common::commit_main(&s.site, "Slipped in after the merge");
    assert_eq!(trusted_row(&s).await, Some(merged.clone()));
    let ext = s
        .builder
        .adopt_external_main()
        .await
        .unwrap()
        .expect("external");
    assert_eq!(site.main_head().unwrap(), merged);
    assert_eq!(site.worktree(&ext).unwrap().head().unwrap(), late);

    // The compare-and-swap: moving main from a stale parent fails and leaves
    // main alone.
    let err = site.move_main(&late, &late, "stale").unwrap_err();
    assert!(
        matches!(err, builder::worktree::WorktreeError::MainMoved { .. }),
        "{err}"
    );
    assert_eq!(site.main_head().unwrap(), merged);
}
