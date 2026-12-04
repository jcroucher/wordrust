//! Per-request query batching (E03-14, PLAN §7 step 4): a page's declared
//! queries go to Postgres as one statement, `SELECT to_jsonb(ARRAY[(q1),
//! (q2), …])`, instead of one round trip each. Each load is a scalar subquery
//! returning jsonb; lists keep their order through `ARRAY(SELECT … ORDER BY
//! …)`. Lookups that depend on a first answer (a menu's items → their
//! targets) go in a second batch, so a page costs at most two round trips
//! however many sections and menu items it has.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use super::read::{PublicListQuery, brief, push_brief_select};
use super::rest::{finish_search, push_search_select, searchable_types};
use super::shape::Shape;
use super::{PUBLIC_PREDICATE, content_type};
use crate::error::ApiResult;
use crate::menus::{self, MenuItem, NavItem};
use crate::routes::LOCALE;
use crate::state::AppState;
use crate::terms;

/// One thing to load.
#[derive(Debug, Clone)]
pub enum Load {
    /// [`super::list_public_brief`].
    Brief {
        type_id: String,
        query: PublicListQuery,
    },
    /// The stored items of the menu assigned to a location.
    MenuLocation { location: String },
    /// Title and canonical path of public items, by id ([`super::public_links`]).
    Links { type_id: String, ids: Vec<Uuid> },
    /// `(id, taxonomy, slug, name)` of terms.
    Terms { ids: Vec<Uuid> },
    /// Every term of a taxonomy by name, with how many items use it (the
    /// `term-list` section; WordPress's Categories and Tag Cloud blocks).
    TaxonomyTerms { taxonomy: String, limit: i64 },
    /// A form's public definition by slug ([`crate::forms`]): the item is
    /// `{slug, title, fields, submit_label, messages}`, none when there's no
    /// such form.
    Form { slug: String },
    /// A product's published variants with their prices and what's left in
    /// stock, and the store's currency ([`crate::commerce`]): one item,
    /// `{enabled, currency, decimals, variants: [...]}`.
    Product { product: Uuid },
    /// [`super::rest::search_public`].
    Search {
        text: String,
        limit: i64,
        offset: i64,
    },
}

/// What a [`Load`] returned, with the cache tags it depends on.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub payload: Payload,
    pub tags: Vec<String>,
}

/// The decoded result of a [`Load`].
#[derive(Debug, Clone)]
pub enum Payload {
    Items(Vec<Value>),
    Menu(Option<Vec<MenuItem>>),
    Links(HashMap<Uuid, (String, String)>),
    Terms(Vec<(Uuid, String, String, String)>),
}

/// Runs every load in one round trip (none when `loads` is empty). The tags
/// are also recorded in the current cache collection ([`crate::cache::tag`]).
pub async fn load(state: &AppState, loads: &[Load]) -> ApiResult<Vec<Loaded>> {
    if loads.is_empty() {
        return Ok(Vec::new());
    }
    let (mut q, plans) = build(state, loads, "")?;
    let row: Value = q.build_query_scalar().fetch_one(&state.pool).await?;
    decode(state, loads, plans, row)
}

/// `EXPLAIN (FORMAT JSON)` of the statement [`load`] sends (the query-plan
/// gate, E15-07).
pub async fn explain(state: &AppState, loads: &[Load]) -> ApiResult<Value> {
    let (mut q, _) = build(state, loads, "EXPLAIN (FORMAT JSON) ")?;
    Ok(q.build_query_scalar().fetch_one(&state.pool).await?)
}

/// (type, tags) per load, for decoding.
type Plans = Vec<(
    Option<std::sync::Arc<cms_schema::model::ObjectType>>,
    Vec<String>,
)>;

