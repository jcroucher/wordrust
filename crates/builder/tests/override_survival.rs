//! DoD 6.1 (E16a-10): visual overrides survive AI regeneration of a section.
//! The `theme-contract` step of the checks gate passes a regeneration that
//! keeps the section's settings and `data-cms-id`, and fails one that would
//! lose what the visual editor saved, so that change request can't be
//! approved.

mod common;

use std::path::Path;
use std::sync::Arc;

use builder::checks::StepStatus;
use builder::service::Builder;
use builder::theme_contract;
use builder::worktree::SiteRepo;
use cms_core::releases::change_requests;

const OVERRIDES: &str = r#"{"format": 1, "overrides": {
  "home/posts": {"base": {"padding-block": "{space.5}"}, "md": {"text-align": "center"}}
}}"#;

/// The default theme's post list, regenerated: new markup, same settings,
/// same `data-cms-id` on the root element.
const REGENERATED: &str = r#"{#- schema
name = "Post list"
description = "Posts as cards, newest first."
cache = "public"
pages = false

[queries.posts]
name = "content.latest@1"
args = { type = "core.article", sticky = true, limit = { setting = "count" }, page = { context = "page_number" }, term = { context = "term_id" }, path = { context = "path" } }

[settings]
heading = { type = "text", label = "Heading", default = "Latest posts", max = 80 }
count = { type = "range", label = "Posts per page", min = 1, max = 50, default = 10 }
show_excerpt = { type = "bool", label = "Show excerpts", default = true }
-#}
<section class="post-cards container" data-cms-id="{{ section.cms_id }}" aria-labelledby="{{ section.id }}-title">
  <h1 id="{{ section.id }}-title">{{ section.settings.heading }}</h1>
  <ul class="cards">
  {% for post in queries.posts.items %}
    <li class="card"><a href="{{ post.path | url }}">{{ post.title }}</a>{% if section.settings.show_excerpt and post.excerpt %}<p>{{ post.excerpt }}</p>{% endif %}</li>
  {% endfor %}
  </ul>
</section>
"#;

fn copy_tree(from: &Path, to: &Path) {
    for e in walkdir::WalkDir::new(from).into_iter().flatten() {
        let rel = e.path().strip_prefix(from).unwrap();
        if rel.starts_with(".git") {
            continue;
        }
        let dst = to.join(rel);
        if e.file_type().is_dir() {
            std::fs::create_dir_all(&dst).unwrap();
        } else {
            std::fs::copy(e.path(), &dst).unwrap();
        }
    }
}

/// `main` with overrides saved by the editor, and a change request's copy of
/// it after `edit`.
fn trees(tmp: &Path, edit: impl FnOnce(&Path)) -> (std::path::PathBuf, std::path::PathBuf) {
    let main = common::site(&tmp.join("main"));
    std::fs::write(main.join("themes/default/overrides.json"), OVERRIDES).unwrap();
    let cr = tmp.join("cr");
    copy_tree(&main, &cr);
    edit(&cr.join("themes/default"));
    (main, cr)
}

fn current_post_list(theme: &Path) -> String {
    std::fs::read_to_string(theme.join("sections/post-list.jinja")).unwrap()
}

/// The post list as the default theme has it, except for its settings block
/// (and the attribute), so cases below change exactly one thing.
fn regenerated(edit: impl Fn(String) -> String) -> String {
    edit(REGENERATED.to_string())
}

#[test]
fn a_regeneration_that_keeps_the_contract_passes_and_overrides_still_apply() {
    let tmp = tempfile::tempdir().unwrap();
    let (main, cr) = trees(tmp.path(), |theme| {
        let old = current_post_list(theme);
        assert!(old.contains("data-cms-id=\"{{ section.cms_id }}\""));
        std::fs::write(theme.join("sections/post-list.jinja"), REGENERATED).unwrap();
    });
    let step = theme_contract::step(&cr, &main);
    assert_eq!(step.status, StepStatus::Passed, "{:#?}", step.diagnostics);

    // The overrides still compile against the regenerated theme and target an
    // element it renders.
    let theme = cms_theme::theme::Theme::load(&cr.join("themes/default")).unwrap();
    assert!(theme.orphaned_overrides().is_empty());
    assert!(theme.cms_ids().contains("home/posts"));
    let css = theme
        .asset(theme.stylesheet().rsplit('/').next().unwrap())
        .unwrap();
    let css = String::from_utf8(css.bytes.to_vec()).unwrap();
    assert!(css.contains(":root [data-cms-id=\"home/posts\"] { padding-block: var(--space-5); }"));
}

