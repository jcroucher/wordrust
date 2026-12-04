//! Interceptors (E08-07) end to end: the `guard` fixture module intercepts
//! `events.event` saves made through cms-core, inside the save's transaction.

mod common;

use std::sync::Arc;
use std::time::Duration;

use cms_core::AppState;
use cms_core::error::ApiError;
use cms_core::objects::Actor;
use cms_host::WasmRuntime;
use common::*;
use serde_json::{Map, Value, json};

/// Installs `rt` as the site's runtime (and the registry built from it).
fn install(state: &AppState, rt: WasmRuntime) {
    state
        .install_runtime(Arc::new(rt))
        .expect("the registry builds");
}

fn guarded(state: &AppState) {
    install(state, runtime(&[("guard", manifest("guard"))]));
}

/// The guard module loaded twice, as `guard` and `guard_b` (same code).
fn guarded_twice(state: &AppState) {
    let mut b = manifest("guard");
    b.id = "guard_b".into();
    let mut rt = runtime(&[("guard", manifest("guard"))]);
    let m = cms_host::LoadedModule::load(rt.engine(), b, &wasm("guard"), None).unwrap();
    rt.add(m).unwrap();
    install(state, rt);
}

fn event_input(title: &str, capacity: Option<i64>) -> Map<String, Value> {
    let Value::Object(map) = json!({
        "title": title,
        "starts_at": "2027-01-15T09:30:00Z",
        "capacity": capacity,
        "status": "draft",
    }) else {
        unreachable!()
    };
    map
}

async fn save(
    state: &AppState,
    admin: &Actor,
    title: &str,
    cap: Option<i64>,
) -> Result<Value, ApiError> {
    cms_core::objects::create(state, admin, "events.event", &event_input(title, cap)).await
}

async fn events(state: &AppState) -> i64 {
    count(state, "SELECT count(*) FROM obj_events_event").await
}

#[tokio::test]
async fn a_veto_returns_the_modules_error_and_rolls_back() {
    let site = site("int_veto").await;
    guarded(&site.state);
    let err = save(&site.state, &site.admin, "A VETO party", None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "title_banned");
    assert_eq!(err.status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err.message, "titles can't say VETO");
    assert_eq!(events(&site.state).await, 0);
    assert_eq!(
        count(
            &site.state,
            "SELECT count(*) FROM audit_log WHERE action = 'object.create'"
        )
        .await,
        0
    );

    // Updates are intercepted too; the stored title stays.
    let ok = save(&site.state, &site.admin, "Fine", None).await.unwrap();
    let id: uuid::Uuid = ok["id"].as_str().unwrap().parse().unwrap();
    let mut patch = Map::new();
    patch.insert("title".into(), json!("Now a VETO"));
    patch.insert("version".into(), ok["version"].clone());
    let err = cms_core::objects::update(&site.state, &site.admin, "events.event", id, &patch)
        .await
        .unwrap_err();
    assert_eq!(err.code, "title_banned");
    let title: String = sqlx::query_scalar("SELECT title FROM obj_events_event WHERE id = $1")
        .bind(id)
        .fetch_one(&site.state.pool)
        .await
        .unwrap();
    assert_eq!(title, "Fine");
}

#[tokio::test]
async fn enrichment_is_persisted_and_chains_in_order() {
    let site = site("int_enrich").await;
    guarded(&site.state);
    let api = save(&site.state, &site.admin, "Please enrich", Some(5))
        .await
        .unwrap();
    assert_eq!(api["capacity"], 6);
    assert_eq!(api["status"], "draft", "system fields untouched");
    let stored: Option<i32> = sqlx::query_scalar("SELECT capacity FROM obj_events_event")
        .fetch_one(&site.state.pool)
        .await
        .unwrap();
    assert_eq!(stored, Some(6));

    // Two subscribers: each sees the payload the previous one produced.
    let site = site_b().await;
    guarded_twice(&site.state);
    let api = save(&site.state, &site.admin, "Please enrich", Some(5))
        .await
        .unwrap();
    assert_eq!(api["capacity"], 7);
}

async fn site_b() -> Site {
    site("int_enrich_twice").await
}

#[tokio::test]
async fn exceeding_the_deadline_aborts_with_interceptor_timeout() {
    let site = site("int_timeout").await;
    guarded(&site.state);
    let started = std::time::Instant::now();
    let err = save(&site.state, &site.admin, "SPIN forever", None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "interceptor_timeout");
    assert!(err.message.contains("5 ms"), "{}", err.message);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(events(&site.state).await, 0);
    // The host keeps serving.
    save(&site.state, &site.admin, "After the spin", None)
        .await
        .unwrap();
}

