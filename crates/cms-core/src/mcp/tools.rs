//! MCP tools generated from the active release (E13-02).
//!
//! - Every content type gets `<type>_list`, `_get`, `_create`, `_update` and
//!   `_trash`; editorial types also get `_publish`. Input schemas come from the
//!   type's fields.
//! - Every registry command becomes `<name>` and every query `<name>`, with
//!   dots, dashes and `@` mapped to underscores (`events.rsvp@1` →
//!   `events_rsvp_v1`; S3 decided tool names use underscores).
//! - Deploy, approval, release, rollback, user and token operations never
//!   become tools, even if a module declared a contract with such a name
//!   ([`is_reserved`]). Approvals happen only in a stepped-up human session
//!   (PLAN C11).
//!
//! Each tool needs one [`Scope`]; on top of that, the token's effective role
//! goes through the same checks REST uses (`Role::can_create`/`can_edit` in
//! the objects service, `Permission` for contracts).

use std::collections::BTreeSet;
use std::sync::Arc;

use cms_schema::model::{Class, Field, FieldType, ObjectType};
use rmcp::model::{Tool, ToolAnnotations};
use serde_json::{Map, Value, json};

use super::tokens::{Principal, Scope};
use crate::extension::permission::Permission;
use crate::state::AppState;

/// What a tool does when called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    List(String),
    Get(String),
    Create(String),
    Update(String),
    Publish(String),
    Trash(String),
    Command(String),
    Query(String),
    /// The email delivery log, status only (E09b-04).
    EmailDeliveries,
    /// Start a change request for the AI builder (E13-05).
    CreateChangeRequest,
}

/// One generated tool.
#[derive(Debug, Clone)]
pub struct ToolDef {
    pub tool: Tool,
    pub action: Action,
    pub scope: Scope,
    /// The contract `permission`, for commands and queries.
    pub permission: Option<String>,
}

impl ToolDef {
    pub fn name(&self) -> &str {
        &self.tool.name
    }

    /// Whether `p` sees this tool: it has the scope, and its role passes the
    /// same check REST applies before running it.
    pub fn visible_to(&self, p: &Principal) -> bool {
        if !p.has(self.scope) {
            return false;
        }
        match &self.action {
            Action::List(_) | Action::Get(_) => true,
            Action::Create(t) | Action::Update(t) | Action::Publish(t) | Action::Trash(t) => {
                p.role.can_create(t)
            }
            // Diagnostics are an admin's: the delivery log shows every
            // message the site sent (status only, no addresses).
            Action::EmailDeliveries | Action::CreateChangeRequest => {
                p.role == crate::auth::Role::Admin
            }
            Action::Command(_) | Action::Query(_) => self
                .permission
                .as_deref()
                .is_some_and(|perm| Permission::parse(perm).check_role(Some(p.role)).is_ok()),
        }
    }
}

/// Words that never appear as a segment of a tool's contract name: the
/// operations MCP must never reach (deploy/approve/release) and user data.
const RESERVED: &[&str] = &[
    "approval",
    "approvals",
    "approve",
    "auth",
    "change_request",
    "change_requests",
    "deploy",
    "deploys",
    "mcp",
    "release",
    "releases",
    "rollback",
    "step_up",
    "token",
    "tokens",
    "user",
    "users",
];

/// Whether a contract name (e.g. `releases.approve@1`) is reserved.
pub fn is_reserved(contract: &str) -> bool {
    let base = contract.split('@').next().unwrap_or(contract);
    base.split(['.', '-', '_', '/'])
        .any(|seg| RESERVED.contains(&seg.to_ascii_lowercase().as_str()))
}

/// The MCP tool name for a contract or type id.
pub fn tool_name(contract: &str) -> String {
    let mut out = String::with_capacity(contract.len() + 2);
    for c in contract.chars() {
        match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' => out.push(c),
            '@' => out.push_str("_v"),
            _ => out.push('_'),
        }
    }
    out
}

fn schema(v: Value) -> Arc<Map<String, Value>> {
    match v {
        Value::Object(m) => Arc::new(m),
        _ => Arc::new(Map::new()),
    }
}

fn read_only() -> ToolAnnotations {
    ToolAnnotations::new()
        .read_only(true)
        .destructive(false)
        .idempotent(true)
        .open_world(false)
}

fn write(destructive: bool, idempotent: bool) -> ToolAnnotations {
    ToolAnnotations::new()
        .read_only(false)
        .destructive(destructive)
        .idempotent(idempotent)
        .open_world(false)
}

