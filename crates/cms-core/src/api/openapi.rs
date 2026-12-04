//! The OpenAPI 3.1 document for the content REST API (E04-12), built from the
//! active release's type registry: one list/create path and one
//! read/update/trash path per content type, with request and response schemas
//! from the type's fields. Types change with releases, so the document is
//! built at request time rather than derived at compile time [I].

use cms_schema::model::{Field, FieldType, ObjectType};
use serde_json::{Map, Value, json};

use crate::types::TypeRegistry;

/// `core.article` -> `CoreArticle`.
pub fn schema_name(type_id: &str) -> String {
    type_id
        .split(['.', '_', '-'])
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

/// The JSON Schema of a field's value as the API reads and writes it.
fn field_schema(f: &Field) -> Value {
    let mut s = match f.ty {
        FieldType::Text | FieldType::Slug => json!({ "type": "string" }),
        FieldType::Email => json!({ "type": "string", "format": "email" }),
        FieldType::Url => json!({ "type": "string", "format": "uri" }),
        FieldType::Uuid | FieldType::Ref | FieldType::User | FieldType::Media => {
            json!({ "type": "string", "format": "uuid" })
        }
        FieldType::Enum => json!({ "type": "string", "enum": f.options }),
        FieldType::Int => json!({ "type": "integer" }),
        FieldType::Bool => json!({ "type": "boolean" }),
        FieldType::Date => json!({ "type": "string", "format": "date" }),
        FieldType::Datetime => json!({ "type": "string", "format": "date-time" }),
        FieldType::Richtext => json!({
            "type": "object",
            "description": "A Tiptap JSON document (`{\"type\": \"doc\", \"content\": […]}`).",
        }),
        FieldType::Refs | FieldType::Terms => {
            json!({ "type": "array", "items": { "type": "string", "format": "uuid" } })
        }
        FieldType::Json => json!({}),
    };
    let text = matches!(f.ty, FieldType::Text | FieldType::Slug);
    if let Some(max) = f.max {
        s[if text { "maxLength" } else { "maximum" }] = json!(max);
    }
    if let Some(min) = f.min {
        s[if text { "minLength" } else { "minimum" }] = json!(min);
    }
    if let Some(label) = f.other.get("label") {
        s["title"] = label.clone();
    }
    // Optional fields read back as `null` and may be cleared with `null`.
    let always_set = f.required
        || matches!(f.ty, FieldType::Refs | FieldType::Terms)
        || (f.ty == FieldType::Slug && f.from.is_some());
    if !always_set && let Some(ty) = s.get("type").cloned() {
        s["type"] = json!([ty, "null"]);
        if let Some(Value::Array(options)) = s.get_mut("enum") {
            options.push(Value::Null);
        }
    }
    s
}

fn visible(t: &ObjectType) -> impl Iterator<Item = (&String, &Field)> {
    t.fields
        .iter()
        .filter(|(_, f)| !f.hidden && !f.is_deprecated())
}

/// The response object: system fields plus every field.
fn object_schema(t: &ObjectType) -> Value {
    let mut props = Map::new();
    for (k, v) in [
        ("id", json!({ "type": "string", "format": "uuid" })),
        ("type", json!({ "type": "string", "const": t.id })),
        (
            "status",
            json!({ "type": "string", "enum": ["draft", "scheduled", "published", "trash"] }),
        ),
        ("locale", json!({ "type": "string" })),
        ("version", json!({ "type": "integer" })),
        (
            "author_id",
            json!({ "type": ["string", "null"], "format": "uuid" }),
        ),
        (
            "created_at",
            json!({ "type": "string", "format": "date-time" }),
        ),
        (
            "updated_at",
            json!({ "type": "string", "format": "date-time" }),
        ),
        (
            "published_at",
            json!({ "type": ["string", "null"], "format": "date-time" }),
        ),
        (
            "url",
            json!({ "type": ["string", "null"], "format": "uri", "description": "The public URL." }),
        ),
        ("path", json!({ "type": ["string", "null"] })),
        (
            "search_rank",
            json!({ "type": "number", "description": "Relevance, only on `search` results (higher is better)." }),
        ),
    ] {
        props.insert(k.into(), v);
    }
    for (name, f) in visible(t) {
        props.insert(name.clone(), field_schema(f));
    }
    json!({
        "type": "object",
        "title": t.label.one,
        "description": t.description,
        "properties": props,
        "required": ["id", "type", "status", "version"],
    })
}

/// The create/update body: the fields plus `status`, `published_at` and, for
/// updates, the optimistic-lock `version`.
fn input_schema(t: &ObjectType, update: bool) -> Value {
    let mut props = Map::new();
    props.insert(
        "status".into(),
        json!({ "type": "string", "enum": ["draft", "scheduled", "published", "trash"] }),
    );
    props.insert(
        "published_at".into(),
        json!({ "type": ["string", "null"], "format": "date-time" }),
    );
    for (name, f) in visible(t) {
        props.insert(name.clone(), field_schema(f));
    }
    let mut required: Vec<String> = Vec::new();
    if update {
        props.insert(
            "version".into(),
            json!({ "type": "integer", "description": "The version you read; a stale one is a 409." }),
        );
        required.push("version".into());
    } else {
        required.extend(
            visible(t)
                .filter(|(_, f)| f.required)
                .map(|(n, _)| n.clone()),
        );
    }
    json!({ "type": "object", "properties": props, "required": required })
}

fn error_response(description: &str) -> Value {
    json!({
        "description": description,
        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } },
    })
}

fn json_body(schema_ref: &str) -> Value {
    json!({ "required": true, "content": { "application/json": { "schema": { "$ref": schema_ref } } } })
}

fn json_response(description: &str, schema: Value) -> Value {
    json!({ "description": description, "content": { "application/json": { "schema": schema } } })
}