fn build(
    state: &AppState,
    loads: &[Load],
    prefix: &str,
) -> ApiResult<(QueryBuilder<Postgres>, Plans)> {
    let types = state.types();
    let mut q = QueryBuilder::<Postgres>::new(prefix);
    q.push("SELECT to_jsonb(ARRAY[");
    let mut plans: Plans = Vec::with_capacity(loads.len());
    for (i, l) in loads.iter().enumerate() {
        if i > 0 {
            q.push(", ");
        }
        match l {
            Load::Brief { type_id, query } => {
                let ty = content_type(state, type_id)?;
                q.push("to_jsonb(ARRAY(");
                push_brief_select(&mut q, &ty, query);
                q.push("))");
                plans.push((Some(ty.clone()), vec![format!("type:{}", ty.id)]));
            }
            Load::MenuLocation { location } => {
                q.push("(SELECT m.items FROM menu_locations l JOIN menus m ON m.id = l.menu_id WHERE l.location = ")
                    .push_bind(location.clone())
                    .push(")");
                plans.push((None, vec!["menus".into()]));
            }
            Load::Links { type_id, ids } => {
                let tags = ids.iter().map(|id| format!("obj:{type_id}:{id}")).collect();
                match types.content(type_id).cloned() {
                    Some(ty) => {
                        let shape = Shape::of(&ty);
                        q.push("to_jsonb(ARRAY(SELECT jsonb_build_array(t.id, ");
                        match shape.title {
                            Some(title) => q.push("coalesce(t.").push(title).push("::text, '')"),
                            None => q.push("''"),
                        };
                        q.push(", r.path) FROM ")
                            .push(&shape.table)
                            .push(" t JOIN routes r ON r.target_id = t.id AND r.target_type = ")
                            .push_bind(ty.id.clone())
                            .push(" AND r.locale = ")
                            .push_bind(LOCALE)
                            .push(" AND r.kind = 'object' WHERE t.id = ANY(")
                            .push_bind(ids.clone())
                            .push(") AND ")
                            .push(PUBLIC_PREDICATE)
                            .push("))");
                    }
                    None => {
                        q.push("'[]'::jsonb");
                    }
                }
                plans.push((None, tags));
            }
            Load::Terms { ids } => {
                q.push("to_jsonb(ARRAY(SELECT jsonb_build_array(id, taxonomy, slug, name) FROM terms WHERE id = ANY(")
                    .push_bind(ids.clone())
                    .push(")))");
                plans.push((None, ids.iter().map(|id| format!("term:{id}")).collect()));
            }
            Load::TaxonomyTerms { taxonomy, limit } => {
                // Counted over items anonymous visitors may see, so a public
                // page never reveals drafts or private posts; a term only
                // unpublished items use isn't listed at all.
                let counted: Vec<_> = types
                    .content_types()
                    .filter(|t| {
                        t.fields.values().any(|f| {
                            f.ty == cms_schema::model::FieldType::Terms
                                && f.taxonomy.as_deref() == Some(taxonomy.as_str())
                        })
                    })
                    .cloned()
                    .collect();
                q.push("to_jsonb(ARRAY(SELECT jsonb_build_array(s.slug, s.name, s.n) FROM (SELECT tt.slug, tt.name, tt.id, (0");
                for ty in &counted {
                    q.push(" + (SELECT count(DISTINCT a.object_id) FROM term_assignments a JOIN ")
                        .push(ty.table())
                        .push(" t ON t.id = a.object_id WHERE a.term_id = tt.id AND a.type = ")
                        .push_bind(ty.id.clone())
                        .push(" AND ")
                        .push(super::PUBLIC_PREDICATE)
                        .push(")");
                }
                q.push(") AS n FROM terms tt WHERE tt.taxonomy = ")
                    .push_bind(taxonomy.clone())
                    .push(") s WHERE s.n > 0 ORDER BY lower(s.name), s.id LIMIT ")
                    .push_bind(*limit)
                    .push("))");
                // New or renamed terms notify `terms`; publishing and
                // assignments change with the items' types.
                let mut tags = vec!["terms".to_string()];
                tags.extend(counted.iter().map(|t| format!("type:{}", t.id)));
                plans.push((None, tags));
            }
            Load::Form { slug } => {
                q.push("to_jsonb(ARRAY(SELECT jsonb_build_object('slug', slug, 'title', title, 'fields', fields, 'submit_label', submit_label, 'messages', messages) FROM forms WHERE slug = ")
                    .push_bind(slug.clone())
                    .push("))");
                plans.push((None, vec!["forms".into()]));
            }
            Load::Product { product } => {
                q.push("to_jsonb(ARRAY(SELECT jsonb_build_object('enabled', s.enabled, 'currency', s.currency, 'decimals', s.decimals, 'variants', COALESCE((SELECT jsonb_agg(jsonb_build_object('id', v.id, 'title', v.title, 'sku', v.sku, 'price', v.price, 'sale_price', v.sale_price, 'options', v.ext->'option_values', 'available', CASE WHEN i.policy = 'deny' THEN GREATEST(i.on_hand - i.reserved, 0) END) ORDER BY v.position, v.title, v.id) FROM obj_commerce_variant v LEFT JOIN commerce_inventory i ON i.variant_id = v.id WHERE v.status = 'published' AND v.product_id = ")
                    .push_bind(*product)
                    .push("), '[]'::jsonb)) FROM commerce_settings s))");
                // Prices change with the variants; stock and the store's
                // settings notify `commerce`.
                plans.push((
                    None,
                    vec!["type:commerce.variant".into(), "commerce".into()],
                ));
            }
            Load::Search {
                text,
                limit,
                offset,
            } => {
                let searchable = searchable_types(&types);
                let tags = searchable
                    .iter()
                    .map(|t| format!("type:{}", t.id))
                    .collect();
                if text.trim().is_empty() || searchable.is_empty() {
                    q.push("'[]'::jsonb");
                } else {
                    q.push("to_jsonb(ARRAY(");
                    push_search_select(&mut q, &searchable, text.trim(), *limit, *offset);
                    q.push("))");
                }
                plans.push((None, tags));
            }
        }
    }
    q.push("])");
    Ok((q, plans))
}

