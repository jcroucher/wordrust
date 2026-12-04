//! Synthetic rows for previews and perf runs (E11-05, E11-11): made up from
//! the schemas and the row number only, never from production. Types are
//! seeded in the registry's order, so references find rows of earlier types.

use std::collections::BTreeMap;

use chrono::{Duration, Utc};
use cms_schema::model::{Class, Field, FieldType, ObjectType};
use serde::Serialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::objects::{self, Writer};
use crate::state::AppState;

/// What [`seed`] wrote.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Seeded {
    /// Rows per type.
    pub rows: BTreeMap<String, usize>,
    /// Types that couldn't be seeded (fully), with the first reason.
    pub skipped: BTreeMap<String, String>,
    /// The editor the rows are written as.
    pub author: Uuid,
}

/// Seeds `per_type` rows of every content type, as a new editor
/// `preview-author@example.invalid`.
pub async fn seed(state: &AppState, per_type: usize) -> anyhow::Result<Seeded> {
    let author = crate::users::create(
        &state.pool,
        crate::users::NewUser {
            email: "preview-author@example.invalid",
            display_name: "Preview Author",
            role: crate::auth::Role::Editor,
            password: None,
        },
    )
    .await
    .map_err(|e| anyhow::anyhow!("creating the preview author: {}", e.message))?;
    let mut created: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
    let mut report = Seeded {
        author: author.id,
        ..Default::default()
    };
    let types: Vec<_> = state.types().content_types().cloned().collect();
    for ty in types {
        let writer = Writer::Module {
            module: "preview-seed",
            user: Some(author.id),
        };
        let mut n = 0;
        let mut first_error = None;
        for i in 0..per_type {
            let input = match row(&ty, i, author.id, &created) {
                Ok(v) => v,
                Err(why) => {
                    first_error = Some(why);
                    break;
                }
            };
            let mut conn = state.pool.acquire().await?;
            match objects::create_in(&mut conn, state, &writer, &ty.id, &input).await {
                Ok(obj) => {
                    if let Some(id) = obj
                        .get("id")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse().ok())
                    {
                        created.entry(ty.id.clone()).or_default().push(id);
                    }
                    n += 1;
                }
                Err(e) => {
                    let fields: Vec<String> =
                        e.fields.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                    first_error.get_or_insert_with(|| {
                        if fields.is_empty() {
                            e.message.clone()
                        } else {
                            fields.join("; ")
                        }
                    });
                }
            }
        }
        report.rows.insert(ty.id.clone(), n);
        if n < per_type
            && let Some(why) = first_error
        {
            report.skipped.insert(ty.id.clone(), why);
        }
    }
    Ok(report)
}

/// A made-up row for `ty`. Only values derived from the schema and the row
/// number; never data from production.
pub fn row(
    ty: &ObjectType,
    i: usize,
    author: Uuid,
    created: &BTreeMap<String, Vec<Uuid>>,
) -> Result<Map<String, Value>, String> {
    let n = i + 1;
    let mut row = Map::new();
    if ty.class != Class::Record {
        row.insert("status".into(), json!("published"));
        row.insert(
            "published_at".into(),
            json!((Utc::now() - Duration::hours(n as i64)).to_rfc3339()),
        );
    }
    for (idx, (name, field)) in ty.fields.iter().enumerate() {
        if field.hidden || field.deprecated.is_some() {
            continue;
        }
        let value = match field.ty {
            FieldType::Text => Some(json!(clip(
                &format!("{} {n}", sample_label(ty, name)),
                field
            ))),
            FieldType::Slug if field.from.is_some() => None,
            FieldType::Slug => Some(json!(format!("sample-{name}-{n}").replace('_', "-"))),
            FieldType::Richtext => Some(json!({
                "type": "doc",
                "content": [{
                    "type": "paragraph",
                    "content": [{ "type": "text", "text": format!("Sample text for {} {n}. Preview data, not real content.", ty.label.one) }]
                }]
            })),
            FieldType::Int => Some(json!(int_value(field, n))),
            FieldType::Bool => Some(json!(n.is_multiple_of(2))),
            FieldType::Date => Some(json!(
                (Utc::now() + Duration::days(n as i64))
                    .format("%Y-%m-%d")
                    .to_string()
            )),
            // Later fields get later times, so rules like `gte:starts_at` hold.
            FieldType::Datetime => Some(json!(
                (Utc::now() + Duration::days(n as i64) + Duration::hours(idx as i64 * 2))
                    .to_rfc3339()
            )),
            FieldType::Enum => field
                .options
                .get(i % field.options.len().max(1))
                .map(|o| json!(o)),
            FieldType::Email => Some(json!(format!("preview{n}@example.invalid"))),
            FieldType::Url => Some(json!(format!("https://example.invalid/{name}/{n}"))),
            FieldType::Uuid => Some(json!(Uuid::now_v7())),
            FieldType::User => Some(json!(author)),
            FieldType::Ref => {
                let target = field.to.as_deref().unwrap_or_default();
                match created.get(target).filter(|ids| !ids.is_empty()) {
                    Some(ids) => Some(json!(ids[i % ids.len()])),
                    None if field.required => {
                        return Err(format!("needs a {target}, which has no preview rows"));
                    }
                    None => None,
                }
            }
            // A section-list body must fit the theme: an empty one renders the
            // rich-text body (E04-04).
            FieldType::Json if cms_schema::admin::is_sections(field) => Some(json!([])),
            FieldType::Json => Some(json!({ "preview": true, "n": n })),
            FieldType::Media | FieldType::Refs | FieldType::Terms if field.required => {
                return Err(format!("the required field {name} can't be generated yet"));
            }
            FieldType::Media | FieldType::Refs | FieldType::Terms => None,
        };
        if let Some(v) = value {
            row.insert(name.clone(), v);
        }
    }
    Ok(row)
}

fn sample_label(ty: &ObjectType, field: &str) -> String {
    if field == "title" || field == "name" {
        format!("Sample {}", ty.label.one)
    } else {
        format!("Sample {}", field.replace('_', " "))
    }
}

fn clip(s: &str, field: &Field) -> String {
    match field.max {
        Some(max) if max > 0 => s.chars().take(max as usize).collect(),
        _ => s.to_string(),
    }
}

fn int_value(field: &Field, n: usize) -> i64 {
    let min = field.min.unwrap_or(0);
    let max = field.max.unwrap_or(min + 100).max(min);
    min + (n as i64 * 7) % (max - min + 1)
}
