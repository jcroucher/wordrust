//! The module host end to end: the example modules compiled to wasm32-wasip2,
//! run against Postgres through cms-core's objects service.

mod common;

use std::time::{Duration, Instant};

use cms_core::auth::Role;
use cms_core::extension::{InvocationKind, ModuleRuntime, Outcome};
use cms_host::grants::Grants;
use cms_host::{LoadError, LoadedModule};
use common::*;
use serde_json::{Value, json};

fn guest_error(o: &Outcome) -> &str {
    match o {
        Outcome::GuestError { code, .. } => code,
        other => panic!("expected a guest error, got {other:?}"),
    }
}

#[test]
fn undeclared_capability_fails_before_linking_with_a_plain_message() {
    // The events module sends email; without `email:send` it must not link.
    let text = manifest_text("events").replace(", \"email:send\"", "");
    let manifest = cms_core::extension::Manifest::parse(&text).unwrap();
    let rt = runtime(&[]);
    let Err(err) = LoadedModule::load(rt.engine(), manifest, &wasm("events"), None) else {
        panic!("must not load")
    };
    match &err {
        LoadError::Imports { gaps, .. } => {
            assert_eq!(gaps.len(), 1, "{err}");
            assert!(gaps[0].import.starts_with("cms:host/email@"), "{err}");
            assert!(gaps[0].message.contains("`email:send`"), "{err}");
        }
        other => panic!("expected an import gap, got {other}"),
    }
}

#[test]
fn the_linker_alone_refuses_an_undeclared_import() {
    // The second layer: even without the friendly pre-check, the linker has no
    // `email` interface, so pre-instantiation fails naming the import.
    let rt = runtime(&[]);
    let component = wasmtime::component::Component::new(rt.engine(), wasm("events")).unwrap();
    let mut grants_manifest = manifest("events");
    grants_manifest.capabilities.retain(|c| c != "email:send");
    let grants = Grants::from_manifest(&grants_manifest).unwrap();
    let linker = cms_host::module::linker(rt.engine(), &grants).unwrap();
    let Err(err) = linker.instantiate_pre(&component) else {
        panic!("must fail")
    };
    assert!(
        format!("{err:#}").contains("cms:host/email@1.0.0"),
        "{err:#}"
    );
}

#[tokio::test]
async fn writing_outside_the_grant_is_forbidden() {
    let site = site("grant_forbidden").await;
    let rt = runtime(&[("hostile", manifest("hostile"))]);
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.write-article@1",
        json!({}),
        None,
    )
    .await;
    assert_eq!(guest_error(&out), "forbidden");
    assert_eq!(
        count(&site.state, "SELECT count(*) FROM obj_core_article").await,
        0
    );
}

#[tokio::test]
async fn publishing_needs_the_publish_grant() {
    let site = site("publish_grant").await;
    let rt = runtime(&[("hostile", manifest("hostile"))]);
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.publish-event@1",
        json!({}),
        None,
    )
    .await;
    assert_eq!(guest_error(&out), "forbidden");
    assert_eq!(
        count(&site.state, "SELECT count(*) FROM obj_events_event").await,
        0
    );
}

