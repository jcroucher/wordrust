#![allow(dead_code)]
use std::path::PathBuf;

pub fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Connects to the test database, creating it if needed. Never touches other databases.
pub fn db() -> postgres::Client {
    let user = std::env::var("USER").unwrap_or_else(|_| "postgres".into());
    let base = std::env::var("CMS_TEST_PG").unwrap_or_else(|_| format!("host=/tmp user={user}"));
    let mut admin = postgres::Client::connect(&format!("{base} dbname=postgres"), postgres::NoTls)
        .expect("postgres");
    let exists = admin
        .query_opt(
            "SELECT 1 FROM pg_database WHERE datname = 'wordrust_test_schema'",
            &[],
        )
        .unwrap()
        .is_some();
    if !exists {
        admin
            .batch_execute("CREATE DATABASE wordrust_test_schema")
            .unwrap();
    }
    postgres::Client::connect(
        &format!("{base} dbname=wordrust_test_schema"),
        postgres::NoTls,
    )
    .unwrap()
}

/// A fresh schema per test so tests can run in parallel without seeing each other.
pub fn fresh_schema(client: &mut postgres::Client, name: &str) {
    client
        .batch_execute(&format!(
            "DROP SCHEMA IF EXISTS {name} CASCADE; CREATE SCHEMA {name}; SET search_path TO {name};"
        ))
        .unwrap();
}