/// JSON Schema for one field's value.
fn field_schema(f: &Field) -> Value {
    let mut s = match f.ty {
        FieldType::Text | FieldType::Slug | FieldType::Email | FieldType::Url => {
            json!({ "type": "string" })
        }
        FieldType::Enum => json!({ "type": "string", "enum": f.options }),
        FieldType::Richtext => json!({
            "type": "object",
            "description": "A rich-text document (Tiptap/ProseMirror JSON), e.g. {\"type\":\"doc\",\"content\":[{\"type\":\"paragraph\",\"content\":[{\"type\":\"text\",\"text\":\"Hello\"}]}]}.",
            "properties": { "type": { "const": "doc" }, "content": { "type": "array" } },
            "required": ["type"],
        }),
        FieldType::Int => {
            let mut v = json!({ "type": "integer" });
            if let Some(min) = f.min {
                v["minimum"] = json!(min);
            }
            if let Some(max) = f.max {
                v["maximum"] = json!(max);
            }
            v
        }
        FieldType::Bool => json!({ "type": "boolean" }),
        FieldType::Date => json!({ "type": "string", "format": "date" }),
        FieldType::Datetime => json!({ "type": "string", "format": "date-time" }),
        FieldType::Uuid | FieldType::Ref | FieldType::User | FieldType::Media => {
            json!({ "type": "string", "format": "uuid" })
        }
        FieldType::Refs | FieldType::Terms => {
            json!({ "type": "array", "items": { "type": "string", "format": "uuid" } })
        }
        FieldType::Json => json!({}),
    };
    if f.ty == FieldType::Text {
        s["maxLength"] = json!(f.max.unwrap_or(255));
    }
    let mut desc = Vec::new();
    if let Some(label) = f.other.get("label").and_then(Value::as_str) {
        desc.push(label.to_string());
    }
    match f.ty {
        FieldType::Slug if f.from.is_some() => desc.push(format!(
            "Derived from `{}` when omitted.",
            f.from.as_deref().unwrap_or_default()
        )),
        FieldType::Terms => desc.push(format!(
            "Term ids from the {} taxonomy.",
            f.taxonomy.as_deref().unwrap_or("?")
        )),
        FieldType::Media => desc.push("A media id.".into()),
        _ => {}
    }
    if !desc.is_empty() && s.get("description").is_none() {
        s["description"] = json!(desc.join(" "));
    }
    s
}

/// Writable fields of `ty`, in schema order.
fn writable(ty: &ObjectType) -> impl Iterator<Item = (&String, &Field)> {
    ty.fields
        .iter()
        .filter(|(_, f)| !f.hidden && !f.is_deprecated())
}