#[tokio::test]
async fn a_guest_error_rolls_back_its_writes() {
    let site = site("guest_error_rollback").await;
    let rt = runtime(&[("hostile", manifest("hostile"))]);
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.write-then-fail@1",
        json!({}),
        None,
    )
    .await;
    assert_eq!(guest_error(&out), "deliberate");
    assert_eq!(
        count(&site.state, "SELECT count(*) FROM obj_events_event").await,
        0
    );
    assert_eq!(
        count(
            &site.state,
            "SELECT count(*) FROM audit_log WHERE action = 'object.create'"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn a_trap_rolls_back_and_the_host_keeps_serving() {
    let site = site("trap_rollback").await;
    let rt = runtime(&[("hostile", manifest("hostile"))]);
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.trap@1",
        json!({}),
        None,
    )
    .await;
    assert!(matches!(out, Outcome::Trap { .. }), "{out:?}");
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.echo@1",
        json!({ "text": "hi" }),
        None,
    )
    .await;
    match out {
        Outcome::Ok(bytes) => assert_eq!(decode::<Value>(&bytes), json!({ "text": "hi" })),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_trap_writes_a_coredump_only_when_asked_to() {
    let site = site("trap_coredump").await;
    let dumps = tempfile::tempdir().unwrap();
    let config = cms_host::EngineConfig {
        coredumps: Some(dumps.path().join("hostile")),
        ..Default::default()
    };
    let mut rt = cms_host::WasmRuntime::new(&config, "test-release").unwrap();
    rt.add(LoadedModule::load(rt.engine(), manifest("hostile"), &wasm("hostile"), None).unwrap())
        .unwrap();
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.trap@1",
        json!({}),
        None,
    )
    .await;
    let Outcome::Trap { message } = out else {
        panic!("{out:?}");
    };
    let file = cms_host::coredump_in(&message).unwrap_or_else(|| panic!("{message}"));
    // The message is the trap, not the dump's listing of frames and memories.
    assert!(
        message.len() < 2000 && !message.contains("instances:"),
        "{message}"
    );
    assert!(file.starts_with("hostile-hostile_trap_1-") && file.ends_with(".coredump"));
    let bytes = std::fs::read(dumps.path().join("hostile").join(file)).unwrap();
    // A Wasm module whose first section is the `core` custom section
    // (tool-conventions Coredump.md).
    assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    assert_eq!(bytes[8], 0, "custom section");
    assert!(bytes[10..20].windows(4).any(|w| w == b"core"));

    // The default runtime writes none and says nothing about one.
    let rt = runtime(&[("hostile", manifest("hostile"))]);
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.trap@1",
        json!({}),
        None,
    )
    .await;
    let Outcome::Trap { message } = out else {
        panic!("{out:?}");
    };
    assert_eq!(cms_host::coredump_in(&message), None, "{message}");
}

