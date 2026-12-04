//! E00-06: loader errors, DDL snapshots, and DDL applied to Postgres 17.
mod common;

use cms_schema::{ddl, load};

#[test]
fn fixtures_load_in_dependency_order() {
    let set = load::load_dir(&common::fixtures().join("v1")).unwrap();
    let ids: Vec<&str> = set.types.iter().map(|t| t.id.as_str()).collect();
    let pos = |id| ids.iter().position(|x| *x == id).unwrap();
    assert!(pos("events.venue") < pos("events.event"));
    assert!(pos("events.event") < pos("events.rsvp"));
}

#[test]
fn ddl_snapshots() {
    let set = load::load_dir(&common::fixtures().join("v1")).unwrap();
    for t in &set.types {
        insta::assert_snapshot!(t.id.clone(), ddl::render(&ddl::create_type(t)));
    }
}

#[test]
fn ddl_applies_on_postgres_and_enforces_constraints() {
    let mut c = common::db();
    common::fresh_schema(&mut c, "s2_apply");
    let version: String = c.query_one("SHOW server_version", &[]).unwrap().get(0);
    println!("postgres {version}");
    c.batch_execute(ddl::CORE_BOOTSTRAP).unwrap();
    let set = load::load_dir(&common::fixtures().join("v1")).unwrap();
    let mut tx = c.transaction().unwrap();
    for t in &set.types {
        for step in ddl::create_type(t) {
            tx.batch_execute(step.sql())
                .unwrap_or_else(|e| panic!("{}: {e}\n{}", t.id, step.sql()));
        }
    }
    tx.commit().unwrap();

    // Happy path insert + search.
    c.batch_execute(
        "INSERT INTO users VALUES ('00000000-0000-7000-8000-000000000001', 'a@example.com');
         INSERT INTO obj_events_venue (id, translation_group, name) VALUES
           ('00000000-0000-7000-8000-0000000000a1', '00000000-0000-7000-8000-0000000000a1', 'Town Hall');
         INSERT INTO obj_events_event (id, translation_group, title, slug, starts_at, ends_at, venue_id, capacity)
           VALUES ('00000000-0000-7000-8000-0000000000e1', '00000000-0000-7000-8000-0000000000e1',
                   'Rust meetup', 'rust-meetup', '2026-11-01T18:00Z', '2026-11-01T20:00Z',
                   '00000000-0000-7000-8000-0000000000a1', 2);",
    )
    .unwrap();
    let hits: i64 = c
        .query_one("SELECT count(*) FROM obj_events_event WHERE search @@ websearch_to_tsquery('simple', 'meetup')", &[])
        .unwrap()
        .get(0);
    assert_eq!(hits, 1);

    // Each constraint the schema declares is enforced by the database.
    let violations = [
        ("rules gte:starts_at", "UPDATE obj_events_event SET ends_at = '2026-10-01T00:00Z'"),
        ("capacity min 0", "UPDATE obj_events_event SET capacity = -1"),
        ("title max 200", "UPDATE obj_events_event SET title = repeat('x', 201)"),
        ("slug pattern", "UPDATE obj_events_event SET slug = 'Not A Slug'"),
        ("enum options", "UPDATE obj_events_venue SET kind = 'underwater'"),
        ("url schemes", "UPDATE obj_events_venue SET website = 'http://insecure.example'"),
        ("ref on_delete restrict", "DELETE FROM obj_events_venue"),
        (
            "unique (locale, slug)",
            "INSERT INTO obj_events_event (id, translation_group, title, slug, starts_at)
             VALUES ('00000000-0000-7000-8000-0000000000e2', '00000000-0000-7000-8000-0000000000e2', 'Dup', 'rust-meetup', now())",
        ),
    ];
    for (what, sql) in violations {
        let r = c.batch_execute(sql);
        assert!(r.is_err(), "{what} was not enforced: {sql}");
    }

    // Soft-deleted RSVPs don't block a new RSVP by the same user.
    c.batch_execute(
        "INSERT INTO obj_events_rsvp (id, event_id, user_id) VALUES
           ('00000000-0000-7000-8000-0000000000r1', '00000000-0000-7000-8000-0000000000e1', '00000000-0000-7000-8000-000000000001');",
    )
    .unwrap_err(); // 'r1' isn't a valid uuid: sanity check that errors surface
    c.batch_execute(
        "INSERT INTO obj_events_rsvp (id, event_id, user_id) VALUES
           ('00000000-0000-7000-8000-0000000000f1', '00000000-0000-7000-8000-0000000000e1', '00000000-0000-7000-8000-000000000001');",
    )
    .unwrap();
    assert!(c
        .batch_execute(
            "INSERT INTO obj_events_rsvp (id, event_id, user_id) VALUES
               ('00000000-0000-7000-8000-0000000000f2', '00000000-0000-7000-8000-0000000000e1', '00000000-0000-7000-8000-000000000001');"
        )
        .is_err());
    c.batch_execute(
        "UPDATE obj_events_rsvp SET deleted_at = now();
         INSERT INTO obj_events_rsvp (id, event_id, user_id) VALUES
           ('00000000-0000-7000-8000-0000000000f3', '00000000-0000-7000-8000-0000000000e1', '00000000-0000-7000-8000-000000000001');",
    )
    .unwrap();
}