#[test]
fn a_regeneration_that_would_lose_saved_work_fails() {
    for (case, edit, needle) in [
        (
            "drops a setting",
            Box::new(|t: &Path| {
                let src = regenerated(|s| {
                    s.replace("heading = { type = \"text\", label = \"Heading\", default = \"Latest posts\", max = 80 }\n", "")
                        .replace("{{ section.settings.heading }}", "Posts")
                });
                std::fs::write(t.join("sections/post-list.jinja"), src).unwrap();
            }) as Box<dyn Fn(&Path)>,
            "Setting “heading” was removed",
        ),
        (
            "changes a setting's type",
            Box::new(|t: &Path| {
                let src = regenerated(|s| {
                    s.replace("count = { type = \"range\", label = \"Posts per page\", min = 1, max = 50, default = 10 }", "count = { type = \"text\", label = \"Posts per page\", default = \"10\" }")
                });
                std::fs::write(t.join("sections/post-list.jinja"), src).unwrap();
            }),
            "Setting “count” changed from range to text",
        ),
        (
            "drops the data-cms-id",
            Box::new(|t: &Path| {
                let src = regenerated(|s| s.replace(" data-cms-id=\"{{ section.cms_id }}\"", ""));
                std::fs::write(t.join("sections/post-list.jinja"), src).unwrap();
            }),
            "no longer renders data-cms-id",
        ),
        (
            "renames the section the overrides target",
            Box::new(|t: &Path| {
                let path = t.join("templates/home.json");
                let src = std::fs::read_to_string(&path)
                    .unwrap()
                    .replace("\"id\": \"posts\"", "\"id\": \"latest\"");
                std::fs::write(path, src).unwrap();
            }),
            "Styles saved for home/posts no longer match any element",
        ),
        (
            "removes a section type templates use",
            Box::new(|t: &Path| std::fs::remove_file(t.join("sections/post-list.jinja")).unwrap()),
            "was removed, but templates on main use it",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let (main, cr) = trees(tmp.path(), |t| edit(t));
        let step = theme_contract::step(&cr, &main);
        assert_eq!(step.status, StepStatus::Failed, "{case}");
        let messages: Vec<&str> = step
            .diagnostics
            .iter()
            .map(|d| d.message.as_str())
            .collect();
        assert!(
            messages.iter().any(|m| m.contains(needle)),
            "{case}: {messages:#?}"
        );
    }
}

#[test]
fn a_symlinked_theme_file_is_refused_not_read() {
    let tmp = tempfile::tempdir().unwrap();
    let secret = tmp.path().join("secret.txt");
    std::fs::write(&secret, "TOP-SECRET-VALUE").unwrap();
    let (main, cr) = trees(tmp.path(), |t| {
        let path = t.join("sections/post-list.jinja");
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&secret, &path).unwrap();
    });
    let step = theme_contract::step(&cr, &main);
    assert_eq!(step.status, StepStatus::Failed);
    let all = format!("{:?}", step.diagnostics);
    assert!(all.contains("is a symlink"), "{all}");
    assert!(!all.contains("TOP-SECRET-VALUE"), "{all}");
}

#[test]
fn a_declared_migration_is_accepted() {
    let tmp = tempfile::tempdir().unwrap();
    let (main, cr) = trees(tmp.path(), |t| {
        // `count` becomes `per_page`, declared, and the templates follow.
        let src = REGENERATED
            .replace(
                "count = { type = \"range\"",
                "per_page = { type = \"range\"",
            )
            .replace("{ setting = \"count\" }", "{ setting = \"per_page\" }")
            .replace(
                "[settings]",
                "[migrate]\ncount = \"per_page\"\n\n[settings]",
            );
        std::fs::write(t.join("sections/post-list.jinja"), src).unwrap();
        for name in ["home", "archive"] {
            let path = t.join(format!("templates/{name}.json"));
            let tpl = std::fs::read_to_string(&path)
                .unwrap()
                .replace("\"count\":", "\"per_page\":");
            std::fs::write(path, tpl).unwrap();
        }
    });
    let step = theme_contract::step(&cr, &main);
    assert_eq!(step.status, StepStatus::Passed, "{:#?}", step.diagnostics);
}

/// Through the real gate: the failing step makes the report fail, so the
/// change request can't be approved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_gate_fails_a_change_that_breaks_the_contract() {
    let pool = common::main_pool("override_survival").await;
    let tmp = tempfile::tempdir().unwrap();
    let site_path = common::site(tmp.path());
    std::fs::write(site_path.join("themes/default/overrides.json"), OVERRIDES).unwrap();
    common::commit_main(&site_path, "Saved from the visual editor");
    common::trust_main(&pool, &site_path).await;
    let root = common::repo_root();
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
    let cr = change_requests::create(&pool, "Restyle the post list", None)
        .await
        .unwrap();
    b.open(&cr.id).await.unwrap();
    let site = SiteRepo::open(&site_path).unwrap();
    site.worktree(&cr.id)
        .unwrap()
        .write(
            "themes/default/sections/post-list.jinja",
            &REGENERATED.replace(" data-cms-id=\"{{ section.cms_id }}\"", ""),
        )
        .unwrap();
    let report = b.run_checks(&cr.id).await.unwrap();
    assert!(!report.ok);
    let step = report
        .steps
        .iter()
        .find(|s| s.name == "theme-contract")
        .unwrap();
    assert_eq!(step.status, StepStatus::Failed, "{step:#?}");
}