fn decode(state: &AppState, loads: &[Load], plans: Plans, row: Value) -> ApiResult<Vec<Loaded>> {
    let mut values = match row {
        Value::Array(a) => a,
        _ => Vec::new(),
    };
    values.resize(loads.len(), Value::Null);
    let mut out = Vec::with_capacity(loads.len());
    for ((l, (ty, tags)), v) in loads.iter().zip(plans).zip(values) {
        crate::cache::tags(tags.iter().cloned());
        let rows = || match &v {
            Value::Array(a) => a.clone(),
            _ => Vec::new(),
        };
        let value = match l {
            Load::Brief { .. } => {
                let ty = ty.expect("brief loads carry their type");
                Payload::Items(
                    rows()
                        .iter()
                        .filter_map(|r| r.as_object().map(|r| brief(state, &ty, r)))
                        .collect(),
                )
            }
            Load::Search { .. } => Payload::Items(finish_search(rows())),
            Load::Form { .. } | Load::Product { .. } => Payload::Items(rows()),
            Load::MenuLocation { .. } => {
                Payload::Menu(serde_json::from_value::<Vec<MenuItem>>(v.clone()).ok())
            }
            Load::Links { .. } => Payload::Links(
                rows()
                    .iter()
                    .filter_map(|r| {
                        let id = r.get(0)?.as_str()?.parse().ok()?;
                        let title = r.get(1)?.as_str()?.to_string();
                        let path = r.get(2)?.as_str()?.to_string();
                        Some((id, (title, path)))
                    })
                    .collect(),
            ),
            Load::TaxonomyTerms { taxonomy, .. } => Payload::Items(
                rows()
                    .iter()
                    .filter_map(|r| {
                        let slug = r.get(0)?.as_str()?;
                        Some(serde_json::json!({
                            "name": r.get(1)?.as_str()?,
                            "path": crate::terms::archive_path(taxonomy, slug),
                            "count": r.get(2)?.as_i64()?,
                        }))
                    })
                    .collect(),
            ),
            Load::Terms { .. } => Payload::Terms(
                rows()
                    .iter()
                    .filter_map(|r| {
                        Some((
                            r.get(0)?.as_str()?.parse().ok()?,
                            r.get(1)?.as_str()?.to_string(),
                            r.get(2)?.as_str()?.to_string(),
                            r.get(3)?.as_str()?.to_string(),
                        ))
                    })
                    .collect(),
            ),
        };
        out.push(Loaded {
            payload: value,
            tags,
        });
    }
    Ok(out)
}

/// The second-batch loads that resolve the targets of `menus` (every menu's
/// object and term items, grouped by type, in one batch).
pub fn menu_link_loads(menus: &[&[MenuItem]]) -> Vec<Load> {
    let mut objects: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
    let mut term_ids = Vec::new();
    for items in menus {
        menus::collect(items, &mut objects, &mut term_ids);
    }
    let mut loads: Vec<Load> = objects
        .into_iter()
        .map(|(type_id, mut ids)| {
            ids.sort();
            ids.dedup();
            Load::Links { type_id, ids }
        })
        .collect();
    if !term_ids.is_empty() {
        term_ids.sort();
        term_ids.dedup();
        loads.push(Load::Terms { ids: term_ids });
    }
    loads
}

/// Builds the navigation of `items` from the results of [`menu_link_loads`].
pub fn build_menu(items: &[MenuItem], loads: &[Load], loaded: &[Loaded]) -> Vec<NavItem> {
    let mut links: HashMap<(String, Uuid), (String, String)> = HashMap::new();
    for (l, r) in loads.iter().zip(loaded) {
        match (l, &r.payload) {
            (Load::Links { type_id, .. }, Payload::Links(found)) => {
                for (id, link) in found {
                    links.insert((type_id.clone(), *id), link.clone());
                }
            }
            (Load::Terms { .. }, Payload::Terms(rows)) => {
                for (id, taxonomy, slug, name) in rows {
                    if let Some(path) = terms::archive_path(taxonomy, slug) {
                        links.insert((taxonomy.clone(), *id), (name.clone(), path));
                    }
                }
            }
            _ => {}
        }
    }
    menus::build(items, &links)
}

impl Loaded {
    /// The rows of an `Items` result (empty otherwise).
    pub fn items(&self) -> Vec<Value> {
        match &self.payload {
            Payload::Items(v) => v.clone(),
            _ => Vec::new(),
        }
    }
}