#[tokio::test]
async fn an_infinite_loop_hits_the_deadline_and_the_host_keeps_serving() {
    let site = site("epoch_deadline").await;
    let text = format!(
        "{}\n[limits]\ncommand_deadline_ms = 50\n",
        manifest_text("hostile")
    );
    let manifest = cms_core::extension::Manifest::parse(&text).unwrap();
    let rt = runtime(&[("hostile", manifest)]);
    let started = Instant::now();
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.spin@1",
        json!({}),
        None,
    )
    .await;
    let took = started.elapsed();
    match &out {
        Outcome::Trap { message } => assert!(message.contains("time limit"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert!(took < Duration::from_secs(2), "took {took:?}");
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.echo@1",
        json!({ "text": "still here" }),
        None,
    )
    .await;
    assert!(matches!(out, Outcome::Ok(_)), "{out:?}");
}

#[tokio::test]
async fn rsvp_creates_a_record_and_queues_the_confirmation_job() {
    let site = site("rsvp_basic").await;
    let rt = runtime(&[("events", manifest("events"))]);
    let ev = event(&site.state, &site.admin, "Meetup", Some(2)).await;
    let alice = user(&site.state, "alice@example.com", Role::Author).await;
    let out = command(
        &rt,
        &site.state,
        "events",
        "events.rsvp@1",
        json!({ "event_id": ev }),
        Some(alice),
    )
    .await;
    let Outcome::Ok(bytes) = out else {
        panic!("{out:?}")
    };
    let id = decode::<Value>(&bytes)["id"].as_str().unwrap().to_string();
    let row: (uuid::Uuid, uuid::Uuid) =
        sqlx::query_as("SELECT event_id, user_id FROM obj_events_rsvp WHERE id = $1::uuid")
            .bind(&id)
            .fetch_one(&site.state.pool)
            .await
            .unwrap();
    assert_eq!(row, (ev, alice.id));
    assert_eq!(
        count(&site.state, "SELECT count(*) FROM jobs WHERE name = 'events.send-confirmation' AND module = 'events'").await,
        1
    );
    // The write went through core: audited, with the module named.
    assert_eq!(
        count(&site.state, "SELECT count(*) FROM audit_log WHERE action = 'object.create' AND details->>'module' = 'events'").await,
        1
    );
    // A second RSVP by the same user is refused by the module.
    let out = command(
        &rt,
        &site.state,
        "events",
        "events.rsvp@1",
        json!({ "event_id": ev }),
        Some(alice),
    )
    .await;
    assert_eq!(guest_error(&out), "already_registered");
    // Anonymous callers are refused.
    let out = command(
        &rt,
        &site.state,
        "events",
        "events.rsvp@1",
        json!({ "event_id": ev }),
        None,
    )
    .await;
    assert_eq!(guest_error(&out), "unauthenticated");
}

#[tokio::test]
async fn fifty_concurrent_rsvps_against_capacity_ten_admit_exactly_ten() {
    let site = site("rsvp_capacity").await;
    let rt = std::sync::Arc::new(runtime(&[("events", manifest("events"))]));
    let ev = event(&site.state, &site.admin, "Popular", Some(10)).await;
    let mut users = Vec::new();
    for i in 0..50 {
        users.push(user(&site.state, &format!("u{i}@example.com"), Role::Author).await);
    }
    let mut tasks = Vec::new();
    for u in users {
        let (rt, state) = (rt.clone(), site.state.clone());
        tasks.push(tokio::spawn(async move {
            command(
                &rt,
                &state,
                "events",
                "events.rsvp@1",
                json!({ "event_id": ev }),
                Some(u),
            )
            .await
        }));
    }
    let mut ok = 0;
    let mut full = 0;
    for t in tasks {
        match t.await.unwrap() {
            Outcome::Ok(_) => ok += 1,
            Outcome::GuestError { code, .. } if code == "event_full" => full += 1,
            other => panic!("unexpected outcome {other:?}"),
        }
    }
    assert_eq!((ok, full), (10, 40));
    assert_eq!(
        count(
            &site.state,
            "SELECT count(*) FROM obj_events_rsvp WHERE deleted_at IS NULL"
        )
        .await,
        10
    );
    assert_eq!(
        count(
            &site.state,
            "SELECT count(*) FROM jobs WHERE name = 'events.send-confirmation'"
        )
        .await,
        10
    );
}

#[tokio::test]
async fn the_confirmation_job_emails_the_user_without_showing_the_module_their_address() {
    let site = site("confirmation_job").await;
    let rt = runtime(&[("events", manifest("events"))]);
    let ev = event(&site.state, &site.admin, "Meetup", None).await;
    let bob = user(&site.state, "bob@example.com", Role::Author).await;
    let out = command(
        &rt,
        &site.state,
        "events",
        "events.rsvp@1",
        json!({ "event_id": ev }),
        Some(bob),
    )
    .await;
    assert!(matches!(out, Outcome::Ok(_)), "{out:?}");
    let payload: Vec<u8> =
        sqlx::query_scalar("SELECT payload FROM jobs WHERE name = 'events.send-confirmation'")
            .fetch_one(&site.state.pool)
            .await
            .unwrap();
    let out = rt
        .invoke(
            &site.state,
            invocation(
                "events",
                InvocationKind::Job,
                "events.send-confirmation",
                payload,
                None,
            ),
        )
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Ok(_)), "{out:?}");
    let (to, template, title): (String, String, String) = sqlx::query_as(
        "SELECT to_addr, template, data->>'event_title' FROM emails WHERE module = 'events'",
    )
    .fetch_one(&site.state.pool)
    .await
    .unwrap();
    assert_eq!(to, "bob@example.com");
    assert_eq!(template, "events.rsvp-confirmation");
    assert_eq!(title, "Meetup");
}

