//! Typed model of an object-type schema file (data-model.md §3). Validation of
//! shape is done by the JSON Schema first; this is the typed view after that.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Editorial,
    Record,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldType {
    Text,
    Slug,
    Richtext,
    Int,
    Bool,
    Date,
    Datetime,
    Enum,
    Email,
    Url,
    Uuid,
    Ref,
    Refs,
    User,
    /// A reference to a row in the core `media` table.
    Media,
    Terms,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnDelete {
    Restrict,
    Cascade,
    SetNull,
}

impl OnDelete {
    pub fn sql(self) -> &'static str {
        match self {
            OnDelete::Restrict => "RESTRICT",
            OnDelete::Cascade => "CASCADE",
            OnDelete::SetNull => "SET NULL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Label {
    pub one: String,
    pub many: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Taxonomy {
    #[serde(default)]
    pub hierarchical: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    #[serde(rename = "type")]
    pub ty: FieldType,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub unique: bool,
    #[serde(default)]
    pub index: bool,
    #[serde(default)]
    pub searchable: bool,
    pub weight: Option<String>,
    pub pii: Option<bool>,
    #[serde(default)]
    pub hidden: bool,
    pub deprecated: Option<Value>,
    #[serde(default)]
    pub rules: Vec<String>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    #[serde(default)]
    pub big: bool,
    pub from: Option<String>,
    pub to: Option<String>,
    pub on_delete: Option<OnDelete>,
    #[serde(default)]
    pub options: Vec<String>,
    pub taxonomy: Option<String>,
    #[serde(default)]
    pub schemes: Vec<String>,
    #[serde(default)]
    pub ordered: bool,
    pub renamed_from: Option<String>,
    pub default: Option<Value>,
    #[serde(flatten)]
    pub other: IndexMap<String, Value>,
}

impl Field {
    pub fn is_deprecated(&self) -> bool {
        match &self.deprecated {
            None | Some(Value::Bool(false)) => false,
            Some(_) => true,
        }
    }

    /// Effective `pii`: `email` and `user` default to true (data-model.md §3.4).
    pub fn pii(&self) -> bool {
        self.pii
            .unwrap_or(matches!(self.ty, FieldType::Email | FieldType::User))
    }

    pub fn on_delete(&self) -> OnDelete {
        self.on_delete.unwrap_or(OnDelete::Restrict)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectType {
    pub id: String,
    pub version: u32,
    pub class: Class,
    pub label: Label,
    pub description: Option<String>,
    pub permissions: IndexMap<String, String>,
    #[serde(default)]
    pub routes: IndexMap<String, String>,
    #[serde(default)]
    pub indexes: Vec<Vec<String>>,
    #[serde(default)]
    pub unique: Vec<Vec<String>>,
    pub soft_delete: Option<bool>,
    pub idempotency: Option<bool>,
    pub search: Option<IndexMap<String, String>>,
    pub taxonomy: Option<Taxonomy>,
    #[serde(default)]
    pub aliases: IndexMap<String, String>,
    pub deprecated: Option<Value>,
    pub revisions: Option<Value>,
    pub admin: Option<Value>,
    pub fields: IndexMap<String, Field>,
}

impl ObjectType {
    pub fn namespace(&self) -> &str {
        self.id
            .split_once('.')
            .map(|(ns, _)| ns)
            .unwrap_or(&self.id)
    }

    pub fn name(&self) -> &str {
        self.id.split_once('.').map(|(_, n)| n).unwrap_or(&self.id)
    }

    /// `events.event` -> `obj_events_event`. Taxonomies have no table.
    pub fn table(&self) -> String {
        table_for(&self.id)
    }

    pub fn is_taxonomy(&self) -> bool {
        self.taxonomy.is_some()
    }

    pub fn soft_delete(&self) -> bool {
        self.class == Class::Record && self.soft_delete.unwrap_or(true)
    }

    pub fn idempotency(&self) -> bool {
        self.class == Class::Record && self.idempotency.unwrap_or(true)
    }

    pub fn search_config(&self) -> String {
        self.search
            .as_ref()
            .and_then(|s| s.get("config").cloned())
            .unwrap_or_else(|| "simple".into())
    }
}

pub fn table_for(type_id: &str) -> String {
    format!("obj_{}", type_id.replace('.', "_"))
}

/// Where a field's data lives physically.
#[derive(Debug, Clone, PartialEq)]
pub enum Storage {
    /// A column on the type table.
    Column {
        column: String,
        sql_type: &'static str,
    },
    /// `<field>_id uuid` foreign key column.
    Fk { column: String, references: String },
    /// Generated join table `rel_<type>__<field>`.
    Join { table: String, references: String },
    /// Rows in shared `term_assignments`.
    Terms,
    /// A key in the `ext jsonb` tail.
    Ext,
}

pub fn storage(ty: &ObjectType, name: &str, f: &Field) -> Storage {
    let col = |sql_type| Storage::Column {
        column: name.to_string(),
        sql_type,
    };
    match f.ty {
        FieldType::Text | FieldType::Slug | FieldType::Enum | FieldType::Email | FieldType::Url => {
            col("text")
        }
        FieldType::Richtext => col("jsonb"),
        FieldType::Int => col(if f.big { "bigint" } else { "integer" }),
        FieldType::Bool => col("boolean"),
        FieldType::Date => col("date"),
        FieldType::Datetime => col("timestamptz"),
        FieldType::Uuid => col("uuid"),
        FieldType::Ref => Storage::Fk {
            column: format!("{name}_id"),
            references: table_for(f.to.as_deref().unwrap_or_default()),
        },
        FieldType::User => Storage::Fk {
            column: format!("{name}_id"),
            references: "users".into(),
        },
        FieldType::Media => Storage::Fk {
            column: format!("{name}_id"),
            references: "media".into(),
        },
        FieldType::Refs => Storage::Join {
            table: format!("rel_{}__{name}", ty.id.replace('.', "_")),
            references: table_for(f.to.as_deref().unwrap_or_default()),
        },
        FieldType::Terms => Storage::Terms,
        FieldType::Json => Storage::Ext,
    }
}

/// Physical column name for a field used in an index or unique list.
pub fn column_name(ty: &ObjectType, field: &str) -> Option<String> {
    // System columns may appear in composite indexes (e.g. `status`).
    const SYSTEM: [&str; 6] = [
        "status",
        "locale",
        "created_at",
        "updated_at",
        "published_at",
        "author_id",
    ];
    if SYSTEM.contains(&field) {
        return Some(field.to_string());
    }
    match storage(ty, field, ty.fields.get(field)?) {
        Storage::Column { column, .. } | Storage::Fk { column, .. } => Some(column),
        _ => None,
    }
}
