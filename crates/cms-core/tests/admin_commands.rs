//! E07-04: module commands as admin actions. `GET /api/v1/commands` lists only
//! what the caller's role may run, with the declared input form and the
//! screens each command belongs on; the API refuses the rest.

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use cms_core::AppState;
use cms_core::auth::Role;
use cms_core::extension::codec::json_to_cbor;
use cms_core::extension::{Invocation, Manifest, ModuleRuntime, Outcome, RuntimeFuture};
use common::setup;
use serde_json::{Value, json};

const EVENTS: &str = r#"
id = "events"
version = "1.0.0"
contract = "cms@1"
license = "Apache-2.0"
capabilities = ["objects:events.*:rw"]
provides = { object_types = ["events.event"], commands = ["events.rsvp@1", "events.close@1", "events.digest@1"] }

[commands."events.rsvp@1"]
permission = "authenticated"
label = "RSVP"
errors = ["event_full"]
[commands."events.rsvp@1".fields]
event_id = { type = "ref", to = "events.event", required = true, label = "Event" }
guests = { type = "int", min = 0, max = 4 }

[commands."events.close@1"]
permission = "events.manage"
label = "Close registrations"
destructive = true
[commands."events.close@1".fields]
event_id = { type = "ref", to = "events.event", required = true }

[commands."events.digest@1"]
permission = "admin"
[commands."events.digest@1".fields]
period = { type = "enum", options = ["week", "month"] }
"#;

struct Fake(Vec<Manifest>);

impl ModuleRuntime for Fake {
    fn manifests(&self) -> Vec<Manifest> {
        self.0.clone()
    }

    fn invoke<'a>(
        &'a self,
        _state: &'a AppState,
        _inv: Invocation,
    ) -> RuntimeFuture<'a, cms_core::ApiResult<Outcome>> {
        Box::pin(async move { Ok(Outcome::Ok(json_to_cbor(&json!({ "ok": true })))) })
    }
}

fn names(v: &Value) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn actions_are_listed_per_role_and_type_and_the_api_agrees() {
    let t = setup("admin_commands").await;
    t.state
        .install_runtime(Arc::new(Fake(vec![Manifest::parse(EVENTS).unwrap()])))
        .expect("fixture registry is valid");
    t.user("author@example.com", Role::Author).await;
    t.user("editor@example.com", Role::Editor).await;
    let author = t.login("author@example.com").await;
    let editor = t.login("editor@example.com").await;
    let admin = t.admin().await;

    let res = t.call(Method::GET, "/api/v1/commands", None, None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    // An author sees RSVP only; an editor also the events.manage command;
    // an admin everything.
    let res = t
        .call(
            Method::GET,
            "/api/v1/commands?type=events.event",
            Some(&author),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let body = res.json();
    assert_eq!(names(&body), ["events.rsvp@1"]);
    let rsvp = &body["items"][0];
    assert_eq!(rsvp["label"], "RSVP");
    assert_eq!(rsvp["target_field"], "event_id");
    assert_eq!(rsvp["fields"][0]["name"], "event_id");
    assert_eq!(rsvp["fields"][0]["to"], "events.event");
    assert_eq!(rsvp["fields"][0]["required"], true);
    assert_eq!(rsvp["fields"][1]["name"], "guests");
    assert_eq!(rsvp["fields"][1]["max"], 4);

    let res = t
        .call(
            Method::GET,
            "/api/v1/commands?type=events.event",
            Some(&editor),
            None,
        )
        .await;
    assert_eq!(names(&res.json()), ["events.close@1", "events.rsvp@1"]);
    assert_eq!(res.json()["items"][0]["destructive"], true);

    // Without a ref field, a command belongs to its module's types.
    let res = t
        .call(
            Method::GET,
            "/api/v1/commands?type=events.event",
            Some(&admin),
            None,
        )
        .await;
    let body = res.json();
    assert_eq!(
        names(&body),
        ["events.close@1", "events.digest@1", "events.rsvp@1"]
    );
    assert_eq!(body["items"][1]["label"], "events.digest@1");
    assert_eq!(body["items"][1]["target_field"], Value::Null);
    assert_eq!(
        body["items"][1]["fields"][0]["options"],
        json!(["week", "month"])
    );

    // Other types' screens get none of them.
    let res = t
        .call(
            Method::GET,
            "/api/v1/commands?type=core.page",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(names(&res.json()), Vec::<String>::new());

    // The API refuses what the list hides.
    let res = t
        .call(
            Method::POST,
            "/api/v1/commands/events.close@1",
            Some(&author),
            Some(json!({ "event_id": "0199e0a4-0000-7000-8000-000000000001" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.text());
    let res = t
        .call(
            Method::POST,
            "/api/v1/commands/events.close@1",
            Some(&editor),
            Some(json!({ "event_id": "0199e0a4-0000-7000-8000-000000000001" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    // registry.json carries the form, so the agent and MCP see it too.
    let res = t
        .call(Method::GET, "/api/v1/registry", Some(&admin), None)
        .await;
    let reg = res.json();
    assert_eq!(reg["contracts"]["events.rsvp@1"]["label"], "RSVP");
    assert_eq!(
        reg["contracts"]["events.rsvp@1"]["input_fields"]["event_id"]["type"],
        "ref"
    );
    assert!(reg["contracts"]["events.digest@1"].get("label").is_none());
}

#[test]
fn bad_input_fields_fail_the_registry_build() {
    use cms_core::extension::Registry;
    use cms_core::extension::registry::CoreContracts;
    let core = CoreContracts::for_types(&cms_core::types::TypeRegistry::default());
    for (bad, needle) in [
        ("event_id = { type = \"ref\" }", "a ref field needs `to`"),
        ("event_id = { type = \"colour\" }", "unknown type colour"),
        (
            "kind = { type = \"enum\" }",
            "an enum field needs `options`",
        ),
        ("\"Event-Id\" = { type = \"text\" }", "the name must match"),
    ] {
        let text = EVENTS.replace(
            "event_id = { type = \"ref\", to = \"events.event\", required = true, label = \"Event\" }",
            bad,
        );
        let errors = Registry::build(&core, &[Manifest::parse(&text).unwrap()]).unwrap_err();
        let all: Vec<String> = errors.iter().map(ToString::to_string).collect();
        assert!(all.iter().any(|e| e.contains(needle)), "{bad}: {all:?}");
    }
}
