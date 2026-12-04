//! Declared section queries. Each section names the data it needs in its
//! front-matter; the renderer resolves the arguments, runs every distinct query
//! once per page, and hands each section its results.

use std::collections::BTreeMap;

use cms_core::AppState;
use cms_core::error::ApiResult;
use cms_core::objects::batch::{self, Load, Loaded, Payload};
use cms_core::objects::{PublicListQuery, PublicOrder};
use serde_json::{Map, Value as Json, json};
use uuid::Uuid;

use crate::richtext::{RichTextCache, excerpt};
use crate::section::QueryDecl;

/// Per-request values a query argument may reference with `{ context = "…" }`.
#[derive(Debug, Clone, Default)]
pub struct ContextArgs {
    /// The archive's term id, or null.
    pub term_id: Option<Uuid>,
    /// The page number (1-based) from `?page=`.
    pub page_number: u32,
    /// The request path, for pagination links.
    pub path: String,
    /// The search page's query (E03-13).
    pub search: Option<String>,
    /// The item a single-item page shows.
    pub object_id: Option<Uuid>,
}

impl ContextArgs {
    fn get(&self, key: &str) -> Option<Json> {
        match key {
            "term_id" => Some(json!(self.term_id)),
            "page_number" => Some(json!(self.page_number)),
            "path" => Some(json!(self.path)),
            "search" => Some(json!(self.search)),
            "object_id" => Some(json!(self.object_id)),
            _ => None,
        }
    }
}

/// A query with its arguments resolved. Equal queries run once per page.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedQuery {
    pub name: String,
    pub args: Map<String, Json>,
}

/// Every query name the renderer can execute.
pub const KNOWN: [&str; 7] = [
    "commerce.product@1",
    "forms.form@1",
    "pages.top@1",
    "content.latest@1",
    "navigation.menu@1",
    "content.search@1",
    "taxonomy.terms@1",
];

/// Resolves `decl`'s arguments against section settings and request context.
pub fn resolve(
    decl: &QueryDecl,
    settings: &Map<String, Json>,
    ctx: &ContextArgs,
) -> Result<ResolvedQuery, String> {
    let mut args = Map::new();
    for (k, v) in &decl.args {
        let table = v.as_table();
        let reference = |kind: &str| table.and_then(|t| t.get(kind)).and_then(|s| s.as_str());
        let value = if let Some(setting) = reference("setting") {
            settings
                .get(setting)
                .cloned()
                .ok_or_else(|| format!("query arg {k:?} references missing setting {setting:?}"))?
        } else if let Some(key) = reference("context") {
            ctx.get(key)
                .ok_or_else(|| format!("query arg {k:?} references unknown context {key:?}"))?
        } else {
            serde_json::to_value(v).map_err(|e| e.to_string())?
        };
        args.insert(k.clone(), value);
    }
    Ok(ResolvedQuery {
        name: decl.name.clone(),
        args,
    })
}

/// Checks a declaration at theme load: a known name, and references that resolve
/// against the section's settings and the context keys.
pub fn validate(decl: &QueryDecl, settings: &Map<String, Json>) -> Result<(), String> {
    if !KNOWN.contains(&decl.name.as_str()) {
        return Err(format!("unknown query {:?}", decl.name));
    }
    resolve(decl, settings, &ContextArgs::default()).map(|_| ())
}

/// The permission context a declared query's results depend on: part of the
/// query cache key (E15-06), so results never cross from one audience to
/// another. Every query in [`KNOWN`] reads only what anonymous visitors may
/// see (`PUBLIC_PREDICATE` in core), so they are all [`QueryScope::Public`]
/// today; a query that filters by the viewer must return its role or user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryScope {
    Public,
    Role(cms_core::auth::Role),
    User(Uuid),
}

impl QueryScope {
    /// The scope `q` runs in for the current viewer.
    pub fn of(q: &ResolvedQuery) -> Self {
        match q.name.as_str() {
            "pages.top@1" | "content.latest@1" | "navigation.menu@1" | "content.search@1"
            | "taxonomy.terms@1" => QueryScope::Public,
            // Unknown queries never reach here (validated at load); be safe anyway.
            _ => match cms_core::cache::viewer() {
                cms_core::cache::Viewer::Anonymous => QueryScope::Public,
                cms_core::cache::Viewer::User { id, .. } => QueryScope::User(id),
            },
        }
    }
}

