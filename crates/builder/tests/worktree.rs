//! Worktrees per change request (E11-02) and merging with trailers (E11-08).

mod common;

use builder::checks::{Artifact, ChecksReport, ModuleRef, StepReport, StepStatus};
use builder::merge::{self, MergeError, Trailers, parse_trailers};
use builder::policy::PathError;
use builder::sandbox::Isolation;
use builder::worktree::{Author, Edit, SiteRepo, WorktreeError};
use git2::{BranchType, Repository};

fn author() -> Author {
    Author {
        name: "wordrust agent".into(),
        email: "agent@wordrust.invalid".into(),
    }
}

fn report(cr: &str, sha: &str, ok: bool) -> ChecksReport {
    ChecksReport {
        change_request: cr.into(),
        sha: sha.into(),
        ok,
        sandbox: "test".into(),
        isolation: Isolation::None,
        started_at: chrono::Utc::now(),
        duration_ms: 0,
        modules: Vec::<ModuleRef>::new(),
        steps: vec![StepReport {
            name: "fmt".into(),
            module: None,
            status: if ok {
                StepStatus::Passed
            } else {
                StepStatus::Failed
            },
            duration_ms: 0,
            summary: String::new(),
            diagnostics: Vec::new(),
            log: String::new(),
        }],
        artifacts: Vec::<Artifact>::new(),
        coredumps: Vec::new(),
        perf_accepted: None,
    }
}

fn trailers(cr: &str) -> Trailers {
    Trailers {
        change_request: cr.into(),
        agent: "wordrust-agent/0.1".into(),
        model: "test-model".into(),
        tests: "checks green".into(),
    }
}

#[test]
fn edits_are_confined_to_the_allow_list() {
    let tmp = tempfile::tempdir().unwrap();
    let site = SiteRepo::open(&common::site(tmp.path())).unwrap();
    let wt = site.create_worktree("cr_edit").unwrap();
    assert!(wt.path.ends_with(".worktrees/cr_edit"));

    wt.write("modules/demo/src/lib.rs", "pub fn hello() {}\n")
        .unwrap();
    wt.edit(
        "modules/demo/src/lib.rs",
        &[Edit {
            old: "hello".into(),
            new: "hi".into(),
        }],
    )
    .unwrap();
    assert_eq!(
        wt.read("modules/demo/src/lib.rs").unwrap(),
        "pub fn hi() {}\n"
    );
    wt.write("site.toml", &wt.read("site.toml").unwrap())
        .unwrap();

    for (path, expect) in [
        ("Cargo.toml", "not editable"),
        ("modules/demo/Cargo.toml", "protected"),
        ("modules/demo/module.toml", "protected"),
        ("modules/demo/.cargo/config.toml", "protected"),
        ("../escape.rs", "traversal"),
        ("modules/../../escape.rs", "traversal"),
        ("/tmp/escape.rs", "absolute"),
        (".git/hooks/pre-commit", "internal"),
        ("AGENTS.md", "not editable"),
    ] {
        let err = wt.write(path, "x").unwrap_err();
        assert!(
            matches!(err, WorktreeError::Path(_)),
            "{path}: {err} ({expect})"
        );
    }
    // An edit whose `old` matches twice is refused, and nothing is written.
    wt.write("modules/demo/src/two.rs", "a a").unwrap();
    assert!(
        wt.edit(
            "modules/demo/src/two.rs",
            &[Edit {
                old: "a".into(),
                new: "b".into()
            }]
        )
        .is_err()
    );
    assert_eq!(wt.read("modules/demo/src/two.rs").unwrap(), "a a");
}

#[cfg(unix)]
#[test]
fn symlinks_cant_redirect_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let site_path = common::site(tmp.path());
    // A symlink committed to main by someone else.
    std::fs::create_dir_all(site_path.join("modules")).unwrap();
    std::os::unix::fs::symlink(outside.path(), site_path.join("modules/evil")).unwrap();
    common::commit_main(&site_path, "Add a symlink");
    let site = SiteRepo::open(&site_path).unwrap();
    let wt = site.create_worktree("cr_link").unwrap();
    let err = wt.write("modules/evil/x.rs", "pwned").unwrap_err();
    assert!(
        matches!(err, WorktreeError::Path(PathError::Symlink(_))),
        "{err}"
    );
    assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());
}

#[test]
fn commits_diffs_and_discard() {
    let tmp = tempfile::tempdir().unwrap();
    let site = SiteRepo::open(&common::site(tmp.path())).unwrap();
    let base = site.main_head().unwrap();
    let wt = site.create_worktree("cr_diff").unwrap();
    assert_eq!(wt.head().unwrap(), base);
    assert!(!wt.is_dirty().unwrap());
    wt.write("docs/notes.md", "# Notes\n").unwrap();
    assert!(wt.is_dirty().unwrap());
    let sha = wt.commit("Add notes", &author()).unwrap();
    assert_ne!(sha, base);
    assert_eq!(
        wt.commit("Nothing", &author()).unwrap(),
        sha,
        "no empty commits"
    );
    let files = wt.changed_files(&base).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(
        (files[0].path.as_str(), files[0].status.as_str()),
        ("docs/notes.md", "added")
    );
    assert!(wt.patch(&base).unwrap().contains("+# Notes"));
    assert_eq!(site.main_head().unwrap(), base, "main is untouched");

    site.discard("cr_diff").unwrap();
    assert!(!wt.path.exists());
    let repo = Repository::open(site.path()).unwrap();
    assert!(repo.find_branch("cr/cr_diff", BranchType::Local).is_err());
    site.discard("cr_diff").unwrap();
    assert!(site.create_worktree("../x").is_err());
}