#[tokio::test]
async fn a_setting_overrides_the_manifest_default() {
    let site = site("module_setting").await;
    cms_core::settings::set(
        &site.state.pool,
        "module.events.confirmation_template",
        &json!("custom"),
    )
    .await
    .unwrap();
    let rt = runtime(&[("events", manifest("events"))]);
    let ev = event(&site.state, &site.admin, "Meetup", None).await;
    let bob = user(&site.state, "bob@example.com", Role::Author).await;
    command(
        &rt,
        &site.state,
        "events",
        "events.rsvp@1",
        json!({ "event_id": ev }),
        Some(bob),
    )
    .await;
    let payload: Vec<u8> =
        sqlx::query_scalar("SELECT payload FROM jobs WHERE name = 'events.send-confirmation'")
            .fetch_one(&site.state.pool)
            .await
            .unwrap();
    rt.invoke(
        &site.state,
        invocation(
            "events",
            InvocationKind::Job,
            "events.send-confirmation",
            payload,
            None,
        ),
    )
    .await
    .unwrap();
    let template: String = sqlx::query_scalar("SELECT template FROM emails")
        .fetch_one(&site.state.pool)
        .await
        .unwrap();
    assert_eq!(template, "custom");
}

#[tokio::test]
async fn queries_read_a_snapshot_and_cannot_write() {
    let site = site("query_snapshot").await;
    let rt = runtime(&[("events", manifest("events"))]);
    let ev = event(&site.state, &site.admin, "Meetup", Some(5)).await;
    for name in ["a", "b"] {
        let u = user(&site.state, &format!("{name}@example.com"), Role::Author).await;
        command(
            &rt,
            &site.state,
            "events",
            "events.rsvp@1",
            json!({ "event_id": ev }),
            Some(u),
        )
        .await;
    }
    let out = rt
        .invoke(
            &site.state,
            invocation(
                "events",
                InvocationKind::Query,
                "events.attendees@1",
                encode(&json!({ "event_id": ev })),
                Some(site.admin),
            ),
        )
        .await
        .unwrap();
    let Outcome::Ok(bytes) = out else {
        panic!("{out:?}")
    };
    assert_eq!(
        decode::<Value>(&bytes),
        json!({ "count": 2, "capacity": 5 })
    );
}

#[tokio::test]
async fn user_deleted_event_soft_deletes_their_rsvps() {
    let site = site("user_deleted").await;
    let rt = runtime(&[("events", manifest("events"))]);
    let ev = event(&site.state, &site.admin, "Meetup", None).await;
    let carol = user(&site.state, "carol@example.com", Role::Author).await;
    let dave = user(&site.state, "dave@example.com", Role::Author).await;
    for u in [carol, dave] {
        command(
            &rt,
            &site.state,
            "events",
            "events.rsvp@1",
            json!({ "event_id": ev }),
            Some(u),
        )
        .await;
    }
    let mut inv = invocation(
        "events",
        InvocationKind::Event,
        "user.deleted@1",
        encode(&json!({ "user_id": carol.id })),
        None,
    );
    inv.key = Some(uuid::Uuid::now_v7().to_string());
    let out = rt.invoke(&site.state, inv).await.unwrap();
    assert!(matches!(out, Outcome::Ok(_)), "{out:?}");
    assert_eq!(
        count(
            &site.state,
            "SELECT count(*) FROM obj_events_rsvp WHERE deleted_at IS NULL"
        )
        .await,
        1
    );
    // Soft-deleted, not removed: the record is still there for the audit trail.
    assert_eq!(
        count(&site.state, "SELECT count(*) FROM obj_events_rsvp").await,
        2
    );
}

#[tokio::test]
async fn the_runtime_reports_its_manifests_and_unknown_modules() {
    let site = site("runtime_manifests").await;
    let rt = runtime(&[
        ("events", manifest("events")),
        ("hostile", manifest("hostile")),
    ]);
    let ids: Vec<String> = rt.manifests().into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["events", "hostile"]);
    let err = rt
        .invoke(
            &site.state,
            invocation("nope", InvocationKind::Command, "nope.x@1", vec![], None),
        )
        .await
        .expect_err("unknown module");
    assert_eq!(err.code, "module_not_loaded");
}