/// The query cache key: scope, name and arguments.
pub fn cache_key(q: &ResolvedQuery, scope: QueryScope) -> String {
    let scope = match scope {
        QueryScope::Public => "public".to_string(),
        QueryScope::Role(r) => format!("role:{}", r.as_str()),
        QueryScope::User(id) => format!("user:{id}"),
    };
    format!(
        "{scope}|{}|{}",
        q.name,
        serde_json::Value::Object(q.args.clone())
    )
}

/// Runs one query (see [`execute_all`]).
pub async fn execute(
    state: &AppState,
    cache: &RichTextCache,
    q: &ResolvedQuery,
) -> ApiResult<Json> {
    let mut out = execute_all(state, cache, std::slice::from_ref(q)).await?;
    Ok(out.pop().unwrap_or(Json::Null))
}

fn int(q: &ResolvedQuery, key: &str, default: i64) -> i64 {
    q.args.get(key).and_then(Json::as_i64).unwrap_or(default)
}

fn limit_of(q: &ResolvedQuery, default: i64) -> i64 {
    int(q, "limit", default)
}

/// The list query behind `pages.top@1` (and a menu location with no menu).
fn top_pages_load(limit: i64) -> Load {
    Load::Brief {
        type_id: "core.page".into(),
        query: PublicListQuery {
            top_level: true,
            order: PublicOrder::MenuOrder,
            limit: limit.max(1),
            ..Default::default()
        },
    }
}

/// `pages.top@1` items: `{title, path, children: []}`.
fn top_pages_json(items: &[Json], limit: i64) -> Vec<Json> {
    items
        .iter()
        .take(usize::try_from(limit.max(0)).unwrap_or(0))
        .map(|i| json!({"title": i["title"], "path": i["path"], "children": []}))
        .collect()
}

/// The first-batch load of a query, if it needs one.
fn first_load(q: &ResolvedQuery) -> Result<Option<Load>, cms_core::ApiError> {
    Ok(match q.name.as_str() {
        "pages.top@1" => Some(top_pages_load(limit_of(q, 8))),
        "navigation.menu@1" => Some(Load::MenuLocation {
            location: q
                .args
                .get("location")
                .and_then(Json::as_str)
                .unwrap_or("primary")
                .to_string(),
        }),
        "content.latest@1" => {
            let type_id = q
                .args
                .get("type")
                .and_then(Json::as_str)
                .unwrap_or("core.article");
            let limit = limit_of(q, 10).clamp(1, 50);
            let number = int(q, "page", 1).max(1);
            let term = q
                .args
                .get("term")
                .and_then(Json::as_str)
                .and_then(|s| s.parse().ok());
            let sticky = q
                .args
                .get("sticky")
                .and_then(Json::as_bool)
                .unwrap_or(false);
            Some(Load::Brief {
                type_id: type_id.to_string(),
                query: PublicListQuery {
                    term,
                    // An archive lists its child terms' items too (E03-12).
                    term_children: true,
                    sticky_first: sticky,
                    // One extra row tells us whether a next page exists.
                    limit: limit + 1,
                    offset: (number - 1).saturating_mul(limit),
                    ..Default::default()
                },
            })
        }
        "commerce.product@1" => q
            .args
            .get("product")
            .and_then(Json::as_str)
            .and_then(|s| s.parse().ok())
            .map(|product| Load::Product { product }),
        "forms.form@1" => q
            .args
            .get("slug")
            .and_then(Json::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|slug| Load::Form {
                slug: slug.to_string(),
            }),
        "taxonomy.terms@1" => Some(Load::TaxonomyTerms {
            taxonomy: q
                .args
                .get("taxonomy")
                .and_then(Json::as_str)
                .unwrap_or("core.category")
                .to_string(),
            limit: limit_of(q, 50).clamp(1, 200),
        }),
        "content.search@1" => {
            let text = q.args.get("q").and_then(Json::as_str).unwrap_or("").trim();
            let limit = limit_of(q, 10).clamp(1, 50);
            let number = int(q, "page", 1).max(1);
            (!text.is_empty()).then(|| Load::Search {
                text: text.to_string(),
                // One extra row tells us whether a next page exists.
                limit: limit + 1,
                offset: (number - 1).saturating_mul(limit),
            })
        }
        other => {
            return Err(cms_core::ApiError::internal(format!(
                "unknown query {other}"
            )));
        }
    })
}

