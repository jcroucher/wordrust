//! The PII-masked preview subset (E11-10): production rows with canary PII
//! values are copied into a change request's preview; no canary may appear
//! anywhere in the preview schema, and the non-PII values do.

mod common;

use cms_core::auth::Role;
use cms_core::objects::{self, Actor};
use serde_json::json;
use sqlx::Row;

const COMPANY: &str = r#"id = "crm.company"
version = 1
class = "record"
label = { one = "Company", many = "Companies" }
permissions = { read = "crm.manage", write = "crm.manage" }

[fields]
title = { type = "text", required = true, max = 120 }
"#;

const CONTACT: &str = r#"id = "crm.contact"
version = 1
class = "record"
label = { one = "Contact", many = "Contacts" }
permissions = { read = "crm.manage", write = "crm.manage" }

[fields]
name    = { type = "text", required = true, max = 120, pii = true }
email   = { type = "email", required = true }
phone   = { type = "text", max = 40, pii = true }
notes   = { type = "text", max = 500 }
company = { type = "ref", to = "crm.company", required = true, on_delete = "restrict" }
owner   = { type = "user", on_delete = "set_null" }
"#;

/// Values only production has; none may reach the preview.
fn canaries(i: usize) -> [String; 4] {
    [
        format!("Zelda Canary{i}x7f3a"),
        format!("zelda.canary{i}x7f3a@victim.example"),
        format!("+61 400 {i}7f3a"),
        "owner.canary.x7f3a@victim.example".to_string(),
    ]
}

#[tokio::test]
async fn masked_preview_rows_contain_no_original_pii() {
    let tmp = tempfile::tempdir().unwrap();
    let site = tmp.path().join("site");
    std::fs::create_dir_all(site.join("schemas")).unwrap();
    std::fs::write(site.join("schemas/crm.company.toml"), COMPANY).unwrap();
    std::fs::write(site.join("schemas/crm.contact.toml"), CONTACT).unwrap();
    let types = builder::db::load_types(&common::repo_root().join("schemas"), &site).unwrap();

    // "Production": core tables and the site's types, with real-looking people.
    let pool = common::main_pool("masked_prod").await;
    cms_core::db::migrate(&pool, &types).await.unwrap();
    let prod = cms_core::AppState::new(cms_core::Config::default(), pool.clone(), types.clone());
    let owner = cms_core::users::create(
        &pool,
        cms_core::users::NewUser {
            email: &canaries(0)[3],
            display_name: "Owner Canary x7f3a",
            role: Role::Admin,
            password: None,
        },
    )
    .await
    .unwrap();
    let admin = Actor {
        id: owner.id,
        role: Role::Admin,
    };
    let company = objects::create(
        &prod,
        &admin,
        "crm.company",
        json!({ "title": "Acme Widgets" }).as_object().unwrap(),
    )
    .await
    .unwrap();
    for i in 1..=5 {
        let [name, email, phone, _] = canaries(i);
        objects::create(
            &prod,
            &admin,
            "crm.contact",
            json!({
                "name": name, "email": email, "phone": phone,
                "notes": format!("Met at the expo, day {i}"),
                "company": company["id"], "owner": owner.id,
            })
            .as_object()
            .unwrap(),
        )
        .await
        .unwrap();
    }

    let report = builder::preview::provision(
        &common::database_url(),
        "cr_masked",
        types,
        Some((&prod, 50)),
    )
    .await
    .unwrap();
    let masked = report.masked.expect("the masked subset ran");
    assert_eq!(
        masked.rows.get("crm.company"),
        Some(&1),
        "{masked:?} {:?}",
        report.skipped
    );
    assert_eq!(masked.rows["crm.contact"], 5, "{masked:?}");

    // Every row of every table in the preview schema, as text.
    let preview = cms_core::preview::connect_schema(&common::database_url(), "cr_masked")
        .await
        .unwrap();
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables
          WHERE table_schema = current_schema() AND table_type = 'BASE TABLE'",
    )
    .fetch_all(&preview)
    .await
    .unwrap();
    let mut dump = String::new();
    for t in &tables {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT coalesce(json_agg(t)::text, '') FROM \"{t}\" t"
        )))
        .fetch_one(&preview)
        .await
        .unwrap();
        dump.push_str(&row.get::<String, _>(0));
    }
    for i in 0..=5 {
        for canary in canaries(i) {
            assert!(!dump.contains(&canary), "{canary} reached the preview");
        }
    }
    assert!(
        !dump.contains("x7f3a"),
        "a canary fragment reached the preview"
    );
    // What isn't PII came across, references included.
    assert!(dump.contains("Met at the expo, day 3"));
    assert!(dump.contains("Acme Widgets"));
    assert!(dump.contains("@example.invalid"));
}

#[test]
fn masking_is_by_the_schema() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("schemas")).unwrap();
    std::fs::write(tmp.path().join("schemas/crm.company.toml"), COMPANY).unwrap();
    std::fs::write(tmp.path().join("schemas/crm.contact.toml"), CONTACT).unwrap();
    let types = builder::db::load_types(&common::repo_root().join("schemas"), tmp.path()).unwrap();
    let ty = types.content("crm.contact").unwrap();
    let company = uuid::Uuid::now_v7();
    let author = uuid::Uuid::now_v7();
    let api = json!({
        "id": uuid::Uuid::now_v7(), "status": "draft",
        "name": "Real Name", "email": "real@person.example", "phone": "+61 400 000 001",
        "notes": "kept", "company": company, "owner": uuid::Uuid::now_v7(),
    });
    // The referenced company wasn't copied, and the reference is required.
    assert!(builder::masked::mask(ty, ty, &api, 1, author, &Default::default()).is_none());
    let copied = uuid::Uuid::now_v7();
    let ids = [(company, copied)].into();
    let row = builder::masked::mask(ty, ty, &api, 1, author, &ids).unwrap();
    assert_eq!(row["name"], "Masked name 1");
    assert_eq!(row["email"], "masked1@example.invalid");
    assert_eq!(row["phone"], "Masked phone 1");
    assert_eq!(row["notes"], "kept");
    assert_eq!(row["company"], json!(copied));
    assert_eq!(row["owner"], json!(author));

    // A change request can't unmask a field: dropping `pii` from `phone`, or
    // retyping `email` as text, changes nothing about what's copied.
    let unflagged = CONTACT
        .replace(
            "phone   = { type = \"text\", max = 40, pii = true }",
            "phone   = { type = \"text\", max = 40 }",
        )
        .replace(
            "email   = { type = \"email\", required = true }",
            "email   = { type = \"text\", required = true, max = 200 }",
        );
    assert_ne!(unflagged, CONTACT);
    let cr_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(cr_dir.path().join("schemas")).unwrap();
    std::fs::write(cr_dir.path().join("schemas/crm.company.toml"), COMPANY).unwrap();
    std::fs::write(cr_dir.path().join("schemas/crm.contact.toml"), &unflagged).unwrap();
    let cr_types =
        builder::db::load_types(&common::repo_root().join("schemas"), cr_dir.path()).unwrap();
    let theirs = cr_types.content("crm.contact").unwrap();
    let row = builder::masked::mask(ty, theirs, &api, 1, author, &ids).unwrap();
    assert_eq!(row["phone"], "Masked phone 1");
    assert!(
        row.get("email").is_none(),
        "a retyped field isn't copied: {row:?}"
    );
    assert_eq!(row["notes"], "kept");
}
