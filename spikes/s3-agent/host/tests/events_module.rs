//! The reference `events` module as a wasm component in the S3 host against Postgres.
//! Build it first: `./run.sh wasm`.

use s3_host::*;
use serde_json::json;

fn wasm() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../target/wasm32-wasip2/release/events.wasm"
    ))
    .expect("build the module first: ./run.sh wasm")
}

fn caps() -> Capabilities {
    Capabilities::from_module_toml(include_str!("../../modules/events/module.toml"))
}

async fn setup() -> (sqlx::PgPool, wasmtime::Engine, LoadedModule, EpochTicker) {
    let pool = connect(None).await.unwrap();
    migrate(&pool).await.unwrap();
    let engine = engine(64).unwrap();
    let ticker = EpochTicker::start(&engine);
    let module = LoadedModule::load(&engine, &wasm(), &caps()).unwrap();
    (pool, engine, module, ticker)
}

async fn event(pool: &sqlx::PgPool, capacity: i64) -> String {
    sqlx::query_scalar("insert into objects (type_id, data) values ('events.event', $1) returning id::text")
        .bind(json!({"title": "T", "slug": "t", "status": "published", "locale": "en", "starts_at": 0, "capacity": capacity, "tags": []}))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn jobs_for(pool: &sqlx::PgPool, rsvp_id: &str) -> i64 {
    // Payload is CBOR {rsvp_id}; match on the id bytes.
    sqlx::query_scalar("select count(*) from jobs where name = 'events.send-confirmation' and position($1::bytea in payload) > 0")
        .bind(rsvp_id.as_bytes())
        .fetch_one(pool)
        .await
        .unwrap()
}

fn input(event_id: &str) -> Vec<u8> {
    cms_sdk::types::encode(&json!({ "event_id": event_id }))
}

#[tokio::test(flavor = "multi_thread")]
async fn rsvp_commits_record_and_job_in_one_transaction() {
    let (pool, engine, module, _t) = setup().await;
    let ev = event(&pool, 5).await;
    let r = invoke(
        &engine,
        &module,
        &pool,
        Kind::Command("events.rsvp@1"),
        &input(&ev),
        Some("u1"),
        Isolation::Serializable,
        10,
    )
    .await
    .unwrap();
    let Outcome::Ok(out) = r.outcome else {
        panic!("{:?}", r.outcome)
    };
    let out: serde_json::Value = cms_sdk::types::decode(&out).unwrap();
    let id = out["id"].as_str().unwrap().to_string();
    assert_eq!(jobs_for(&pool, &id).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn full_event_returns_typed_error_and_writes_nothing() {
    let (pool, engine, module, _t) = setup().await;
    let ev = event(&pool, 0).await;
    let before: i64 = sqlx::query_scalar("select count(*) from jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    let r = invoke(
        &engine,
        &module,
        &pool,
        Kind::Command("events.rsvp@1"),
        &input(&ev),
        Some("u1"),
        Isolation::Serializable,
        10,
    )
    .await
    .unwrap();
    assert!(
        matches!(r.outcome, Outcome::GuestError(ref e) if e.code == "event_full"),
        "{:?}",
        r.outcome
    );
    let after: i64 = sqlx::query_scalar("select count(*) from jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(before, after);
}

#[tokio::test(flavor = "multi_thread")]
async fn anonymous_caller_is_rejected() {
    let (pool, engine, module, _t) = setup().await;
    let ev = event(&pool, 5).await;
    let r = invoke(
        &engine,
        &module,
        &pool,
        Kind::Command("events.rsvp@1"),
        &input(&ev),
        None,
        Isolation::Serializable,
        10,
    )
    .await
    .unwrap();
    assert!(
        matches!(r.outcome, Outcome::GuestError(ref e) if e.code == "unauthenticated"),
        "{:?}",
        r.outcome
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_deleted_event_removes_their_rsvps() {
    let (pool, engine, module, _t) = setup().await;
    let ev = event(&pool, 50).await;
    let user = format!("del-{}", std::process::id());
    invoke(
        &engine,
        &module,
        &pool,
        Kind::Command("events.rsvp@1"),
        &input(&ev),
        Some(&user),
        Isolation::Serializable,
        10,
    )
    .await
    .unwrap();
    let payload = cms_sdk::types::encode(&json!({ "user_id": user }));
    let r = invoke(
        &engine,
        &module,
        &pool,
        Kind::Event("user.deleted@1"),
        &payload,
        None,
        Isolation::Serializable,
        10,
    )
    .await
    .unwrap();
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{:?}", r.outcome);
    let left: i64 = sqlx::query_scalar(
        "select count(*) from objects where type_id = 'events.rsvp' and data->>'user' = $1",
    )
    .bind(&user)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn module_without_jobs_capability_fails_to_link() {
    let engine = engine(4).unwrap();
    let err = LoadedModule::load(&engine, &wasm(), &Capabilities::default())
        .err()
        .expect("must fail to link");
    assert!(format!("{err:#}").contains("cms:host/jobs"), "{err:#}");
}
