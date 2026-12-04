//! The production-clone migration dry run (E11-12): a backfill is tried on a
//! copy of production, and the report carries aggregates only (schema-checked;
//! no row value appears in it, even when the migration fails on one).

mod common;

use std::path::Path;

use builder::checks::StepStatus;
use builder::clone::{self, CloneDryRun};
use cms_core::types::TypeRegistry;
use common::*;

const NOTE_V2: &str = r#"
id = "site.note"
version = 2
class = "editorial"
label = { one = "Note", many = "Notes" }
permissions = { read = "public:published", write = "editor" }

[fields]
title = { type = "text", required = true, max = 200 }
mood  = { type = "text", max = 40 }
"#;

/// v3 renames `mood` (a backfill).
const NOTE_V3_RENAME: &str = r#"
id = "site.note"
version = 3
class = "editorial"
label = { one = "Note", many = "Notes" }
permissions = { read = "public:published", write = "editor" }
aliases = { mood = "feeling" }

[fields]
title   = { type = "text", required = true, max = 200 }
feeling = { type = "text", max = 40, renamed_from = "mood" }
"#;

/// v3 makes `mood` unique (a backfill that fails on duplicated values).
const NOTE_V3_UNIQUE: &str = r#"
id = "site.note"
version = 3
class = "editorial"
label = { one = "Note", many = "Notes" }
permissions = { read = "public:published", write = "editor" }

[fields]
title = { type = "text", required = true, max = 200 }
mood  = { type = "text", max = 40, unique = true }
"#;

/// A value that must never leave the clone.
const SECRET: &str = "SECRET-mood-7f3a";

fn types(dir: &Path, schema: &str) -> TypeRegistry {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("site.note.toml"), schema).unwrap();
    TypeRegistry::load_dirs(&[&repo_root().join("schemas"), dir]).unwrap()
}

/// "Production": a schema with the v2 notes, 300 of them carrying `SECRET`.
async fn production(name: &str, tmp: &Path) -> (String, TypeRegistry) {
    let pool = main_pool(name).await;
    let base = types(&tmp.join("base"), NOTE_V2);
    cms_core::db::migrate(&pool, &base).await.unwrap();
    sqlx::query(
        "INSERT INTO obj_site_note (id, translation_group, title, status, mood)
         SELECT id, id, 'Note ' || g, 'draft', $1
           FROM (SELECT gen_random_uuid() AS id, g FROM generate_series(1, 300) g) s",
    )
    .bind(SECRET)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let url = format!(
        "{}{}options=-csearch_path%3Db_{name}",
        database_url(),
        if database_url().contains('?') {
            "&"
        } else {
            "?"
        }
    );
    (url, base)
}

fn config(source: String, tmp: &Path) -> CloneDryRun {
    CloneDryRun {
        source_url: source,
        target_url: database_url(),
        scratch_dir: tmp.join("clones"),
        max_bytes: cms_core::ops::clone::DEFAULT_MAX_BYTES,
    }
}

fn report_of(step: &builder::checks::StepReport) -> cms_core::ops::clone::Report {
    serde_json::from_str(&step.log).expect("the log is the report")
}

