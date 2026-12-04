//! Remote Git push/pull (E09c-03) against local bare repositories: after a
//! release the remote has the merge commit with its trailers; a pull of
//! someone else's commit opens an external change request, never a release;
//! credentials are stored and handed to the builder sealed.

mod common;

use builder::merge::parse_trailers;
use builder::service::BuilderJob;
use builder::worktree::SiteRepo;
use cms_core::auth::{AuthUser, Role};
use cms_core::releases::{self, DeployOptions, approval, change_requests};
use cms_core::remote;
use common::remote_env::{
    bare_remote, configure, developer_pushes, remote_main, run_builder_jobs,
    run_builder_jobs_limit, run_row, setup,
};
use git2::Repository;
use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_is_pushed_with_its_trailers_and_a_pull_opens_an_external_change_request() {
    let s = setup("m2d_remote_flow", common::site).await;
    let bare = bare_remote("flow");
    let status = configure(
        &s,
        json!({ "url": bare.to_str().unwrap(), "branch": "main", "push_on_release": true }),
    )
    .await;
    assert_eq!(status["remote"]["push_on_release"], true);
    assert_eq!(status["credential"]["set"], false);

    // A first push publishes the site's history so far.
    let run = remote::request_push(&s.state, Some(&s.admin))
        .await
        .unwrap();
    let jobs = run_builder_jobs(&s).await;
    assert_eq!(jobs, [("builder.remote.push".to_string(), Ok(()))]);
    let site = SiteRepo::open(&s.site).unwrap();
    assert_eq!(remote_main(&bare), Some(site.main_head().unwrap()));
    assert_eq!(run_row(&s, &run.to_string()).await.0, "done");

    // A change goes through the builder and is released: the push after the
    // release puts the merge commit, with its trailers, on the remote.
    let cr = change_requests::create(&s.state.pool, "Add a colophon", Some(s.admin.id))
        .await
        .unwrap();
    s.builder.open(&cr.id).await.unwrap();
    site.worktree(&cr.id)
        .unwrap()
        .write("docs/colophon.md", "# Colophon\n")
        .unwrap();
    let report = s.builder.run_checks(&cr.id).await.unwrap();
    assert!(
        report.ok,
        "{:#?}",
        report.failed_steps().collect::<Vec<_>>()
    );
    s.builder
        .handle(&BuilderJob::Merge {
            change_request: cr.id.clone(),
            approved_sha: report.sha.clone(),
            summary: "Add a colophon".into(),
            agent: "human".into(),
            model: "none".into(),
        })
        .await
        .unwrap();
    let merged = site.main_head().unwrap();
    let unsigned = builder::release::unsigned_dir(&s.builder.releases, &merged);
    let manifest = releases::install_artifact(&s.state, &unsigned).unwrap();
    change_requests::set_artifact(&s.state.pool, &cr.id, &merged, &manifest.artifact_hash())
        .await
        .unwrap();
    let minted = approval::mint(&s.state, &s.admin, &cr.id, &[])
        .await
        .unwrap();
    releases::deploy(
        &s.state,
        &minted.token,
        Some(&merged),
        &DeployOptions::default(),
    )
    .await
    .unwrap();
    assert_ne!(
        remote_main(&bare),
        Some(merged.clone()),
        "pushed by the builder, not by cms"
    );
    let jobs = run_builder_jobs(&s).await;
    assert_eq!(jobs, [("builder.remote.push".to_string(), Ok(()))]);
    assert_eq!(remote_main(&bare), Some(merged.clone()));
    let pushed = Repository::open_bare(&bare).unwrap();
    let head = pushed
        .find_commit(git2::Oid::from_str(&merged).unwrap())
        .unwrap();
    let trailers = parse_trailers(head.message().unwrap());
    assert_eq!(trailers["Change-Request"], cr.id);
    assert!(
        trailers["Tests"].starts_with("checks green"),
        "{trailers:?}"
    );
    // Only main goes out: no change-request branches, no builder refs.
    let refs: Vec<String> = pushed
        .references()
        .unwrap()
        .filter_map(|r| r.ok().and_then(|r| r.name().ok().map(str::to_string)))
        .collect();
    assert_eq!(refs, ["refs/heads/main"], "{refs:?}");

    // Someone pushes to the remote; the site pulls. The commit becomes an
    // external change request on its own branch: main and the live release
    // don't move.
    let releases_before: i64 = sqlx::query_scalar("SELECT count(*) FROM releases")
        .fetch_one(&s.state.pool)
        .await
        .unwrap();
    let theirs = developer_pushes(&bare, &[("docs/hello.md", "# Hello\n")], "Add a hello page");
    remote::request_pull(&s.state, &s.admin).await.unwrap();
    let jobs = run_builder_jobs_limit(&s, 1).await;
    assert_eq!(
        jobs,
        [("builder.remote.pull".to_string(), Ok(()))],
        "{jobs:?}"
    );
    assert_eq!(
        site.main_head().unwrap(),
        merged,
        "a pull never touches main"
    );
    let latest = remote::status(&s.state).await.unwrap()["runs"][0]["id"].clone();
    let (status, commit, opened, _) = run_row(&s, latest.as_str().unwrap()).await;
    assert_eq!(
        (status.as_str(), commit.as_deref()),
        ("done", Some(theirs.as_str()))
    );
    let ext = opened.expect("an external change request");
    let row: (String, String, String, Option<String>) =
        sqlx::query_as("SELECT status, source, agent, branch FROM change_requests WHERE id = $1")
            .bind(&ext)
            .fetch_one(&s.state.pool)
            .await
            .unwrap();
    assert_eq!(row.0, "open");
    assert_eq!(row.1, "external");
    assert_eq!(row.2, "external (Jane Developer <jane@example.invalid>)");
    assert_eq!(row.3.as_deref(), Some(format!("cr/{ext}").as_str()));
    assert_eq!(site.worktree(&ext).unwrap().head().unwrap(), theirs);
    let releases_after: i64 = sqlx::query_scalar("SELECT count(*) FROM releases")
        .fetch_one(&s.state.pool)
        .await
        .unwrap();
    assert_eq!(releases_after, releases_before, "not a release");
    // It can't be approved from `open`: it hasn't been through the checks.
    let err = approval::mint(&s.state, &s.admin, &ext, &[])
        .await
        .unwrap_err();
    assert!(
        ["not_built", "checks_required"].contains(&err.code.as_ref()),
        "{}: {}",
        err.code,
        err.message
    );
    // The pull queued the external-commit gate (E09c-04): green here, so it
    // waits for a human approval in `ready`.
    let jobs = run_builder_jobs(&s).await;
    assert_eq!(
        jobs,
        [("builder.external.review".to_string(), Ok(()))],
        "{jobs:?}"
    );
    let status: String = sqlx::query_scalar("SELECT status FROM change_requests WHERE id = $1")
        .bind(&ext)
        .fetch_one(&s.state.pool)
        .await
        .unwrap();
    assert_eq!(status, "ready");
    assert_eq!(site.main_head().unwrap(), merged);
    // Pulling again finds the same commit already open.
    remote::request_pull(&s.state, &s.admin).await.unwrap();
    let jobs = run_builder_jobs(&s).await;
    assert!(jobs.iter().all(|(_, r)| r.is_ok()), "{jobs:?}");
    let latest = &remote::status(&s.state).await.unwrap()["runs"][0];
    assert_eq!(latest["change_request"], ext.as_str());
    assert_eq!(latest["detail"], format!("already open as {ext}"));

    // While the remote has a commit main doesn't, a push is refused, not forced.
    let run = remote::request_push(&s.state, Some(&s.admin))
        .await
        .unwrap();
    let jobs = run_builder_jobs(&s).await;
    let err = jobs[0].1.clone().unwrap_err();
    assert!(err.contains("pull"), "{err}");
    assert_eq!(remote_main(&bare), Some(theirs));
    let (status, _, _, detail) = run_row(&s, &run.to_string()).await;
    assert_eq!(status, "failed");
    assert!(detail.unwrap().contains("pull"));
}

