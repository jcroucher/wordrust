//! The loaded object-type registry: schemas from `schemas/`, in dependency order.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use cms_schema::load;
use cms_schema::model::{FieldType, ObjectType};
use serde_json::Value;

#[derive(Debug, Clone, Default)]
pub struct TypeRegistry {
    /// All types (content types and taxonomies), FK targets first.
    ordered: Vec<Arc<ObjectType>>,
    by_id: HashMap<String, Arc<ObjectType>>,
}

impl TypeRegistry {
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let set = load::load_dir(dir).map_err(|errors| {
            let lines: Vec<String> = errors.iter().map(ToString::to_string).collect();
            anyhow::anyhow!(
                "invalid schemas in {}:\n{}",
                dir.display(),
                lines.join("\n")
            )
        })?;
        Ok(Self::from_types(set.types))
    }

    /// Loads the schemas of several directories as one set (core `schemas/` plus
    /// each module's `schemas/`), so references across them resolve.
    pub fn load_dirs(dirs: &[&Path]) -> anyhow::Result<Self> {
        let mut sources = Vec::new();
        for dir in dirs {
            let mut files = Vec::new();
            collect_toml(dir, &mut files)?;
            files.sort();
            for path in files {
                let text = std::fs::read_to_string(&path)?;
                sources.push((path.display().to_string(), text));
            }
        }
        let set = load::load_set(&sources).map_err(|errors| {
            let lines: Vec<String> = errors.iter().map(ToString::to_string).collect();
            anyhow::anyhow!("invalid schemas:\n{}", lines.join("\n"))
        })?;
        Ok(Self::from_types(set.types))
    }

    pub fn from_types(types: Vec<ObjectType>) -> Self {
        let ordered: Vec<Arc<ObjectType>> = types.into_iter().map(Arc::new).collect();
        let by_id = ordered.iter().map(|t| (t.id.clone(), t.clone())).collect();
        Self { ordered, by_id }
    }

    /// All types in dependency order.
    pub fn all(&self) -> &[Arc<ObjectType>] {
        &self.ordered
    }

    /// A content type (one with a table). Taxonomies return `None`.
    pub fn content(&self, id: &str) -> Option<&Arc<ObjectType>> {
        self.by_id.get(id).filter(|t| !t.is_taxonomy())
    }

    pub fn taxonomy(&self, id: &str) -> Option<&Arc<ObjectType>> {
        self.by_id.get(id).filter(|t| t.is_taxonomy())
    }

    pub fn content_types(&self) -> impl Iterator<Item = &Arc<ObjectType>> {
        self.ordered.iter().filter(|t| !t.is_taxonomy())
    }

    /// A copy with some types' public route pattern replaced (permalink
    /// settings, E04-10): type id → pattern.
    pub fn with_routes(&self, routes: &std::collections::BTreeMap<String, String>) -> Self {
        let types = self
            .ordered
            .iter()
            .map(|t| match routes.get(&t.id) {
                Some(pattern) => {
                    let mut t = (**t).clone();
                    t.routes.insert("public".into(), pattern.clone());
                    t
                }
                None => (**t).clone(),
            })
            .collect();
        Self::from_types(types)
    }

    /// The `GET /api/v1/types` document: enough for the admin to generate forms.
    pub fn describe(&self) -> Value {
        Value::Array(
            self.ordered
                .iter()
                .map(|t| cms_schema::admin::describe(t))
                .collect(),
        )
    }
}

/// Schema files under `dir`. A symlink anywhere fails the load: site and
/// change-request checkouts are written by the agent, and a link could pull
/// in a file from outside them.
fn collect_toml(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    if std::fs::symlink_metadata(dir)?.file_type().is_symlink() {
        return Err(std::io::Error::other(format!(
            "{} is a symlink; schema directories can't be links",
            dir.display()
        )));
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_symlink() {
            return Err(std::io::Error::other(format!(
                "{} is a symlink; schema files can't be links",
                path.display()
            )));
        }
        if path.is_dir() {
            collect_toml(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "toml") {
            out.push(path);
        }
    }
    Ok(())
}

/// Whether a field's value is stored as a column the API reads and writes directly.
pub fn is_column_field(ty: FieldType) -> bool {
    !matches!(ty, FieldType::Terms | FieldType::Refs | FieldType::Json)
}