#[tokio::test]
async fn other_failures_fail_closed() {
    let site = site("int_fail_closed").await;
    guarded(&site.state);
    let err = save(&site.state, &site.admin, "FAIL please", None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "interceptor_failed");
    // Changing a system field through enrichment is refused.
    let err = save(&site.state, &site.admin, "PUBLISH me", None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "interceptor_failed");
    assert!(err.message.contains("guard"), "{}", err.message);
    assert_eq!(events(&site.state).await, 0);
}

#[tokio::test]
async fn an_after_save_veto_rolls_back_the_write_and_the_interceptors_own_writes() {
    let site = site("int_after_veto").await;
    let rt =
        runtime(&[("guard", manifest("guard"))]).with_interceptor_deadline(Duration::from_secs(5));
    install(&site.state, rt);

    // An interceptor's writes join the save's transaction...
    save(&site.state, &site.admin, "SIDE quest", None)
        .await
        .unwrap();
    assert_eq!(events(&site.state).await, 2);

    // ...so a veto after the save rolls back the row, its revision and audit
    // entry, and what the interceptor wrote.
    let err = save(&site.state, &site.admin, "SIDE again", Some(13))
        .await
        .unwrap_err();
    assert_eq!(err.code, "unlucky");
    assert_eq!(events(&site.state).await, 2);
    assert_eq!(
        count(
            &site.state,
            "SELECT count(*) FROM audit_log WHERE action = 'object.create'"
        )
        .await,
        2
    );
    assert_eq!(
        count(&site.state, "SELECT count(*) FROM revisions").await,
        2
    );
}

#[tokio::test]
async fn interceptors_that_keep_triggering_themselves_stop_at_the_depth_limit() {
    let site = site("int_depth").await;
    let rt =
        runtime(&[("guard", manifest("guard"))]).with_interceptor_deadline(Duration::from_secs(5));
    install(&site.state, rt);
    let err = save(&site.state, &site.admin, "LOOP", None)
        .await
        .unwrap_err();
    // The innermost refusal surfaces through each interceptor as a failure.
    assert!(
        ["interceptor_depth", "interceptor_failed"].contains(&err.code.as_ref()),
        "{err:?}"
    );
    assert_eq!(events(&site.state).await, 0);
}

#[tokio::test]
async fn types_without_subscribers_are_not_intercepted() {
    let site = site("int_other_types").await;
    guarded(&site.state);
    // `guard` only intercepts events.event: a venue titled VETO saves fine.
    let mut input = Map::new();
    input.insert("name".into(), json!("VETO hall"));
    cms_core::objects::create(&site.state, &site.admin, "events.venue", &input)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_users_permission_is_checked_before_any_interceptor_runs() {
    let site = site("int_perm").await;
    guarded(&site.state);
    let ok = save(&site.state, &site.admin, "The admin's", None)
        .await
        .unwrap();
    let id: uuid::Uuid = ok["id"].as_str().unwrap().parse().unwrap();

    // An author editing someone else's event: refused as forbidden, not
    // answered by the interceptor's veto (which would mean it ran first).
    let author = user(
        &site.state,
        "author@example.com",
        cms_core::auth::Role::Author,
    )
    .await;
    let mut patch = Map::new();
    patch.insert("title".into(), json!("Now a VETO"));
    patch.insert("version".into(), ok["version"].clone());
    let err = cms_core::objects::update(&site.state, &author, "events.event", id, &patch)
        .await
        .unwrap_err();
    assert_eq!(err.status, axum::http::StatusCode::FORBIDDEN, "{err:?}");

    // A subscriber creating straight through `create_in`: the interceptor
    // would create a side-effect event if it ran.
    let member = user(
        &site.state,
        "member@example.com",
        cms_core::auth::Role::Subscriber,
    )
    .await;
    let before = events(&site.state).await;
    let mut tx = site.state.pool.begin().await.unwrap();
    let err = cms_core::objects::create_in(
        &mut tx,
        &site.state,
        &cms_core::objects::Writer::User(&member),
        "events.event",
        &event_input("SIDE", None),
    )
    .await
    .unwrap_err();
    tx.commit().await.unwrap();
    assert_eq!(err.status, axum::http::StatusCode::FORBIDDEN, "{err:?}");
    assert_eq!(events(&site.state).await, before, "the interceptor ran");
}
