//! Menus (E04-09): named, nested item lists that editors assign to the menu
//! locations a theme declares ([`crate::public::Renderer::menu_locations`]).
//!
//! An item links to a content item (`object`: a page, a post, …), a term
//! archive (`term`) or a custom URL (`url`). References are stored by id and
//! resolved at render time ([`resolve_location`]), so renames and slug changes
//! follow automatically, and an item whose target is gone, trashed or not
//! public drops out (its children move up into its place).
//!
//! The resolved items (or a theme's fallback page links) go through the
//! `navigation.items.transform@1` filters (E08-08) when a theme renders them;
//! [`valid_nav_items`] is the check every filter's output must pass.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::objects;
use crate::state::AppState;
use crate::terms;

/// Deepest nesting accepted (top level is 1).
pub const MAX_DEPTH: usize = 3;
/// Most items in one menu, counting children.
pub const MAX_ITEMS: usize = 200;
const MAX_LABEL: usize = 200;
const MAX_URL: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    /// A content item: `type` + `target`.
    Object,
    /// A term archive: `taxonomy` + `target`.
    Term,
    /// A custom link: `url`.
    Url,
}

/// One stored menu item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuItem {
    /// Shown text. Empty means the target's own title (required for `url`).
    #[serde(default)]
    pub label: String,
    pub kind: ItemKind,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub type_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taxonomy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub children: Vec<MenuItem>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Menu {
    pub id: Uuid,
    pub name: String,
    #[sqlx(json)]
    pub items: Vec<MenuItem>,
    pub version: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A resolved item, as themes get it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NavItem {
    pub title: String,
    /// Site path or absolute URL.
    pub path: String,
    pub children: Vec<NavItem>,
}

macro_rules! columns {
    () => {
        "id, name, items, version, created_at, updated_at"
    };
}

pub async fn list(pool: &PgPool) -> sqlx::Result<Vec<Menu>> {
    sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM menus ORDER BY name, id"
    ))
    .fetch_all(pool)
    .await
}

pub async fn get(pool: &PgPool, id: Uuid) -> ApiResult<Menu> {
    sqlx::query_as(concat!("SELECT ", columns!(), " FROM menus WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(ApiError::not_found)
}

/// Checks a name and item tree against the types and taxonomies that exist.
pub fn validate(state: &AppState, name: &str, items: &[MenuItem]) -> ApiResult<()> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_LABEL {
        return Err(ApiError::field("name", "Use 1–200 characters."));
    }
    let mut count = 0;
    validate_items(state, items, 1, &mut count)
}

fn validate_items(
    state: &AppState,
    items: &[MenuItem],
    depth: usize,
    count: &mut usize,
) -> ApiResult<()> {
    let bad = |m: &str| Err(ApiError::field("items", m.to_string()));
    if depth > MAX_DEPTH && !items.is_empty() {
        return bad("Menus nest at most three levels deep.");
    }
    for item in items {
        *count += 1;
        if *count > MAX_ITEMS {
            return bad("A menu holds at most 200 items.");
        }
        if item.label.chars().count() > MAX_LABEL {
            return bad("Labels are at most 200 characters.");
        }
        match item.kind {
            ItemKind::Object => {
                let known = item
                    .type_id
                    .as_deref()
                    .is_some_and(|t| state.types().content(t).is_some());
                if !known || item.target.is_none() {
                    return bad("A content item needs a type and an item.");
                }
            }
            ItemKind::Term => {
                let known = item
                    .taxonomy
                    .as_deref()
                    .is_some_and(|t| terms::archive_path(t, "x").is_some());
                if !known || item.target.is_none() {
                    return bad("A term item needs a category or tag.");
                }
            }
            ItemKind::Url => {
                let url = item.url.as_deref().unwrap_or_default().trim();
                if item.label.trim().is_empty() {
                    return bad("A custom link needs a label.");
                }
                if !safe_url(url) {
                    return bad(
                        "A custom link needs a site path (starting with /), an http(s) URL or a mailto: address.",
                    );
                }
            }
        }
        validate_items(state, &item.children, depth + 1, count)?;
    }
    Ok(())
}

/// Whether `items` is a `navigation.items.transform@1` value: a list of
/// `{title, path, children}` (nothing else), within the menu limits, every
/// path a safe link ([`safe_url`]) and every title 1–200 characters.
pub fn valid_nav_items(items: &Value) -> bool {
    fn walk(items: &Value, depth: usize, count: &mut usize) -> bool {
        let Some(list) = items.as_array() else {
            return false;
        };
        if depth > MAX_DEPTH && !list.is_empty() {
            return false;
        }
        list.iter().all(|item| {
            *count += 1;
            let Some(map) = item.as_object() else {
                return false;
            };
            let title = map.get("title").and_then(Value::as_str).unwrap_or_default();
            let path = map.get("path").and_then(Value::as_str).unwrap_or_default();
            *count <= MAX_ITEMS
                && map
                    .keys()
                    .all(|k| matches!(k.as_str(), "title" | "path" | "children"))
                && !title.trim().is_empty()
                && title.chars().count() <= MAX_LABEL
                && safe_url(path)
                && walk(
                    map.get("children").unwrap_or(&Value::Array(Vec::new())),
                    depth + 1,
                    count,
                )
        })
    }
    walk(items, 1, &mut 0)
}

/// Site-relative paths, fragments, http(s) and mailto links (the theme's `url`
/// filter allows the same).
fn safe_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    !url.is_empty()
        && url.len() <= MAX_URL
        && !url.chars().any(char::is_control)
        && ((url.starts_with('/') && !url.starts_with("//"))
            || url.starts_with('#')
            || lower.starts_with("https://")
            || lower.starts_with("http://")
            || lower.starts_with("mailto:"))
}

