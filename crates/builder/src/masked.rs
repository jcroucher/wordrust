//! A PII-masked subset of production for previews (E11-10). Optional: off
//! unless `BUILDER_PREVIEW_MASKED_ROWS` is set.
//!
//! The newest rows of each content type are read from production (the
//! builder's read-only role) and written into the change request's preview
//! schema through the same writer as the synthetic seed. Every field the
//! schema flags `pii` (and `email`/`user` fields, which are `pii` by default)
//! is replaced with a made-up value of the same type, and so is anything that
//! could carry a person in: author and user references point at the preview
//! author, and media is dropped. References between copied rows are kept;
//! a reference to a row that wasn't copied is dropped (or, when required,
//! the row is skipped). Nothing copied ever reaches the sandbox's own
//! database, and the masking is a pure function of the schemas ([`mask`]),
//! tested against canary values.
//!
//! The change request's schemas are the agent's to write, so they never
//! decide what's private: a field is copied as it is only when production's
//! definition and the change request's agree on its type and neither marks
//! it `pii`, hidden or deprecated. A field the change request retypes, or
//! one production doesn't have, isn't copied at all.

use std::collections::BTreeMap;

use chrono::Utc;
use cms_core::AppState;
use cms_core::objects::{self, Writer};
use cms_schema::model::{Class, Field, FieldType, ObjectType};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// Where masked rows come from.
#[derive(Debug, Clone)]
pub struct MaskedSubset {
    /// Production, read-only (the builder's own database URL).
    pub source_url: String,
    /// Newest rows copied per content type.
    pub rows_per_type: i64,
}

/// What [`copy`] did, per type.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct MaskedReport {
    pub rows: BTreeMap<String, usize>,
    pub skipped: BTreeMap<String, String>,
}

/// The masked copy of one production object (`api` is its admin JSON, read
/// with production's type `prod`), as the input for creating it as the change
/// request's type `ty` in the preview. `ids` maps production ids of rows
/// already copied to their preview ids. `None` when a required reference
/// points at a row that wasn't copied.
pub fn mask(
    prod: &ObjectType,
    ty: &ObjectType,
    api: &Value,
    n: usize,
    author: Uuid,
    ids: &BTreeMap<Uuid, Uuid>,
) -> Option<Map<String, Value>> {
    let mut row = Map::new();
    if ty.class != Class::Record && prod.class != Class::Record {
        if let Some(s) = api.get("status").filter(|s| s.is_string()) {
            row.insert("status".into(), s.clone());
        }
        if let Some(p) = api.get("published_at").filter(|p| !p.is_null()) {
            row.insert("published_at".into(), p.clone());
        }
    }
    for (name, field) in &ty.fields {
        // Production decides what it holds: same type, visible, current.
        let Some(theirs) = prod.fields.get(name) else {
            continue;
        };
        if theirs.ty != field.ty
            || field.hidden
            || field.deprecated.is_some()
            || theirs.hidden
            || theirs.deprecated.is_some()
        {
            continue;
        }
        let Some(value) = api.get(name).filter(|v| !v.is_null()) else {
            continue;
        };
        let out = match field.ty {
            // A person, wherever they appear, becomes the preview author.
            FieldType::User => Some(json!(author)),
            // Media can hold faces, documents and EXIF; it isn't copied.
            FieldType::Media => None,
            // Private if either definition says so.
            _ if field.pii() || theirs.pii() => fake(name, field, n),
            FieldType::Ref => match value.as_str().and_then(|s| s.parse::<Uuid>().ok()) {
                Some(id) => match ids.get(&id) {
                    Some(copied) => Some(json!(copied)),
                    None if field.required => return None,
                    None => None,
                },
                None => None,
            },
            FieldType::Refs => {
                let kept: Vec<Value> = value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str()?.parse::<Uuid>().ok())
                    .filter_map(|id| ids.get(&id).map(|c| json!(c)))
                    .collect();
                (!kept.is_empty()).then(|| json!(kept))
            }
            // Terms are site taxonomy, not people; ids differ per database.
            FieldType::Terms => None,
            // A slug derived from another field is regenerated.
            FieldType::Slug if field.from.is_some() => None,
            _ => Some(value.clone()),
        };
        if let Some(v) = out {
            row.insert(name.clone(), v);
        }
    }
    Some(row)
}