/// The input schema for create (`update == false`) or update.
fn object_input(ty: &ObjectType, update: bool) -> Value {
    let mut props = Map::new();
    let mut required = Vec::new();
    if update {
        props.insert("id".into(), json!({ "type": "string", "format": "uuid" }));
        props.insert(
            "version".into(),
            json!({ "type": "integer", "description": "The version you read (optimistic locking)." }),
        );
        required.extend(["id".to_string(), "version".to_string()]);
    }
    for (name, f) in writable(ty) {
        props.insert(name.clone(), field_schema(f));
        let derived = f.ty == FieldType::Slug && f.from.is_some();
        if f.required && !derived && !update {
            required.push(name.clone());
        }
    }
    if ty.class == Class::Editorial {
        props.insert(
            "status".into(),
            json!({
                "type": "string",
                "enum": ["draft", "scheduled", "published"],
                "description": "Defaults to draft. published/scheduled need the content:publish scope.",
            }),
        );
        props.insert(
            "published_at".into(),
            json!({ "type": "string", "format": "date-time" }),
        );
    }
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

fn id_input() -> Value {
    json!({
        "type": "object",
        "properties": { "id": { "type": "string", "format": "uuid" } },
        "required": ["id"],
        "additionalProperties": false,
    })
}

fn content_tools(ty: &ObjectType, out: &mut Vec<ToolDef>) {
    let base = tool_name(&ty.id);
    let one = ty.label.one.as_str();
    let many = ty.label.many.as_str();
    let id = &ty.id;
    let def = |op: &str, desc: String, input: Value, ann: ToolAnnotations, action, scope| ToolDef {
        tool: Tool::new(format!("{base}_{op}"), desc, schema(input))
            .with_title(format!("{op} {}", id))
            .with_annotations(ann),
        action,
        scope,
        permission: None,
    };
    let mut list_props = json!({
        "q": { "type": "string", "description": "Full-text search." },
        "cursor": { "type": "string", "description": "next_cursor from the previous page." },
        "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
    });
    if ty.class == Class::Editorial {
        list_props["status"] =
            json!({ "type": "string", "enum": ["draft", "scheduled", "published", "trash"] });
    }
    out.push(def(
        "list",
        format!("List {many} ({id}), newest change first. Returns {{items, next_cursor, total}}."),
        json!({ "type": "object", "properties": list_props, "additionalProperties": false }),
        read_only(),
        Action::List(id.clone()),
        Scope::ContentRead,
    ));
    out.push(def(
        "get",
        format!("Read one {one} ({id}) by id, with all fields and its version."),
        id_input(),
        read_only(),
        Action::Get(id.clone()),
        Scope::ContentRead,
    ));
    out.push(def(
        "create",
        format!("Create a {one} ({id}). Returns the new item with its id and version."),
        object_input(ty, false),
        write(false, false),
        Action::Create(id.clone()),
        Scope::ContentWrite,
    ));
    out.push(def(
        "update",
        format!("Change fields of a {one} ({id}). Send the version you read; a stale version is refused."),
        object_input(ty, true),
        write(true, true),
        Action::Update(id.clone()),
        Scope::ContentWrite,
    ));
    if ty.class == Class::Editorial {
        out.push(def(
            "publish",
            format!("Publish a {one} ({id}) now, or at published_at. Makes it public on the site."),
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "format": "uuid" },
                    "published_at": { "type": "string", "format": "date-time", "description": "A future time schedules it." },
                },
                "required": ["id"],
                "additionalProperties": false,
            }),
            write(true, true),
            Action::Publish(id.clone()),
            Scope::ContentPublish,
        ));
    }
    out.push(def(
        "trash",
        format!("Move a {one} ({id}) to the trash. It stops being public."),
        id_input(),
        write(true, true),
        Action::Trash(id.clone()),
        Scope::ContentWrite,
    ));
}

/// The input schema for a contract. Manifests name their input type (a
/// site-types struct) but don't carry its schema yet, so the schema accepts
/// any object and the description names the type [I].
fn contract_input(input: Option<&str>) -> Value {
    match input {
        Some(t) => json!({ "type": "object", "description": format!("A {t}.") }),
        None => json!({ "type": "object" }),
    }
}

/// JSON Schema properties for a command's declared input fields (E07-04).
fn field_properties(
    fields: &indexmap::IndexMap<String, crate::extension::manifest::InputField>,
) -> Map<String, Value> {
    let mut out = Map::new();
    for (name, f) in fields {
        let mut p = match f.ty.as_str() {
            "int" => json!({ "type": "integer" }),
            "bool" => json!({ "type": "boolean" }),
            "enum" => json!({ "type": "string", "enum": f.options }),
            "date" => json!({ "type": "string", "format": "date" }),
            "datetime" => json!({ "type": "string", "format": "date-time" }),
            "email" => json!({ "type": "string", "format": "email" }),
            "url" => json!({ "type": "string", "format": "uri" }),
            "uuid" | "ref" => json!({ "type": "string", "format": "uuid" }),
            _ => json!({ "type": "string" }),
        };
        let numeric = f.ty == "int";
        if let Some(min) = f.min {
            p[if numeric { "minimum" } else { "minLength" }] = json!(min);
        }
        if let Some(max) = f.max {
            p[if numeric { "maximum" } else { "maxLength" }] = json!(max);
        }
        let mut desc = f.label.clone().unwrap_or_default();
        if let Some(to) = &f.to {
            desc = format!("{desc} (id of a {to})").trim().to_string();
        }
        if let Some(help) = &f.help {
            desc = format!("{desc} {help}").trim().to_string();
        }
        if !desc.is_empty() {
            p["description"] = json!(desc);
        }
        out.insert(name.clone(), p);
    }
    out
}

/// Every tool for the active release, in a stable order (content types in
/// schema order, then commands, then queries, each by name). Name collisions
/// keep the first and log the rest.
/// An admin-permission contract needs `modules:admin`, so the editor scopes
/// never reach it (E13-12); the rest need `normal`.
fn module_scope(permission: &str, normal: Scope) -> Scope {
    if Permission::parse(permission) == Permission::AtLeast(crate::auth::Role::Admin) {
        Scope::ModulesAdmin
    } else {
        normal
    }
}

