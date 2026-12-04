//! The objects service: CRUD on generated per-type tables (`obj_<ns>_<name>`).
//!
//! Every write runs in one transaction that also updates terms, the canonical
//! route, a revision row and the audit log. Reads return the API shape: system
//! fields plus one key per schema field (field names, not column names).

pub mod batch;
mod lifecycle;
pub mod permalinks;
pub mod plan_gate;
mod read;
pub mod rest;
mod revisions;
pub mod scoped;
mod shape;
pub mod values;
mod write;

use std::sync::Arc;

use cms_schema::model::ObjectType;
use uuid::Uuid;

pub use lifecycle::{DEFAULT_TRASH_DAYS, publish_due, purge_trash, trash_days};
pub use read::{
    ListPage, ListQuery, PublicListQuery, PublicOrder, PublicQuery, SitemapEntry, get, get_public,
    list, list_public, list_public_brief, public_links, sitemap_entries, sitemap_summary,
};
pub use revisions::{
    Revision, clear_autosave, get_autosave, get_revision, list_revisions, put_autosave, restore,
};
pub use write::{create, create_in, delete_in, trash, update, update_in};

use crate::auth::{AuthUser, Role};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Statuses the API accepts. The table also allows WordPress-only statuses
/// (pending, private, archived) for imports, but the slice doesn't expose them.
pub const STATUSES: [&str; 4] = ["draft", "scheduled", "published", "trash"];

/// Who is writing. The importer acts as the user who started the import.
#[derive(Debug, Clone, Copy)]
pub struct Actor {
    pub id: Uuid,
    pub role: Role,
}

/// Who a write is attributed to, and which permission checks apply.
#[derive(Debug, Clone, Copy)]
pub enum Writer<'a> {
    /// A signed-in user (the admin, the REST API, the importer). Role checks apply.
    User(&'a Actor),
    /// A module, through the module host. The host has already checked the
    /// module's object grants; `user` is the caller it acts for, if any, and
    /// becomes the author of new items.
    Module { module: &'a str, user: Option<Uuid> },
}

impl Writer<'_> {
    /// The user the write is attributed to (revisions, audit, default author).
    pub fn user_id(&self) -> Option<Uuid> {
        match self {
            Writer::User(a) => Some(a.id),
            Writer::Module { user, .. } => *user,
        }
    }

    /// The acting user, when role checks apply.
    fn actor(&self) -> Option<&Actor> {
        match self {
            Writer::User(a) => Some(a),
            Writer::Module { .. } => None,
        }
    }

    /// Extra audit detail naming the module.
    fn audit_details(&self, mut details: serde_json::Value) -> serde_json::Value {
        if let (Writer::Module { module, .. }, Some(obj)) = (self, details.as_object_mut()) {
            obj.insert("module".into(), serde_json::json!(module));
        }
        details
    }
}

impl From<&AuthUser> for Actor {
    fn from(u: &AuthUser) -> Self {
        Self {
            id: u.id,
            role: u.role,
        }
    }
}

/// Looks up a content type (not a taxonomy) of the active release or 404s.
/// Merges `extra` into an object's `ext` tail without a new version: the
/// importer's WordPress meta that has no field yet (PLAN §6.2). The API reads
/// only declared `json` fields from `ext`, so these stay out of sight until a
/// field claims them; updates merge `ext`, so edits keep them.
pub async fn merge_ext(
    state: &AppState,
    type_id: &str,
    id: uuid::Uuid,
    extra: &serde_json::Map<String, serde_json::Value>,
) -> ApiResult<()> {
    if extra.is_empty() {
        return Ok(());
    }
    let mut conn = state.pool.acquire().await?;
    merge_ext_in(&mut conn, state, type_id, id, extra).await
}

/// [`merge_ext`] inside the caller's transaction.
pub async fn merge_ext_in(
    conn: &mut sqlx::PgConnection,
    state: &AppState,
    type_id: &str,
    id: uuid::Uuid,
    extra: &serde_json::Map<String, serde_json::Value>,
) -> ApiResult<()> {
    if extra.is_empty() {
        return Ok(());
    }
    let ty = content_type(state, type_id)?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE {} SET ext = ext || $1 WHERE id = $2",
        ty.table()
    )))
    .bind(serde_json::Value::Object(extra.clone()))
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

pub fn content_type(state: &AppState, type_id: &str) -> ApiResult<Arc<ObjectType>> {
    state
        .types()
        .content(type_id)
        .cloned()
        .ok_or_else(ApiError::not_found)
}

/// SQL predicate (on alias `t`) for items anonymous visitors may see.
pub(crate) const PUBLIC_PREDICATE: &str =
    "(t.status = 'published' OR (t.status = 'scheduled' AND t.published_at <= now()))";
