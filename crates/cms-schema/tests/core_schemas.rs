//! The first-party schemas in `schemas/core` load and produce DDL.
use std::path::PathBuf;

use cms_schema::{ddl, load};

#[test]
fn core_schemas_load() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let set = load::load_dir(&dir).unwrap_or_else(|e| {
        panic!(
            "{}",
            e.iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let ids: Vec<&str> = set.types.iter().map(|t| t.id.as_str()).collect();
    for id in ["core.article", "core.page", "core.category", "core.tag"] {
        assert!(ids.contains(&id), "{id} missing from {ids:?}");
    }
    let page = set.types.iter().find(|t| t.id == "core.page").unwrap();
    let sql = ddl::render(&ddl::create_type(page));
    assert!(sql.contains("parent_id uuid REFERENCES obj_core_page(id) ON DELETE SET NULL"));
    assert!(sql.contains("featured_image_id uuid REFERENCES media(id) ON DELETE SET NULL"));
}

#[test]
#[ignore = "prints DDL for inspection"]
fn print_core_ddl() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    for t in load::load_dir(&dir).unwrap().types {
        println!("-- {}\n{}", t.id, ddl::render(&ddl::create_type(&t)));
    }
}
