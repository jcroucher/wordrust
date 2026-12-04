//! E00-07: schema diff + expand-only classifier over the fixture matrix, and every
//! non-rejected migration applied to a populated table on Postgres.
mod common;

use cms_schema::diff::{MigrationClass, diff};
use cms_schema::{ddl, ddl::Step, load};
use toml::{Table, Value};

fn base() -> Table {
    let text = std::fs::read_to_string(common::fixtures().join("v1/events/event.toml")).unwrap();
    toml::from_str(&text).unwrap()
}

fn fields(t: &mut Table) -> &mut Table {
    t.get_mut("fields").unwrap().as_table_mut().unwrap()
}

fn field<'a>(t: &'a mut Table, name: &str) -> &'a mut Table {
    fields(t).get_mut(name).unwrap().as_table_mut().unwrap()
}

fn inline(s: &str) -> Value {
    let t: Table = toml::from_str(&format!("v = {s}")).unwrap();
    t["v"].clone()
}

type Case = (&'static str, MigrationClass, fn(&mut Table));

fn matrix() -> Vec<Case> {
    use MigrationClass::*;
    vec![
        ("add optional field", Additive, |t| {
            fields(t).insert(
                "ticket_url".into(),
                inline(r#"{ type = "url", schemes = ["https"] }"#),
            );
        }),
        ("add required field with constant default", Additive, |t| {
            fields(t).insert(
                "featured".into(),
                inline(r#"{ type = "int", required = true, default = 0 }"#),
            );
        }),
        ("add required field without default", Destructive, |t| {
            fields(t).insert(
                "organiser".into(),
                inline(r#"{ type = "text", required = true }"#),
            );
        }),
        ("add index on a field", Additive, |t| {
            field(t, "capacity").insert("index".into(), Value::Boolean(true));
        }),
        ("add composite index", Additive, |t| {
            let idx = t.get_mut("indexes").unwrap().as_array_mut().unwrap();
            idx.push(inline(r#"["venue", "starts_at"]"#));
        }),
        ("rename via renamed_from", Backfill, |t| {
            let mut cap = fields(t).remove("capacity").unwrap();
            cap.as_table_mut()
                .unwrap()
                .insert("renamed_from".into(), Value::String("capacity".into()));
            fields(t).insert("max_attendees".into(), cap);
            t.insert(
                "aliases".into(),
                inline(r#"{ capacity = "max_attendees" }"#),
            );
        }),
        (
            "rename without renamed_from (= drop + add)",
            Destructive,
            |t| {
                let cap = fields(t).remove("capacity").unwrap();
                fields(t).insert("max_attendees".into(), cap);
            },
        ),
        ("change field type", Destructive, |t| {
            field(t, "capacity").insert("type".into(), Value::String("text".into()));
            field(t, "capacity").remove("min");
        }),
        ("drop field", Destructive, |t| {
            fields(t).remove("ends_at");
        }),
        ("deprecate field (the expand-only drop)", Additive, |t| {
            field(t, "ends_at").insert("deprecated".into(), Value::Boolean(true));
            field(t, "ends_at").insert("hidden".into(), Value::Boolean(true));
        }),
        ("add FK (new ref field)", Additive, |t| {
            fields(t).insert(
                "backup_venue".into(),
                inline(r#"{ type = "ref", to = "events.venue", on_delete = "set_null" }"#),
            );
        }),
        ("change on_delete", Backfill, |t| {
            field(t, "venue").insert("on_delete".into(), Value::String("set_null".into()));
        }),
        ("widen text max", Additive, |t| {
            field(t, "title").insert("max".into(), Value::Integer(300));
        }),
        ("narrow text max", Destructive, |t| {
            field(t, "title").insert("max".into(), Value::Integer(100));
        }),
        ("make optional field required", Backfill, |t| {
            field(t, "capacity").insert("required".into(), Value::Boolean(true));
        }),
        ("make required field optional", Additive, |t| {
            field(t, "starts_at").insert("required".into(), Value::Boolean(false));
        }),
        ("add unique on existing field", Backfill, |t| {
            field(t, "capacity").insert("unique".into(), Value::Boolean(true));
        }),
        ("mark field pii", Metadata, |t| {
            field(t, "capacity").insert("pii".into(), Value::Boolean(true));
        }),
        ("add terms field", Metadata, |t| {
            fields(t).insert(
                "topics".into(),
                inline(r#"{ type = "terms", taxonomy = "core.tag" }"#),
            );
        }),
        ("add json field", Metadata, |t| {
            fields(t).insert("meta".into(), inline(r#"{ type = "json" }"#));
        }),
        ("change class", Destructive, |t| {
            t.insert("class".into(), Value::String("record".into()));
            t.remove("routes");
        }),
    ]
}

fn v2(f: fn(&mut Table)) -> String {
    let mut t = base();
    f(&mut t);
    t.insert("version".into(), Value::Integer(4));
    toml::to_string(&t).unwrap()
}

#[test]
fn classifier_matrix_is_100_percent() {
    let old = load::parse(
        "event.toml",
        &std::fs::read_to_string(common::fixtures().join("v1/events/event.toml")).unwrap(),
    )
    .unwrap();
    let mut wrong = Vec::new();
    let cases = matrix();
    for (what, expected, f) in &cases {
        let new = load::parse(what, &v2(*f)).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        let m = diff(&old, &new).unwrap();
        let reasons: Vec<String> = m
            .changes
            .iter()
            .map(|c| format!("[{}] {}", c.class, c.what))
            .collect();
        println!(
            "{:<44} -> {:<11} {}",
            what,
            m.class.to_string(),
            reasons.join("; ")
        );
        if m.class != *expected {
            wrong.push(format!(
                "{what}: expected {expected}, got {} ({reasons:?})",
                m.class
            ));
        }
        assert_eq!(
            m.class == MigrationClass::Destructive,
            !m.rejected().is_empty(),
            "{what}"
        );
        for r in m.rejected() {
            assert!(r.reason.is_some(), "{what}: rejection needs a reason");
        }
    }
    println!(
        "{}/{} classified as expected",
        cases.len() - wrong.len(),
        cases.len()
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn version_must_increase_by_one() {
    let old = load::parse(
        "e",
        &std::fs::read_to_string(common::fixtures().join("v1/events/event.toml")).unwrap(),
    )
    .unwrap();
    let mut same = old.clone();
    same.fields.shift_remove("extra");
    assert!(diff(&old, &same).is_err());
}

#[test]
fn every_allowed_migration_applies_to_a_populated_table() {
    let mut c = common::db();
    let old = load::parse(
        "e",
        &std::fs::read_to_string(common::fixtures().join("v1/events/event.toml")).unwrap(),
    )
    .unwrap();
    let set = load::load_dir(&common::fixtures().join("v1")).unwrap();
    for (i, (what, _, f)) in matrix().into_iter().enumerate() {
        let new = load::parse(what, &v2(f)).unwrap();
        let m = diff(&old, &new).unwrap();
        if m.class == MigrationClass::Destructive {
            continue;
        }
        let schema = format!("s2_mig_{i}");
        common::fresh_schema(&mut c, &schema);
        c.batch_execute(ddl::CORE_BOOTSTRAP).unwrap();
        for t in &set.types {
            for s in ddl::create_type(t) {
                c.batch_execute(s.sql()).unwrap();
            }
        }
        c.batch_execute(
            "INSERT INTO obj_events_venue (id, translation_group, name) VALUES ('00000000-0000-7000-8000-0000000000a1', '00000000-0000-7000-8000-0000000000a1', 'Hall');
             INSERT INTO obj_events_event (id, translation_group, title, slug, starts_at, capacity, venue_id)
               SELECT gen_random_uuid(), gen_random_uuid(), 'Event ' || g, 'event-' || g, now(), g, '00000000-0000-7000-8000-0000000000a1'
               FROM generate_series(1, 500) g;",
        )
        .unwrap();
        // Transactional steps in one transaction; concurrent steps alone; backfills batched.
        let steps = m.steps();
        let mut tx = c.transaction().unwrap();
        tx.batch_execute("SET LOCAL lock_timeout = '2s'").unwrap();
        for s in steps.iter().filter(|s| matches!(s, Step::Tx(_))) {
            tx.batch_execute(s.sql())
                .unwrap_or_else(|e| panic!("{what}: {e}\n{}", s.sql()));
        }
        tx.commit().unwrap();
        for s in &steps {
            match s {
                Step::Concurrent(sql) => c
                    .batch_execute(sql)
                    .unwrap_or_else(|e| panic!("{what}: {e}\n{sql}")),
                Step::Backfill(sql) if sql.contains("$1") => {
                    let mut last = "00000000-0000-0000-0000-000000000000".to_string();
                    loop {
                        let rows = c
                            .query(sql.as_str(), &[&last.parse::<Uuid>().unwrap(), &200i64])
                            .unwrap();
                        if rows.is_empty() {
                            break;
                        }
                        let ids: Vec<Uuid> = rows.iter().map(|r| r.get(0)).collect();
                        last = ids.iter().max().unwrap().to_string();
                    }
                }
                Step::Backfill(sql) => {
                    // "make required": fill NULLs first (none exist in the fixture data), then validate.
                    let validate: String = sql
                        .lines()
                        .filter(|l| !l.starts_with("--"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    c.batch_execute(&validate)
                        .unwrap_or_else(|e| panic!("{what}: {e}\n{validate}"));
                }
                // Post steps run after every concurrent step (steps() orders them so).
                Step::Post(sql) => c
                    .batch_execute(sql)
                    .unwrap_or_else(|e| panic!("{what}: {e}\n{sql}")),
                Step::Tx(_) => {}
            }
        }
        println!("applied: {what} ({} steps)", steps.len());
        if what.starts_with("rename via") {
            let n: i64 = c
                .query_one(
                    "SELECT count(*) FROM obj_events_event WHERE max_attendees = capacity",
                    &[],
                )
                .unwrap()
                .get(0);
            assert_eq!(n, 500, "backfill copied every row");
        }
    }
}

type Uuid = UuidText;

/// Minimal uuid <-> postgres binding without pulling the uuid crate's postgres feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct UuidText([u8; 16]);

impl std::str::FromStr for UuidText {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        let hex: String = s.chars().filter(|c| *c != '-').collect();
        let mut b = [0u8; 16];
        for i in 0..16 {
            b[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| ())?;
        }
        Ok(Self(b))
    }
}

impl std::fmt::Display for UuidText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let h: String = self.0.iter().map(|b| format!("{b:02x}")).collect();
        write!(
            f,
            "{}-{}-{}-{}-{}",
            &h[0..8],
            &h[8..12],
            &h[12..16],
            &h[16..20],
            &h[20..32]
        )
    }
}

impl<'a> postgres::types::FromSql<'a> for UuidText {
    fn from_sql(
        _: &postgres::types::Type,
        raw: &'a [u8],
    ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self(raw.try_into()?))
    }
    postgres::types::accepts!(UUID);
}

impl postgres::types::ToSql for UuidText {
    fn to_sql(
        &self,
        _: &postgres::types::Type,
        out: &mut postgres::types::private::BytesMut,
    ) -> Result<postgres::types::IsNull, Box<dyn std::error::Error + Sync + Send>> {
        out.extend_from_slice(&self.0);
        Ok(postgres::types::IsNull::No)
    }
    postgres::types::accepts!(UUID);
    postgres::types::to_sql_checked!();
}