#[tokio::test]
async fn credentials_are_sealed_at_rest_and_in_jobs_and_unsupported_transports_say_so() {
    let s = setup("m2d_remote_secrets", common::site).await;
    let token = format!("tok_{}", uuid::Uuid::now_v7().simple());
    let status = configure(
        &s,
        json!({ "url": "https://git.example.invalid/site.git",
                "credential": { "kind": "token", "token": token } }),
    )
    .await;
    assert_eq!(
        status["credential"],
        json!({ "set": true, "kind": "token" })
    );
    assert!(!status.to_string().contains(&token));

    // Nowhere in the database in the clear: settings, the job, the audit log.
    let push = remote::request_push(&s.state, Some(&s.admin))
        .await
        .unwrap();
    for sql in [
        "SELECT coalesce(string_agg(value::text, ' '), '') FROM settings",
        "SELECT coalesce(string_agg(convert_from(payload, 'UTF8'), ' '), '') FROM jobs",
        "SELECT coalesce(string_agg(details::text, ' '), '') FROM audit_log",
    ] {
        let text: String = sqlx::query_scalar(sql)
            .fetch_one(&s.state.pool)
            .await
            .unwrap();
        assert!(!text.contains(&token), "{sql}");
    }
    // The builder opens the handoff seal; this build has no HTTPS transport,
    // and says so (no network is touched).
    let jobs = run_builder_jobs(&s).await;
    let err = jobs[0].1.clone().unwrap_err();
    assert!(err.contains("no HTTPS or SSH Git transport"), "{err}");
    assert!(!err.contains(&token));
    let (status, _, _, detail) = run_row(&s, &push.to_string()).await;
    assert_eq!(status, "failed");
    assert!(!detail.unwrap().contains(&token));

    // Keeping the credential when only the URL changes; removing it with null.
    let status = configure(&s, json!({ "url": "git@git.example.invalid:o/site.git" })).await;
    assert_eq!(status["credential"]["set"], true);
    let status = configure(
        &s,
        json!({ "url": "git@git.example.invalid:o/site.git", "credential": null }),
    )
    .await;
    assert_eq!(status["credential"]["set"], false);

    // Refused: credentials in the URL, local paths outside the allowed root,
    // other schemes; and without a fresh step-up.
    for url in [
        "https://user:pw@git.example.invalid/site.git",
        "/etc",
        "http://git.example.invalid/site.git",
    ] {
        let err = remote::configure(&s.state, &s.admin, &json!({ "url": url }))
            .await
            .unwrap_err();
        assert_eq!(err.code, "validation_failed", "{url}: {}", err.message);
    }
    let stale = AuthUser {
        stepped_up_at: None,
        ..s.admin.clone()
    };
    let err = remote::configure(&s.state, &stale, &json!({ "url": "git@h.example:o/r.git" }))
        .await
        .unwrap_err();
    assert_eq!(err.code, "step_up_required");
    let editor = AuthUser {
        role: Role::Editor,
        ..s.admin.clone()
    };
    assert!(remote::request_pull(&s.state, &editor).await.is_err());
}