/// The whole document for `types`; `base` is the site's base URL.
pub fn document(types: &TypeRegistry, base: &str) -> Value {
    let mut paths = Map::new();
    let mut schemas = Map::new();
    schemas.insert(
        "Error".into(),
        json!({
            "type": "object",
            "properties": { "error": { "type": "object", "properties": {
                "code": { "type": "string" },
                "message": { "type": "string" },
                "fields": { "type": "object", "additionalProperties": { "type": "string" } },
            }, "required": ["code", "message"] } },
            "required": ["error"],
        }),
    );
    let id_param = json!({ "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } });
    for t in types.content_types() {
        let name = schema_name(&t.id);
        let one = &t.label.one;
        let many = &t.label.many;
        let tag = t.id.clone();
        schemas.insert(name.clone(), object_schema(t));
        schemas.insert(format!("{name}Create"), input_schema(t, false));
        schemas.insert(format!("{name}Update"), input_schema(t, true));
        let obj_ref = json!({ "$ref": format!("#/components/schemas/{name}") });
        let op = |verb: &str| format!("{}_{verb}", t.id.replace('.', "_"));
        paths.insert(
            format!("/api/v1/content/{}", t.id),
            json!({
                "get": {
                    "operationId": op("list"),
                    "tags": [tag],
                    "summary": format!("List {many}"),
                    "description": "Newest change first (best match first with `search`). Visitors see only public items; staff see every status except trash unless `status` says otherwise.",
                    "security": [{}, { "bearerAuth": ["content:read"] }, { "cookieAuth": [] }],
                    "parameters": [
                        { "name": "status", "in": "query", "schema": { "type": "string", "enum": ["draft", "scheduled", "published", "trash"] }, "description": "Staff only." },
                        { "name": "search", "in": "query", "schema": { "type": "string" }, "description": "Full-text search (websearch syntax: words, \"phrases\", -exclusions, or) over the type's searchable fields. Results come best match first; titles outrank body text." },
                        { "name": "cursor", "in": "query", "schema": { "type": "string" }, "description": "`next_cursor` from the previous page." },
                        { "name": "per_page", "in": "query", "schema": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 } },
                    ],
                    "responses": {
                        "200": json_response(&format!("A page of {many}"), json!({
                            "type": "object",
                            "properties": {
                                "items": { "type": "array", "items": obj_ref.clone() },
                                "next_cursor": { "type": ["string", "null"] },
                            },
                            "required": ["items", "next_cursor"],
                        })),
                        "400": error_response("Malformed parameters"),
                        "422": error_response("Invalid parameter values (status, cursor, search)"),
                        "401": error_response("Invalid token"),
                        "403": error_response("Missing scope"),
                    },
                },
                "post": {
                    "operationId": op("create"),
                    "tags": [tag],
                    "summary": format!("Create a {one}"),
                    "security": [{ "bearerAuth": ["content:write"] }, { "cookieAuth": [] }],
                    "requestBody": json_body(&format!("#/components/schemas/{name}Create")),
                    "responses": {
                        "201": json_response(&format!("The new {one}"), obj_ref.clone()),
                        "401": error_response("Not signed in"),
                        "403": error_response("Role or scope can't do this"),
                        "409": error_response("Slug or path taken"),
                        "422": error_response("Invalid fields"),
                    },
                },
            }),
        );
        paths.insert(
            format!("/api/v1/content/{}/{{id}}", t.id),
            json!({
                "parameters": [id_param],
                "get": {
                    "operationId": op("get"),
                    "tags": [tag],
                    "summary": format!("Read a {one}"),
                    "security": [{}, { "bearerAuth": ["content:read"] }, { "cookieAuth": [] }],
                    "responses": {
                        "200": json_response(&format!("The {one}"), obj_ref.clone()),
                        "404": error_response("Not found (or not public)"),
                    },
                },
                "patch": {
                    "operationId": op("update"),
                    "tags": [tag],
                    "summary": format!("Update a {one}"),
                    "description": "Send only the fields to change, plus `version`. Changing a public item with a token needs `content:publish`.",
                    "security": [{ "bearerAuth": ["content:write"] }, { "cookieAuth": [] }],
                    "requestBody": json_body(&format!("#/components/schemas/{name}Update")),
                    "responses": {
                        "200": json_response(&format!("The updated {one}"), obj_ref),
                        "401": error_response("Not signed in"),
                        "403": error_response("Role or scope can't do this"),
                        "404": error_response("Not found"),
                        "409": error_response("Version conflict"),
                        "422": error_response("Invalid fields"),
                    },
                },
                "delete": {
                    "operationId": op("trash"),
                    "tags": [tag],
                    "summary": format!("Move a {one} to the trash"),
                    "security": [{ "bearerAuth": ["content:write"] }, { "cookieAuth": [] }],
                    "responses": {
                        "204": { "description": "Trashed" },
                        "401": error_response("Not signed in"),
                        "403": error_response("Role or scope can't do this"),
                        "404": error_response("Not found"),
                    },
                },
            }),
        );
    }
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "wordrust content API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "CRUD for every content type of the active release. Generated from the type registry.",
        },
        "servers": [{ "url": base }],
        "paths": paths,
        "components": {
            "schemas": schemas,
            "securitySchemes": {
                "bearerAuth": { "type": "http", "scheme": "bearer", "description": "A personal access token (`wrpat_…`) with content scopes." },
                "cookieAuth": { "type": "apiKey", "in": "cookie", "name": "cms_session", "description": "The admin session; unsafe methods also need the `X-CSRF-Token` header." },
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_names() {
        assert_eq!(schema_name("core.article"), "CoreArticle");
        assert_eq!(schema_name("events.rsvp_item"), "EventsRsvpItem");
    }
}
