//! The parts of a type's schema the objects service needs, resolved once per call.

use cms_schema::model::{FieldType, ObjectType, Storage, storage};

pub struct Shape<'a> {
    pub ty: &'a ObjectType,
    pub table: String,
    /// The slug field, if any: (field name, `from` field).
    pub slug: Option<(&'a str, Option<&'a str>)>,
    /// Whether the slug must be unique per locale (enforced by the table).
    pub slug_unique: bool,
    /// A `ref` to the same type makes the type hierarchical: (field, column).
    pub parent: Option<(&'a str, String)>,
    /// The field shown as the item's title in lists.
    pub title: Option<&'a str>,
    /// Columns of searchable rich-text fields, which feed `search_text`.
    pub search_richtext: Vec<(&'a str, String)>,
    /// Whether the table has `search_text` / `search` columns.
    pub has_search: bool,
}

impl<'a> Shape<'a> {
    pub fn of(ty: &'a ObjectType) -> Self {
        let slug = ty
            .fields
            .iter()
            .find(|(_, f)| f.ty == FieldType::Slug)
            .map(|(n, f)| (n.as_str(), f.from.as_deref()));
        let slug_unique = ty
            .fields
            .iter()
            .any(|(_, f)| f.ty == FieldType::Slug && f.unique);
        let parent = ty
            .fields
            .iter()
            .find(|(_, f)| f.ty == FieldType::Ref && f.to.as_deref() == Some(ty.id.as_str()))
            .and_then(|(n, f)| match storage(ty, n, f) {
                Storage::Fk { column, .. } => Some((n.as_str(), column)),
                _ => None,
            });
        let title = if ty.fields.contains_key("title") {
            Some("title")
        } else {
            ty.fields
                .iter()
                .find(|(_, f)| f.ty == FieldType::Text)
                .map(|(n, _)| n.as_str())
        };
        let search_richtext = ty
            .fields
            .iter()
            .filter(|(_, f)| f.searchable && f.ty == FieldType::Richtext)
            .map(|(n, _)| (n.as_str(), n.clone()))
            .collect();
        Self {
            ty,
            table: ty.table(),
            slug,
            slug_unique,
            parent,
            title,
            search_richtext,
            has_search: ty.fields.values().any(|f| f.searchable),
        }
    }
}