/// Runs each distinct query once, as one batch per phase (E03-14): the first
/// batch loads every list, search and menu; the second resolves every menu's
/// items (or the fallback page list) together. At most two SQL round trips
/// however many sections the page has, and none when every result is in the
/// query cache (E15-06).
pub async fn execute_all(
    state: &AppState,
    cache: &RichTextCache,
    queries: &[ResolvedQuery],
) -> ApiResult<Vec<Json>> {
    Ok(execute_all_tagged(state, cache, queries)
        .await?
        .into_iter()
        .map(|(v, _)| v)
        .collect())
}

/// [`execute_all`], with the cache tags each result depends on.
pub async fn execute_all_tagged(
    state: &AppState,
    cache: &RichTextCache,
    queries: &[ResolvedQuery],
) -> ApiResult<Vec<(Json, Vec<String>)>> {
    let caches = &state.cache;
    let use_cache = caches.query_active();
    let mut out: Vec<Option<(Json, Vec<String>)>> = vec![None; queries.len()];
    let keys: Vec<String> = queries
        .iter()
        .map(|q| cache_key(q, QueryScope::of(q)))
        .collect();
    if use_cache {
        caches.check_due();
        for (i, key) in keys.iter().enumerate() {
            if let Some(hit) = caches.queries.get(&caches.inv, key) {
                cms_core::cache::tags(hit.tags.iter().cloned());
                out[i] = Some(((*hit.value).clone(), hit.tags.to_vec()));
            }
        }
    }
    let pending: Vec<usize> = (0..queries.len()).filter(|i| out[*i].is_none()).collect();
    if pending.is_empty() {
        return Ok(out.into_iter().map(Option::unwrap_or_default).collect());
    }
    let start = caches.inv.begin();

    // Phase 1.
    let mut first: Vec<(usize, Load)> = Vec::new();
    for &i in &pending {
        if let Some(l) = first_load(&queries[i])? {
            first.push((i, l));
        }
    }
    let loads: Vec<Load> = first.iter().map(|(_, l)| l.clone()).collect();
    let loaded = batch::load(state, &loads).await?;
    let mut by_query: std::collections::HashMap<usize, Loaded> =
        first.iter().map(|(i, _)| *i).zip(loaded).collect();

    // Phase 2: menus' targets, and the page list where no menu is assigned.
    let navs: Vec<usize> = pending
        .iter()
        .copied()
        .filter(|i| queries[*i].name == "navigation.menu@1")
        .collect();
    let menus: Vec<Option<Vec<cms_core::menus::MenuItem>>> = navs
        .iter()
        .map(|i| match by_query.get(i).map(|l| &l.payload) {
            Some(Payload::Menu(m)) => m.clone(),
            _ => None,
        })
        .collect();
    let item_lists: Vec<&[cms_core::menus::MenuItem]> =
        menus.iter().flatten().map(Vec::as_slice).collect();
    let mut second = batch::menu_link_loads(&item_lists);
    let link_count = second.len();
    let mut fallback_at = std::collections::HashMap::new();
    for (n, i) in navs.iter().enumerate() {
        if menus[n].is_none() {
            fallback_at.insert(*i, second.len());
            second.push(top_pages_load(limit_of(&queries[*i], 8)));
        }
    }
    let second_loaded = batch::load(state, &second).await?;

    for &i in &pending {
        let q = &queries[i];
        let mut tags: Vec<String> = by_query.get(&i).map(|l| l.tags.clone()).unwrap_or_default();
        let result = match q.name.as_str() {
            "pages.top@1" => {
                let items = by_query.remove(&i).map(|l| l.items()).unwrap_or_default();
                json!({ "items": top_pages_json(&items, limit_of(q, 8)) })
            }
            // The menu assigned to `location`, or the top-level pages (`pages.top@1`,
            // capped at `limit`) when none is. Items: `{title, path, children}`;
            // `menu` says whether a menu was used.
            "navigation.menu@1" => {
                let n = navs.iter().position(|x| *x == i).unwrap_or(0);
                match &menus[n] {
                    Some(items) => {
                        tags.extend(
                            second_loaded[..link_count]
                                .iter()
                                .flat_map(|l| l.tags.clone()),
                        );
                        let nav = batch::build_menu(
                            items,
                            &second[..link_count],
                            &second_loaded[..link_count],
                        );
                        let nav = filter_nav(state, serde_json::to_value(nav).unwrap_or_default())
                            .await?;
                        json!({ "items": nav, "menu": true })
                    }
                    None => {
                        let fallback = fallback_at.get(&i).and_then(|at| second_loaded.get(*at));
                        if let Some(l) = fallback {
                            tags.extend(l.tags.clone());
                        }
                        let items = fallback.map(Loaded::items).unwrap_or_default();
                        let nav =
                            filter_nav(state, Json::Array(top_pages_json(&items, limit_of(q, 8))))
                                .await?;
                        json!({ "items": nav, "menu": false })
                    }
                }
            }
            "content.latest@1" => {
                let limit = limit_of(q, 10).clamp(1, 50);
                let number = int(q, "page", 1).max(1);
                let mut items = by_query.remove(&i).map(|l| l.items()).unwrap_or_default();
                let has_next = items.len() > usize::try_from(limit).unwrap_or(usize::MAX);
                items.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
                let items: Vec<Json> = items
                    .iter()
                    .map(|i| {
                        let summary = match i.get("excerpt").and_then(Json::as_str) {
                            Some(e) if !e.trim().is_empty() => e.trim().to_string(),
                            _ => excerpt(&cache.get(i, "body").text, 40),
                        };
                        json!({
                            "title": i["title"],
                            "path": i["path"],
                            "published_at": i["published_at"],
                            "excerpt": summary,
                            "sticky": i.get("sticky").and_then(Json::as_bool).unwrap_or(false),
                        })
                    })
                    .collect();
                let path = q.args.get("path").and_then(Json::as_str).unwrap_or("/");
                let page_link = |n: i64| {
                    if n <= 1 {
                        path.to_string()
                    } else {
                        format!("{path}?page={n}")
                    }
                };
                json!({
                    "items": items,
                    "number": number,
                    "prev_path": (number > 1).then(|| page_link(number - 1)),
                    "next_path": has_next.then(|| page_link(number + 1)),
                })
            }
            "content.search@1" => {
                let text = q.args.get("q").and_then(Json::as_str).unwrap_or("").trim();
                let limit = limit_of(q, 10).clamp(1, 50);
                let number = int(q, "page", 1).max(1);
                let mut items = by_query.remove(&i).map(|l| l.items()).unwrap_or_default();
                let has_next = items.len() > usize::try_from(limit).unwrap_or(usize::MAX);
                items.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
                let items: Vec<Json> = items
                    .iter()
                    .map(|i| {
                        json!({
                            "title": i["title"],
                            "path": i["path"],
                            "type": i["type"],
                            "type_label": i["type_label"],
                            "published_at": i["published_at"],
                            "excerpt": excerpt(i["excerpt"].as_str().unwrap_or(""), 40),
                        })
                    })
                    .collect();
                let encoded: String =
                    url::form_urlencoded::byte_serialize(text.as_bytes()).collect();
                let page_link = |n: i64| {
                    if n <= 1 {
                        format!("/search?q={encoded}")
                    } else {
                        format!("/search?q={encoded}&page={n}")
                    }
                };
                json!({
                    "query": text,
                    "items": items,
                    "number": number,
                    "prev_path": (number > 1).then(|| page_link(number - 1)),
                    "next_path": has_next.then(|| page_link(number + 1)),
                })
            }
            // `{form, action, token, honeypot}`: the form (null when there's
            // no such form), where it posts, and its spam-trap fields
            // (cms_core::forms). The token is the signed render time.
            "forms.form@1" => {
                let form = by_query
                    .remove(&i)
                    .and_then(|l| l.items().into_iter().next());
                match form {
                    Some(mut form) => {
                        // Every key on every field, so strict templates can
                        // test any of them.
                        if let Some(fields) = form["fields"].as_array_mut() {
                            for f in fields.iter_mut().filter_map(Json::as_object_mut) {
                                for (k, empty) in [
                                    ("label", json!("")),
                                    ("required", json!(false)),
                                    ("options", json!([])),
                                    ("multiple", json!(false)),
                                    ("file_types", json!([])),
                                ] {
                                    f.entry(k).or_insert(empty);
                                }
                                for k in [
                                    "min",
                                    "max",
                                    "minlength",
                                    "maxlength",
                                    "placeholder",
                                    "default",
                                    "max_bytes",
                                ] {
                                    f.entry(k).or_insert(Json::Null);
                                }
                            }
                        }
                        let slug = form["slug"].as_str().unwrap_or_default().to_string();
                        let token = cms_core::forms::token(state, &slug, chrono::Utc::now())
                            .map_err(cms_core::ApiError::internal)?;
                        json!({
                            "form": form,
                            "action": format!("/forms/{slug}"),
                            "token": token,
                            "token_field": cms_core::forms::TOKEN,
                            "honeypot": cms_core::forms::HONEYPOT,
                            "return_field": cms_core::forms::RETURN,
                        })
                    }
                    None => json!({ "form": null }),
                }
            }
            // `{enabled, currency, variants, action}`: what can be bought
            // and where the add-to-cart form posts (cms_core::commerce).
            // Prices are formatted in the store's currency; `in_stock` is
            // false only for a tracked variant with nothing left.
            "commerce.product@1" => {
                let found = by_query
                    .remove(&i)
                    .and_then(|l| l.items().into_iter().next());
                match found {
                    Some(p) => {
                        let decimals =
                            u32::try_from(p["decimals"].as_u64().unwrap_or(2)).unwrap_or(2);
                        let fmt = |v: &Json| {
                            v.as_i64()
                                .map(|m| cms_core::commerce::format_minor(m, decimals))
                        };
                        let variants: Vec<Json> = p["variants"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|v| {
                                let price = v["price"].as_i64().unwrap_or(0);
                                let sale = v["sale_price"].as_i64().filter(|s| *s < price);
                                json!({
                                    "id": v["id"],
                                    "title": v["title"],
                                    "sku": v["sku"],
                                    "price": fmt(&json!(sale.unwrap_or(price))),
                                    "regular_price": fmt(&json!(price)),
                                    "on_sale": sale.is_some(),
                                    "in_stock": v["available"].as_i64().is_none_or(|n| n > 0),
                                    "options": if v["options"].is_object() { v["options"].clone() } else { json!({}) },
                                })
                            })
                            .collect();
                        json!({
                            "enabled": p["enabled"],
                            "currency": p["currency"],
                            "variants": variants,
                            "action": "/cart/add",
                        })
                    }
                    None => {
                        json!({ "enabled": false, "currency": "", "variants": [], "action": "/cart/add" })
                    }
                }
            }
            // `{name, path, count}` per term, by name; `max` sizes a cloud.
            "taxonomy.terms@1" => {
                let items = by_query.remove(&i).map(|l| l.items()).unwrap_or_default();
                let max = items
                    .iter()
                    .filter_map(|t| t["count"].as_i64())
                    .max()
                    .unwrap_or(0);
                json!({ "items": items, "max": max })
            }
            other => {
                return Err(cms_core::ApiError::internal(format!(
                    "unknown query {other}"
                )));
            }
        };
        tags.sort();
        tags.dedup();
        if use_cache {
            let collected = cms_core::cache::Collected {
                tags: tags.iter().cloned().collect(),
                no_store: false,
            };
            caches.queries.insert(
                &caches.inv,
                keys[i].clone(),
                std::sync::Arc::new(result.clone()),
                start,
                &collected,
            );
        }
        out[i] = Some((result, tags));
    }
    Ok(out.into_iter().map(Option::unwrap_or_default).collect())
}