#[tokio::test]
async fn deleting_a_published_item_needs_the_publish_grant() {
    let site = site("delete_published").await;
    let rt = runtime(&[("hostile", manifest("hostile"))]);
    let ev = event(&site.state, &site.admin, "Live", None).await;
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.delete-event@1",
        json!({ "id": ev }),
        None,
    )
    .await;
    assert_eq!(guest_error(&out), "forbidden");
    assert_eq!(
        count(
            &site.state,
            "SELECT count(*) FROM obj_events_event WHERE status = 'published'"
        )
        .await,
        1
    );
    // A draft is fine to delete with `rw`: it goes to the trash.
    let mut input = serde_json::Map::new();
    input.insert("title".into(), json!("Draft"));
    input.insert("starts_at".into(), json!("2027-01-15T09:30:00Z"));
    let draft = cms_core::objects::create(&site.state, &site.admin, "events.event", &input)
        .await
        .unwrap();
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.delete-event@1",
        json!({ "id": draft["id"] }),
        None,
    )
    .await;
    assert!(matches!(out, Outcome::Ok(_)), "{out:?}");
    assert_eq!(
        count(
            &site.state,
            "SELECT count(*) FROM obj_events_event WHERE status = 'trash'"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn delete_where_refuses_if_any_match_is_published() {
    let site = site("delete_where_published").await;
    let rt = runtime(&[("hostile", manifest("hostile"))]);
    event(&site.state, &site.admin, "Same", None).await;
    let mut input = serde_json::Map::new();
    input.insert("title".into(), json!("Same"));
    input.insert("starts_at".into(), json!("2027-01-15T09:30:00Z"));
    cms_core::objects::create(&site.state, &site.admin, "events.event", &input)
        .await
        .unwrap();
    let out = command(
        &rt,
        &site.state,
        "hostile",
        "hostile.delete-titled@1",
        json!({ "text": "Same" }),
        None,
    )
    .await;
    assert_eq!(guest_error(&out), "forbidden");
    // All or nothing: the draft wasn't trashed either.
    assert_eq!(
        count(
            &site.state,
            "SELECT count(*) FROM obj_events_event WHERE status = 'trash'"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn a_keyed_command_records_its_result_in_the_same_transaction() {
    let site = site("idempotency_row").await;
    let rt = runtime(&[("events", manifest("events"))]);
    let ev = event(&site.state, &site.admin, "Meetup", None).await;
    let erin = user(&site.state, "erin@example.com", Role::Author).await;
    let mut inv = invocation(
        "events",
        InvocationKind::Command,
        "events.rsvp@1",
        cms_sdk::types::encode_json(&json!({ "event_id": ev })),
        Some(erin),
    );
    inv.key = Some("key-1".into());
    let out = rt.invoke(&site.state, inv).await.unwrap();
    let Outcome::Ok(bytes) = out else {
        panic!("{out:?}")
    };
    let (status, response): (i32, Value) = sqlx::query_as(
        "SELECT status, response FROM command_idempotency WHERE command = 'events.rsvp@1' AND key = 'key-1' AND caller = $1",
    )
    .bind(erin.id.to_string())
    .fetch_one(&site.state.pool)
    .await
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(response, decode::<Value>(&bytes));
}

#[cfg(not(feature = "wit-v2-preview"))]
#[test]
fn a_production_host_runs_only_cms1() {
    // `cms@2` exists only as the simulated preview (E09-13).
    let mut m = manifest("hostile");
    m.contract = "cms@2".into();
    let rt = runtime(&[]);
    let Err(e) = LoadedModule::load(rt.engine(), m, &wasm("hostile"), None) else {
        panic!("cms@2 must not load");
    };
    assert!(e.to_string().contains("isn't supported"), "{e}");
    assert_eq!(
        cms_core::extension::registry::SUPPORTED_CONTRACTS,
        ["cms@1"]
    );
}