#[test]
fn invalid_schemas_fail_with_path_qualified_errors() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "unknown field type",
            r#"id = "events.x"
version = 1
class = "editorial"
label = { one = "X", many = "Xs" }
permissions = { read = "public", write = "x" }
[fields]
when = { type = "datetimez" }"#,
            "/fields/when/type",
        ),
        (
            "missing id",
            r#"version = 1
class = "editorial"
label = { one = "X", many = "Xs" }
permissions = { read = "public", write = "x" }
[fields]
title = { type = "text" }"#,
            "/",
        ),
        (
            "option not valid for the type",
            r#"id = "events.x"
version = 1
class = "editorial"
label = { one = "X", many = "Xs" }
permissions = { read = "public", write = "x" }
[fields]
title = { type = "text", to = "events.y" }"#,
            "/fields/title",
        ),
        (
            "system column used as a field name",
            r#"id = "events.x"
version = 1
class = "editorial"
label = { one = "X", many = "Xs" }
permissions = { read = "public", write = "x" }
[fields]
status = { type = "text" }"#,
            "/fields/status",
        ),
        (
            "rule names an unknown field",
            r#"id = "events.x"
version = 1
class = "editorial"
label = { one = "X", many = "Xs" }
permissions = { read = "public", write = "x" }
[fields]
ends = { type = "datetime", rules = ["gte:start"] }"#,
            "/fields/ends/rules/0",
        ),
        (
            "routes on a record type",
            r#"id = "events.x"
version = 1
class = "record"
label = { one = "X", many = "Xs" }
permissions = { read = "public", write = "x" }
routes = { public = "/x/{id}" }
[fields]
n = { type = "int" }"#,
            "/routes",
        ),
    ];
    for (what, text, path) in cases {
        let errs = load::parse("x.toml", text).expect_err(what);
        let shown: Vec<String> = errs.iter().map(|e| e.to_string()).collect();
        println!("{what}:\n  {}", shown.join("\n  "));
        assert!(
            errs.iter()
                .any(|e| e.path == *path || (*path == "/" && e.path.is_empty())),
            "{what}: expected path {path}, got {shown:?}"
        );
    }

    // Cross-type: a ref to a missing type names the file and field.
    let bad = load::load_set(&[(
        "events/a.toml".into(),
        r#"id = "events.a"
version = 1
class = "editorial"
label = { one = "A", many = "As" }
permissions = { read = "public", write = "x" }
[fields]
venue = { type = "ref", to = "events.nope" }"#
            .into(),
    )])
    .unwrap_err();
    assert_eq!(
        bad[0].to_string(),
        "events/a.toml: /fields/venue/to: unknown type `events.nope`"
    );
}