/// Creates a menu (`id: None`) or replaces menu `id` (`version` must match,
/// else 409). Inside the caller's transaction.
pub async fn save(
    conn: &mut PgConnection,
    state: &AppState,
    id: Option<Uuid>,
    version: Option<i32>,
    name: &str,
    items: &[MenuItem],
) -> ApiResult<Menu> {
    validate(state, name, items)?;
    let json = serde_json::to_value(items).map_err(ApiError::internal)?;
    match id {
        None => Ok(sqlx::query_as(concat!(
            "INSERT INTO menus (id, name, items) VALUES ($1, $2, $3) RETURNING ",
            columns!(),
            ""
        ))
        .bind(Uuid::now_v7())
        .bind(name.trim())
        .bind(&json)
        .fetch_one(conn)
        .await?),
        Some(id) => {
            let current: i32 =
                sqlx::query_scalar("SELECT version FROM menus WHERE id = $1 FOR UPDATE")
                    .bind(id)
                    .fetch_optional(&mut *conn)
                    .await?
                    .ok_or_else(ApiError::not_found)?;
            if version.is_some_and(|v| v != current) {
                return Err(ApiError::conflict(
                    "version_conflict",
                    format!(
                        "Someone else saved this menu (version {current}). Reload to see their changes."
                    ),
                ));
            }
            Ok(sqlx::query_as(concat!(
                "UPDATE menus SET name = $2, items = $3, version = version + 1, updated_at = now()
                  WHERE id = $1 RETURNING ",
                columns!(),
                ""
            ))
            .bind(id)
            .bind(name.trim())
            .bind(&json)
            .fetch_one(conn)
            .await?)
        }
    }
}

pub async fn delete(conn: &mut PgConnection, id: Uuid) -> ApiResult<()> {
    let n = sqlx::query("DELETE FROM menus WHERE id = $1")
        .bind(id)
        .execute(conn)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(())
}

/// The location → menu assignments.
pub async fn assignments(pool: &PgPool) -> sqlx::Result<BTreeMap<String, Uuid>> {
    let rows: Vec<(String, Uuid)> = sqlx::query_as("SELECT location, menu_id FROM menu_locations")
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().collect())
}

/// Assigns a menu to a location, or clears it with `None`.
pub async fn assign(conn: &mut PgConnection, location: &str, menu: Option<Uuid>) -> ApiResult<()> {
    match menu {
        Some(id) => {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM menus WHERE id = $1)")
                    .bind(id)
                    .fetch_one(&mut *conn)
                    .await?;
            if !exists {
                return Err(ApiError::field("menu_id", "That menu doesn't exist."));
            }
            sqlx::query(
                "INSERT INTO menu_locations (location, menu_id) VALUES ($1, $2)
                 ON CONFLICT (location) DO UPDATE SET menu_id = EXCLUDED.menu_id, updated_at = now()",
            )
            .bind(location)
            .bind(id)
            .execute(conn)
            .await?;
        }
        None => {
            sqlx::query("DELETE FROM menu_locations WHERE location = $1")
                .bind(location)
                .execute(conn)
                .await?;
        }
    }
    Ok(())
}

/// The resolved items of the menu assigned to `location`, or `None` when no
/// menu is assigned (themes then fall back to their own navigation). Costs one
/// query for the menu, one per referenced content type and one for terms.
pub async fn resolve_location(state: &AppState, location: &str) -> ApiResult<Option<Vec<NavItem>>> {
    crate::cache::tag("menus");
    let row: Option<(sqlx::types::Json<Vec<MenuItem>>,)> = sqlx::query_as(
        "SELECT m.items FROM menu_locations l JOIN menus m ON m.id = l.menu_id WHERE l.location = $1",
    )
    .bind(location)
    .fetch_optional(&state.pool)
    .await?;
    let Some((items,)) = row else {
        return Ok(None);
    };
    Ok(Some(resolve(state, &items.0).await?))
}