/// Collects distinct queries and remembers, per section, which alias maps to which
/// result index.
#[derive(Default)]
pub struct Plan {
    pub distinct: Vec<ResolvedQuery>,
    pub per_section: Vec<BTreeMap<String, usize>>,
}

impl Plan {
    pub fn add_section(&mut self, queries: Vec<(String, ResolvedQuery)>) {
        let mut aliases = BTreeMap::new();
        for (alias, q) in queries {
            let idx = match self.distinct.iter().position(|d| *d == q) {
                Some(i) => i,
                None => {
                    self.distinct.push(q);
                    self.distinct.len() - 1
                }
            };
            aliases.insert(alias, idx);
        }
        self.per_section.push(aliases);
    }
}

/// Runs a navigation list (`{title, path, children}` links) through the
/// `navigation.items.transform@1` filters (E08-08).
async fn filter_nav(state: &AppState, items: Json) -> ApiResult<Json> {
    cms_core::extension::filter::apply(
        state,
        cms_core::extension::registry::NAVIGATION_ITEMS,
        items,
        |_, out| cms_core::menus::valid_nav_items(out),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decl(src: &str) -> QueryDecl {
        toml::from_str(src).unwrap()
    }

    #[test]
    fn resolves_settings_and_context() {
        let d = decl(
            r#"name = "content.latest@1"
args = { type = "core.article", limit = { setting = "count" }, page = { context = "page_number" } }"#,
        );
        let mut settings = Map::new();
        settings.insert("count".into(), json!(5));
        let ctx = ContextArgs {
            page_number: 3,
            ..Default::default()
        };
        let q = resolve(&d, &settings, &ctx).unwrap();
        assert_eq!(q.args["limit"], 5);
        assert_eq!(q.args["page"], 3);
        assert_eq!(q.args["type"], "core.article");
        assert!(validate(&d, &settings).is_ok());
        assert!(validate(&d, &Map::new()).is_err());
        assert!(validate(&decl(r#"name = "nope@1""#), &settings).is_err());
        assert!(
            validate(
                &decl(
                    r#"name = "pages.top@1"
args = { x = { context = "nope" } }"#
                ),
                &settings
            )
            .is_err()
        );
    }

    #[test]
    fn the_permission_scope_is_part_of_the_cache_key() {
        let q = ResolvedQuery {
            name: "content.latest@1".into(),
            args: Map::new(),
        };
        let id = Uuid::now_v7();
        let keys = [
            cache_key(&q, QueryScope::Public),
            cache_key(&q, QueryScope::Role(cms_core::auth::Role::Editor)),
            cache_key(&q, QueryScope::Role(cms_core::auth::Role::Admin)),
            cache_key(&q, QueryScope::User(id)),
            cache_key(&q, QueryScope::User(Uuid::now_v7())),
        ];
        for (i, a) in keys.iter().enumerate() {
            for b in &keys[i + 1..] {
                assert_ne!(a, b);
            }
        }
        // Arguments are part of it too.
        let mut other = q.clone();
        other.args.insert("limit".into(), json!(3));
        assert_ne!(
            cache_key(&q, QueryScope::Public),
            cache_key(&other, QueryScope::Public)
        );
        // Every known query reads only public data.
        for name in KNOWN {
            let q = ResolvedQuery {
                name: name.into(),
                args: Map::new(),
            };
            assert_eq!(QueryScope::of(&q), QueryScope::Public);
        }
    }

    #[test]
    fn plan_dedupes() {
        let q = ResolvedQuery {
            name: "pages.top@1".into(),
            args: Map::new(),
        };
        let mut plan = Plan::default();
        plan.add_section(vec![("a".into(), q.clone())]);
        plan.add_section(vec![("b".into(), q)]);
        assert_eq!(plan.distinct.len(), 1);
        assert_eq!(plan.per_section[1]["b"], 0);
    }
}