pub fn catalog(state: &AppState) -> Vec<ToolDef> {
    let types = state.types();
    let registry = state.registry();
    let mut out = Vec::new();
    for ty in types.content_types() {
        content_tools(ty, &mut out);
    }
    for (name, c) in &registry.commands {
        if is_reserved(name) {
            continue;
        }
        let mut desc = format!("Run the {name} command (module {}).", c.owner);
        if !c.errors.is_empty() {
            desc.push_str(&format!(" Domain errors: {}.", c.errors.join(", ")));
        }
        desc.push_str(" Pass idempotency_key to make retries safe.");
        let mut input = contract_input(c.input.as_deref());
        let mut properties = field_properties(&c.fields);
        properties.insert(
            "idempotency_key".into(),
            json!({ "type": "string", "minLength": 1, "maxLength": 200 }),
        );
        input["properties"] = Value::Object(properties);
        let required: Vec<&String> = c
            .fields
            .iter()
            .filter(|(_, f)| f.required)
            .map(|(n, _)| n)
            .collect();
        if !required.is_empty() {
            input["required"] = json!(required);
        }
        out.push(ToolDef {
            tool: Tool::new(tool_name(name), desc, schema(input))
                .with_title(name.clone())
                .with_annotations(write(c.destructive, false)),
            action: Action::Command(name.clone()),
            scope: module_scope(&c.permission, Scope::ModulesCommand),
            permission: Some(c.permission.clone()),
        });
    }
    for (name, q) in &registry.queries {
        if is_reserved(name) {
            continue;
        }
        out.push(ToolDef {
            tool: Tool::new(
                tool_name(name),
                format!("Run the {name} query (module {}).", q.owner),
                schema(contract_input(q.input.as_deref())),
            )
            .with_title(name.clone())
            .with_annotations(read_only()),
            action: Action::Query(name.clone()),
            scope: module_scope(&q.permission, Scope::ModulesQuery),
            permission: Some(q.permission.clone()),
        });
    }
    out.push(ToolDef {
        tool: Tool::new(
            "email_deliveries",
            "The email delivery log, newest first: when, template, status (queued, sent, captured, failed, dead), attempts and the error with addresses masked. Recipients are hashed; no addresses, subjects or bodies. Use it to find out why an email didn't arrive.",
            schema(json!({
                "type": "object",
                "properties": {
                    "since": { "type": "string", "format": "date-time" },
                    "template": { "type": "string", "description": "e.g. core.password-reset" },
                    "status": { "type": "string", "enum": ["queued", "sent", "captured", "failed", "dead"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
                },
                "additionalProperties": false,
            })),
        )
        .with_title("email.deliveries")
        .with_annotations(read_only()),
        action: Action::EmailDeliveries,
        scope: Scope::DiagnosticsRead,
        permission: None,
    });
    out.push(ToolDef {
        tool: Tool::new(
            "cr_create",
            "Ask the site's AI builder for a change, in plain words. It plans the change and waits for an admin to approve the plan in the admin; a human also has to approve and deploy the result. Nothing over MCP can approve or deploy. Returns the change request's id and where to follow it.",
            schema(json!({
                "type": "object",
                "required": ["request"],
                "properties": {
                    "request": { "type": "string", "minLength": 1, "maxLength": 8000,
                                 "description": "What should change on the site" },
                },
                "additionalProperties": false,
            })),
        )
        .with_title("cr.create")
        .with_annotations(write(false, false)),
        action: Action::CreateChangeRequest,
        scope: Scope::ChangesCreate,
        permission: None,
    });
    let mut seen = BTreeSet::new();
    out.retain(|d| {
        let fresh = seen.insert(d.name().to_string());
        if !fresh {
            tracing::warn!(
                tool = d.name(),
                "duplicate MCP tool name; keeping the first"
            );
        }
        fresh
    });
    out
}

/// The tool named `name`, if any.
pub fn find(state: &AppState, name: &str) -> Option<ToolDef> {
    catalog(state).into_iter().find(|d| d.name() == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_use_underscores() {
        assert_eq!(tool_name("events.rsvp@1"), "events_rsvp_v1");
        assert_eq!(tool_name("core.article"), "core_article");
        assert_eq!(tool_name("a-b.c"), "a_b_c");
    }

    #[test]
    fn reserved_contracts() {
        for name in [
            "releases.approve@1",
            "site.deploy@1",
            "users.list@1",
            "crm.user@2",
            "x.tokens.mint@1",
            "shop.user_count@1",
        ] {
            assert!(is_reserved(name), "{name}");
        }
        for name in ["events.rsvp@1", "events.upcoming@1", "shop.users2@1"] {
            assert!(!is_reserved(name), "{name}");
        }
    }
}