/// Resolves stored items to links, dropping those whose target isn't public.
pub async fn resolve(state: &AppState, items: &[MenuItem]) -> ApiResult<Vec<NavItem>> {
    let mut objects_by_type: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
    let mut term_ids = Vec::new();
    collect(items, &mut objects_by_type, &mut term_ids);
    let mut links: HashMap<(String, Uuid), (String, String)> = HashMap::new();
    for (type_id, ids) in &objects_by_type {
        for (id, link) in objects::public_links(state, type_id, ids).await? {
            links.insert((type_id.clone(), id), link);
        }
    }
    if !term_ids.is_empty() {
        crate::cache::tags(term_ids.iter().map(|t| format!("term:{t}")));
        let rows: Vec<(Uuid, String, String, String)> =
            sqlx::query_as("SELECT id, taxonomy, slug, name FROM terms WHERE id = ANY($1)")
                .bind(&term_ids)
                .fetch_all(&state.pool)
                .await?;
        for (id, taxonomy, slug, name) in rows {
            if let Some(path) = terms::archive_path(&taxonomy, &slug) {
                links.insert((taxonomy, id), (name, path));
            }
        }
    }
    Ok(build(items, &links))
}

pub fn collect(
    items: &[MenuItem],
    objects: &mut BTreeMap<String, Vec<Uuid>>,
    terms: &mut Vec<Uuid>,
) {
    for item in items {
        match (item.kind, &item.type_id, &item.taxonomy, item.target) {
            (ItemKind::Object, Some(t), _, Some(id)) => {
                objects.entry(t.clone()).or_default().push(id)
            }
            (ItemKind::Term, _, Some(_), Some(id)) => terms.push(id),
            _ => {}
        }
        collect(&item.children, objects, terms);
    }
}

pub fn build(
    items: &[MenuItem],
    links: &HashMap<(String, Uuid), (String, String)>,
) -> Vec<NavItem> {
    let mut out = Vec::new();
    for item in items {
        let children = build(&item.children, links);
        let target = match (item.kind, &item.type_id, &item.taxonomy, item.target) {
            (ItemKind::Object, Some(t), _, Some(id)) => links.get(&(t.clone(), id)).cloned(),
            (ItemKind::Term, _, Some(t), Some(id)) => links.get(&(t.clone(), id)).cloned(),
            (ItemKind::Url, ..) => item
                .url
                .as_deref()
                .filter(|u| safe_url(u))
                .map(|u| (String::new(), u.to_string())),
            _ => None,
        };
        match target {
            Some((title, path)) => out.push(NavItem {
                title: if item.label.trim().is_empty() {
                    title
                } else {
                    item.label.trim().to_string()
                },
                path,
                children,
            }),
            // A gone target drops out; its children take its place.
            None => out.extend(children),
        }
    }
    out
}

/// The menu as JSON for the API.
pub fn to_json(menu: &Menu) -> Value {
    serde_json::to_value(menu).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(id: Uuid, label: &str, children: Vec<MenuItem>) -> MenuItem {
        MenuItem {
            label: label.into(),
            kind: ItemKind::Object,
            type_id: Some("core.page".into()),
            taxonomy: None,
            target: Some(id),
            url: None,
            children,
        }
    }

    #[test]
    fn missing_targets_drop_out_and_children_move_up() {
        let (a, gone, c) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let items = vec![
            object(a, "", vec![]),
            object(gone, "Gone", vec![object(c, "Kept", vec![])]),
        ];
        let mut links = HashMap::new();
        links.insert(
            ("core.page".to_string(), a),
            ("About".to_string(), "/about".to_string()),
        );
        links.insert(
            ("core.page".to_string(), c),
            ("Team".to_string(), "/team".to_string()),
        );
        let nav = build(&items, &links);
        assert_eq!(
            nav,
            vec![
                NavItem {
                    title: "About".into(),
                    path: "/about".into(),
                    children: vec![]
                },
                NavItem {
                    title: "Kept".into(),
                    path: "/team".into(),
                    children: vec![]
                },
            ]
        );
    }

    #[test]
    fn urls_are_checked() {
        assert!(safe_url("/about"));
        assert!(safe_url("https://example.org"));
        assert!(safe_url("mailto:a@example.org"));
        assert!(!safe_url("javascript:alert(1)"));
        assert!(!safe_url("//evil.example"));
        assert!(!safe_url(""));
    }

    #[test]
    fn items_round_trip_as_json() {
        let json = serde_json::json!([{
            "label": "Docs", "kind": "url", "url": "https://example.org/docs",
            "children": [{ "kind": "term", "taxonomy": "core.category", "target": Uuid::nil() }]
        }]);
        let items: Vec<MenuItem> = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(items[0].children[0].kind, ItemKind::Term);
        let back = serde_json::to_value(&items).unwrap();
        assert_eq!(back[0]["url"], json[0]["url"]);
        assert!(
            serde_json::from_value::<Vec<MenuItem>>(
                serde_json::json!([{ "kind": "url", "bogus": 1 }])
            )
            .is_err()
        );
    }
}