/// A made-up value for a `pii` field, of the field's type.
fn fake(name: &str, field: &Field, n: usize) -> Option<Value> {
    let clip = |s: String| match field.max {
        Some(max) if max > 0 => s.chars().take(max as usize).collect::<String>(),
        _ => s,
    };
    Some(match field.ty {
        FieldType::Text => json!(clip(format!("Masked {} {n}", name.replace('_', " ")))),
        FieldType::Email => json!(format!("masked{n}@example.invalid")),
        FieldType::Url => json!(format!("https://example.invalid/masked/{n}")),
        FieldType::Slug => json!(format!("masked-{n}")),
        FieldType::Richtext => json!({
            "type": "doc",
            "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Masked text." }] }]
        }),
        FieldType::Int => json!(field.min.unwrap_or(0)),
        FieldType::Bool => json!(false),
        FieldType::Date => json!(Utc::now().format("%Y-%m-%d").to_string()),
        FieldType::Datetime => json!(Utc::now().to_rfc3339()),
        FieldType::Enum => json!(field.options.first()?),
        FieldType::Uuid => json!(Uuid::now_v7()),
        FieldType::Json => json!({}),
        // Handled before: never copied as is.
        FieldType::User
        | FieldType::Media
        | FieldType::Ref
        | FieldType::Refs
        | FieldType::Terms => {
            return None;
        }
    })
}

/// Ids of the newest `limit` live objects of `ty` (any status but trash).
async fn newest(source: &AppState, ty: &ObjectType, limit: i64) -> anyhow::Result<Vec<Uuid>> {
    let mut q = sqlx::QueryBuilder::<sqlx::Postgres>::new("SELECT id FROM ");
    q.push(ty.table()).push(match ty.class {
        Class::Editorial => " WHERE status <> 'trash'",
        Class::Record if ty.soft_delete() => " WHERE deleted_at IS NULL",
        Class::Record => "",
    });
    q.push(" ORDER BY created_at DESC, id DESC LIMIT ")
        .push_bind(limit);
    Ok(q.build_query_scalar().fetch_all(&source.pool).await?)
}

/// Copies the masked subset into the preview whose state is `preview`. Types
/// go in the registry's order, so referenced types are usually copied first;
/// `source` is production with `main`'s types.
pub async fn copy(
    source: &AppState,
    preview: &AppState,
    author: Uuid,
    rows_per_type: i64,
) -> anyhow::Result<MaskedReport> {
    let mut report = MaskedReport::default();
    let mut ids: BTreeMap<Uuid, Uuid> = BTreeMap::new();
    let types: Vec<_> = preview.types().content_types().cloned().collect();
    for ty in types {
        // Only types production has, with the change request's definition.
        let Some(prod_ty) = source.types().content(&ty.id).cloned() else {
            continue;
        };
        let ids_newest = match newest(source, &prod_ty, rows_per_type.clamp(1, 100)).await {
            Ok(ids) => ids,
            Err(e) => {
                report.skipped.insert(ty.id.clone(), format!("{e:#}"));
                continue;
            }
        };
        let writer = Writer::Module {
            module: "preview-seed",
            user: Some(author),
        };
        let mut n = 0;
        // Oldest first, so earlier rows exist when later ones refer to them.
        for (i, id) in ids_newest.into_iter().rev().enumerate() {
            let Ok(api) = objects::get(source, &ty.id, id).await else {
                continue;
            };
            let Some(input) = mask(&prod_ty, &ty, &api, i + 1, author, &ids) else {
                continue;
            };
            let mut conn = preview.pool.acquire().await?;
            match objects::create_in(&mut conn, preview, &writer, &ty.id, &input).await {
                Ok(obj) => {
                    if let Some(new) = obj
                        .get("id")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse().ok())
                    {
                        ids.insert(id, new);
                    }
                    n += 1;
                }
                Err(e) => {
                    report.skipped.entry(ty.id.clone()).or_insert(e.message);
                }
            }
        }
        report.rows.insert(ty.id.clone(), n);
    }
    Ok(report)
}