#[test]
fn merges_the_approved_green_commit_with_trailers() {
    let tmp = tempfile::tempdir().unwrap();
    let site = SiteRepo::open(&common::site(tmp.path())).unwrap();
    let main_before = site.main_head().unwrap();
    let wt = site.create_worktree("cr_merge").unwrap();
    wt.write("docs/feature.md", "feature\n").unwrap();
    let first = wt.commit("First", &author()).unwrap();
    wt.write("docs/feature.md", "feature v2\n").unwrap();
    let second = wt.commit("Second", &author()).unwrap();

    // Approving an older commit than the branch head is refused.
    let err = merge::merge(
        &site,
        "cr_merge",
        &first,
        &report("cr_merge", &first, true),
        "x",
        &trailers("cr_merge"),
    )
    .unwrap_err();
    assert!(matches!(err, MergeError::ShaMismatch { .. }), "{err}");
    // Red checks are refused.
    let err = merge::merge(
        &site,
        "cr_merge",
        &second,
        &report("cr_merge", &second, false),
        "x",
        &trailers("cr_merge"),
    )
    .unwrap_err();
    assert!(matches!(err, MergeError::ChecksNotGreen(_)), "{err}");
    // A report for another commit is refused.
    let err = merge::merge(
        &site,
        "cr_merge",
        &second,
        &report("cr_merge", &first, true),
        "x",
        &trailers("cr_merge"),
    )
    .unwrap_err();
    assert!(
        matches!(err, MergeError::ChecksForOtherCommit { .. }),
        "{err}"
    );

    let merged = merge::merge(
        &site,
        "cr_merge",
        &second,
        &report("cr_merge", &second, true),
        "Add the feature doc",
        &trailers("cr_merge"),
    )
    .unwrap();
    assert_eq!(site.main_head().unwrap(), merged);
    let repo = Repository::open(site.path()).unwrap();
    let commit = repo
        .find_commit(git2::Oid::from_str(&merged).unwrap())
        .unwrap();
    assert_eq!(commit.parent_count(), 2, "always a merge commit");
    assert_eq!(commit.parent_id(0).unwrap().to_string(), main_before);
    assert_eq!(commit.parent_id(1).unwrap().to_string(), second);
    let t = parse_trailers(commit.message().unwrap());
    assert_eq!(t["Change-Request"], "cr_merge");
    assert_eq!(t["Agent"], "wordrust-agent/0.1");
    assert_eq!(t["Model"], "test-model");
    assert_eq!(t["Tests"], "checks green");
    assert_eq!(
        std::fs::read_to_string(site.path().join("docs/feature.md")).unwrap(),
        "feature v2\n",
        "main's checkout is updated"
    );
}

#[test]
fn a_change_request_overtaken_by_main_must_be_updated_and_rechecked() {
    let tmp = tempfile::tempdir().unwrap();
    let site_path = common::site(tmp.path());
    let site = SiteRepo::open(&site_path).unwrap();
    let wt = site.create_worktree("cr_stale").unwrap();
    wt.write("docs/a.md", "a\n").unwrap();
    let head = wt.commit("A", &author()).unwrap();

    // Someone else's change lands on main.
    std::fs::write(site_path.join("docs/b.md"), "b\n").unwrap();
    common::commit_main(&site_path, "B");

    let err = merge::merge(
        &site,
        "cr_stale",
        &head,
        &report("cr_stale", &head, true),
        "x",
        &trailers("cr_stale"),
    )
    .unwrap_err();
    assert!(matches!(err, MergeError::Stale(_)), "{err}");

    let updated = site.update_from_main("cr_stale").unwrap();
    assert_ne!(updated, head);
    assert!(wt.path.join("docs/b.md").exists());
    // The old green report doesn't cover the updated commit; a new one does.
    let err = merge::merge(
        &site,
        "cr_stale",
        &updated,
        &report("cr_stale", &head, true),
        "x",
        &trailers("cr_stale"),
    )
    .unwrap_err();
    assert!(
        matches!(err, MergeError::ChecksForOtherCommit { .. }),
        "{err}"
    );
    merge::merge(
        &site,
        "cr_stale",
        &updated,
        &report("cr_stale", &updated, true),
        "x",
        &trailers("cr_stale"),
    )
    .unwrap();
    assert!(site_path.join("docs/a.md").exists() && site_path.join("docs/b.md").exists());
}