#[tokio::test]
async fn a_backfill_runs_on_a_production_clone_and_reports_only_aggregates() {
    let tmp = tempfile::tempdir().unwrap();
    let (source, base) = production("clone_ok", tmp.path()).await;
    let next = types(&tmp.path().join("next"), NOTE_V3_RENAME);
    assert_eq!(clone::backfill_types(&base, &next), ["site.note"]);

    let step = clone::run(
        "cr_clone_ok",
        &base,
        &next,
        &config(source.clone(), tmp.path()),
    )
    .await
    .expect("a backfill gets a clone step");
    assert_eq!(step.status, StepStatus::Passed, "{step:?}");
    let report = report_of(&step);
    assert!(clone::schema_checked(&report), "{report:?}");
    let note = report
        .types
        .iter()
        .find(|t| t.type_id == "site.note")
        .unwrap();
    assert_eq!(
        (note.class.as_str(), note.from_version, note.to_version),
        ("backfill", Some(2), 3)
    );
    assert_eq!((note.rows, note.backfilled_rows), (300, 300));
    assert!(report.clone.as_ref().unwrap().rows >= 300);
    let all = serde_json::to_string(&step).unwrap();
    assert!(!all.contains(SECRET), "a row value leaked: {all}");
    // The agent sees the status only: no counts or timings.
    let seen = model_sees(&step);
    assert_eq!(seen["status"], "passed", "{seen}");
    assert!(
        !seen.to_string().contains("300"),
        "a row count reached the model: {seen}"
    );
    assert!(
        seen.get("log").is_none() && seen.get("diagnostics").is_none(),
        "{seen}"
    );

    // Production is untouched and the scratch schema and files are gone.
    let prod = builder::db::schema_pool(&database_url(), "b_clone_ok")
        .await
        .unwrap();
    let still: i64 = sqlx::query_scalar("SELECT count(*) FROM obj_site_note WHERE mood = $1")
        .bind(SECRET)
        .fetch_one(&prod)
        .await
        .unwrap();
    assert_eq!(still, 300);
    let has_feeling: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns
          WHERE table_schema = 'b_clone_ok' AND table_name = 'obj_site_note' AND column_name = 'feeling')",
    )
    .fetch_one(&prod)
    .await
    .unwrap();
    assert!(
        !has_feeling,
        "the migration ran on the clone, not production"
    );
    let clones: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.schemata WHERE schema_name LIKE 'clone_cr_clone_ok_%'",
    )
    .fetch_one(&prod)
    .await
    .unwrap();
    assert_eq!(clones, 0);
    assert!(std::fs::read_dir(tmp.path().join("clones")).map_or(true, |mut d| d.next().is_none()));

    // No backfill, no clone step.
    let additive = types(&tmp.path().join("same"), NOTE_V2);
    assert!(
        clone::run(
            "cr_clone_none",
            &base,
            &additive,
            &config(source.clone(), tmp.path())
        )
        .await
        .is_none()
    );

    // Over the size limit: skipped, not run.
    let small = CloneDryRun {
        max_bytes: 1,
        ..config(source, tmp.path())
    };
    let step = clone::run("cr_clone_big", &base, &next, &small)
        .await
        .unwrap();
    assert_eq!(step.status, StepStatus::Skipped, "{step:?}");
    assert!(report_of(&step).reason.unwrap().contains("limit"));
}

#[tokio::test]
async fn a_failing_backfill_reports_the_error_code_not_the_value() {
    let tmp = tempfile::tempdir().unwrap();
    let (source, base) = production("clone_fail", tmp.path()).await;
    let next = types(&tmp.path().join("next"), NOTE_V3_UNIQUE);
    let step = clone::run("cr_clone_fail", &base, &next, &config(source, tmp.path()))
        .await
        .unwrap();
    assert_eq!(step.status, StepStatus::Failed, "{step:?}");
    let report = report_of(&step);
    assert!(clone::schema_checked(&report), "{report:?}");
    let note = report
        .types
        .iter()
        .find(|t| t.type_id == "site.note")
        .unwrap();
    let error = note.error.clone().unwrap();
    // 23505: unique_violation (the duplicated values can't get a unique index).
    assert!(error.contains("database error 23505"), "{error}");
    let all = serde_json::to_string(&step).unwrap();
    assert!(!all.contains(SECRET), "a row value leaked: {all}");
    assert!(!all.contains("Key ("), "{all}");
    // The agent gets the SQLSTATE, not the constraint, table or column.
    let seen = model_sees(&step).to_string();
    assert!(seen.contains("site.note: database error 23505"), "{seen}");
    for name in ["constraint", "obj_site_note", "in table", "column", "300"] {
        assert!(!seen.contains(name), "{name} reached the model: {seen}");
    }
}

/// The clone step as `checks_run` hands it to the model.
fn model_sees(step: &builder::checks::StepReport) -> serde_json::Value {
    builder::agent::tools::step_for_model(step)
}
