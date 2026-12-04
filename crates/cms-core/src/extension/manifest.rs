//! `module.toml`: the module manifest (extension-api §5).
//!
//! Parsing is strict (`deny_unknown_fields`) so a typo in a capability or a
//! contract name fails the registry build instead of being silently ignored.
//! Validation beyond the shape (capability grammar, single ownership of
//! contracts, ordering cycles) lives in the registry builder.

use std::collections::BTreeMap;

use indexmap::IndexMap;

use serde::{Deserialize, Serialize};

pub use super::contracts::Deprecation;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// `[a-z][a-z0-9_]*`; also the namespace for the module's types and contracts.
    pub id: String,
    /// SemVer of the module.
    pub version: String,
    /// Host contract major, e.g. `"cms@1"` (ADR-012).
    pub contract: String,
    /// SPDX licence id.
    pub license: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub requires: Requires,
    /// Capability strings (extension-api §4), e.g. `objects:events.*:rw`, `jobs`, `email:send`.
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub provides: Provides,
    #[serde(default)]
    pub subscribes: Subscribes,
    #[serde(default)]
    pub commands: BTreeMap<String, CommandSpec>,
    #[serde(default)]
    pub queries: BTreeMap<String, QuerySpec>,
    /// Versioning of the events in `provides.events` (E08-10: `minor` and
    /// `deprecated`); optional.
    #[serde(default)]
    pub events: BTreeMap<String, EventSpec>,
    #[serde(default)]
    pub jobs: BTreeMap<String, JobSpec>,
    #[serde(default)]
    pub admin: Option<toml::Value>,
    #[serde(default)]
    pub theme: Option<toml::Value>,
    #[serde(default)]
    pub settings: BTreeMap<String, toml::Value>,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub origin: Option<Origin>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requires {
    #[serde(default)]
    pub core: Option<String>,
    #[serde(default)]
    pub modules: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provides {
    #[serde(default)]
    pub object_types: Vec<String>,
    #[serde(default)]
    pub commands: Vec<String>,
    #[serde(default)]
    pub queries: Vec<String>,
    #[serde(default)]
    pub events: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscribes {
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default)]
    pub interceptors: Vec<Subscription>,
    #[serde(default)]
    pub filters: Vec<Subscription>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscription {
    pub name: String,
    #[serde(default)]
    pub before: Vec<String>,
    #[serde(default)]
    pub after: Vec<String>,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default)]
    pub fail_closed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSpec {
    /// `public`, `authenticated`, or a permission name like `events.manage`.
    pub permission: String,
    #[serde(default)]
    pub input: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub destructive: bool,
    /// Additions since `@major` (E08-10): each added optional field bumps it.
    #[serde(default)]
    pub minor: u32,
    #[serde(default)]
    pub deprecated: Option<Deprecation>,
    /// The action's name in the admin (default: the contract name).
    #[serde(default)]
    pub label: Option<String>,
    /// The input form for the admin (E07-04), in field order. A `ref` field
    /// puts the action on its target type's screens.
    #[serde(default)]
    pub fields: IndexMap<String, InputField>,
}

/// One field of a command's input form. `type` is one of [`INPUT_TYPES`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputField {
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub help: Option<String>,
    /// `ref`: the target object type.
    #[serde(default)]
    pub to: Option<String>,
    /// `enum`: the allowed values.
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub min: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
}

/// Field types a command input form supports.
pub const INPUT_TYPES: [&str; 11] = [
    "text", "textarea", "int", "bool", "date", "datetime", "enum", "email", "url", "uuid", "ref",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuerySpec {
    pub permission: String,
    #[serde(default)]
    pub input: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub cache: Option<toml::Value>,
    #[serde(default)]
    pub minor: u32,
    #[serde(default)]
    pub deprecated: Option<Deprecation>,
}

/// `[events."<name>"]`: an emitted event's versioning.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventSpec {
    #[serde(default)]
    pub minor: u32,
    #[serde(default)]
    pub deprecated: Option<Deprecation>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobSpec {
    #[serde(default)]
    pub max_attempts: Option<u32>,
    #[serde(default)]
    pub cron: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    #[serde(default)]
    pub memory_mib: Option<u32>,
    #[serde(default)]
    pub command_deadline_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    /// `ai`, `human`, `import`, `eject`, or `wp-conversion` (a WordPress
    /// plugin converted, M8).
    pub kind: String,
    #[serde(default)]
    pub change_request: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// `wp-conversion`: `source-informed` or `spec-only` (the licensing
    /// gate's decision, `docs/migration/plugins.md` §4).
    #[serde(default)]
    pub mode: Option<String>,
    /// `wp-conversion`, source-informed: credit to the plugin's authors.
    #[serde(default)]
    pub attribution: Option<String>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENTS: &str = r#"
id = "events"
version = "1.4.0"
contract = "cms@1"
license = "Apache-2.0"
capabilities = ["objects:events.*:rw", "jobs"]
provides = { object_types = ["events.event", "events.rsvp"], commands = ["events.rsvp@1"] }
subscribes = { events = ["user.deleted@1"] }

[commands."events.rsvp@1"]
permission = "authenticated"
errors = ["not_found", "event_full"]

[jobs]
"events.send-confirmation" = { max_attempts = 5 }
"#;

    #[test]
    fn parses_the_documented_shape() {
        let m = Manifest::parse(EVENTS).expect("parses");
        assert_eq!(m.id, "events");
        assert_eq!(m.provides.commands, ["events.rsvp@1"]);
        assert_eq!(
            m.commands["events.rsvp@1"].errors,
            ["not_found", "event_full"]
        );
        assert_eq!(m.jobs["events.send-confirmation"].max_attempts, Some(5));
    }

    #[test]
    fn parses_command_input_fields_in_order() {
        let text = EVENTS.replace(
            "errors = [\"not_found\", \"event_full\"]",
            "errors = [\"not_found\", \"event_full\"]\nlabel = \"RSVP\"\n[commands.\"events.rsvp@1\".fields]\nevent_id = { type = \"ref\", to = \"events.event\", required = true }\nguests = { type = \"int\", min = 0, max = 4 }",
        );
        let m = Manifest::parse(&text).expect("parses");
        let c = &m.commands["events.rsvp@1"];
        assert_eq!(c.label.as_deref(), Some("RSVP"));
        let names: Vec<&str> = c.fields.keys().map(String::as_str).collect();
        assert_eq!(names, ["event_id", "guests"]);
        assert_eq!(c.fields["event_id"].to.as_deref(), Some("events.event"));
        assert_eq!(c.fields["guests"].max, Some(4));
    }

    #[test]
    fn rejects_unknown_keys() {
        let bad = EVENTS.replace("capabilities", "capabilites");
        assert!(Manifest::parse(&bad).is_err());
    }
}
