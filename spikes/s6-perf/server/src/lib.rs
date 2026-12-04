//! S6 perf prototype (E00-14). Just enough of a CMS request path to measure the six
//! PLAN §7 scenarios with the real spike pieces:
//! - S2 generated per-type tables (`cms-schema`)
//! - S4 sections, JSON templates, declared-query prefetch and the Tiptap renderer (`s4-sections`)
//! - S1 Wasmtime host for the module filter (`s1-host`)
//!
//! Throwaway; see `docs/research/spikes/s6-perf.md`.

pub mod seed;

use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use hdrhistogram::Histogram;
use s4_sections::{
    Cacheability, JsonTemplate, QueryExecutor, ResolvedQuery, SectionInstance, Theme,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use sqlx::PgPool;

const SLUG: &str = "__slug__";
const USER: &str = "__user__";
/// Filters get a 2 ms budget in PLAN §7; under load the 1 ms epoch ticker can lag, so
/// the spike uses 20 ticks and records the real latency instead.
const FILTER_DEADLINE_TICKS: u64 = 20;

/// One page type: its sections and, per section, the queries it declares
/// (with `__slug__`/`__user__` placeholders), planned once at startup.
pub struct PagePlan {
    sections: Vec<SectionInstance>,
    queries: Vec<Vec<ResolvedQuery>>,
    cache: Vec<Cacheability>,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub user_id: String,
    pub name: String,
    pub role: &'static str,
}

pub struct AppState {
    pub pool: PgPool,
    theme: Theme,
    article: PagePlan,
    account: PagePlan,
    /// Tier 1: full-page cache for anonymous traffic.
    page_cache: moka::future::Cache<String, Bytes>,
    /// Tier 2: per-section fragments (public and per-role).
    fragments: moka::sync::Cache<String, Arc<str>>,
    sessions: moka::sync::Cache<String, Session>,
    /// Tier 3: rendered rich-text HTML per object id + version (None = disabled).
    richtext_cache: Option<moka::sync::Cache<String, Arc<str>>>,
    engine: wasmtime::Engine,
    module: s1_host::LoadedModule,
    /// In-process latency of every module filter call (instantiate + call + drop).
    pub filter_hist: Mutex<Histogram<u64>>,
    _ticker: s1_host::EpochTicker,
}

pub struct Config {
    pub theme_dirs: Vec<std::path::PathBuf>,
    pub fixture_wasm: std::path::PathBuf,
    pub module_pool: u32,
    /// PLAN §7 tier 3. `S6_RICHTEXT_CACHE=0` passes the raw AST to templates instead.
    pub richtext_cache: bool,
}

impl Config {
    pub fn from_env() -> Self {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        Self {
            theme_dirs: vec![root.join("../s4-render/theme"), root.join("theme")],
            fixture_wasm: std::env::var("S6_FIXTURE_WASM")
                .map(Into::into)
                .unwrap_or_else(|_| root.join("target/wasm32-wasip2/release/fixture.wasm")),
            module_pool: std::env::var("S6_MODULE_POOL")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(512),
            richtext_cache: std::env::var("S6_RICHTEXT_CACHE")
                .map(|v| v != "0")
                .unwrap_or(true),
        }
    }
}

pub fn database_url() -> String {
    std::env::var("S6_DATABASE_URL").unwrap_or_else(|_| {
        let user = std::env::var("USER").unwrap_or_else(|_| "postgres".into());
        format!("postgres://{user}@localhost/wordrust_spike_s6?host=/tmp")
    })
}

fn load_theme(dirs: &[std::path::PathBuf]) -> Theme {
    let mut theme = Theme::new();
    for dir in dirs {
        for entry in std::fs::read_dir(dir.join("sections")).expect("theme dir") {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|x| x == "jinja") {
                let kind = path.file_stem().unwrap().to_string_lossy().to_string();
                theme
                    .add_section(&kind, &std::fs::read_to_string(&path).unwrap())
                    .unwrap();
            }
        }
    }
    theme
}

fn section(id: &str, kind: &str, settings: Json) -> SectionInstance {
    serde_json::from_value(json!({ "id": id, "type": kind, "settings": settings })).unwrap()
}

fn doc(text: &str) -> Json {
    json!({ "type": "doc", "content": [ { "type": "paragraph", "content": [ { "type": "text", "text": text } ] } ] })
}

/// Article page: 5 sections, 2 distinct declared queries (`content.by_slug@1` is declared
/// by two sections and deduplicated; `content.latest@1`).
fn article_sections(richtext_cache: bool) -> Vec<SectionInstance> {
    let body = if richtext_cache {
        "article-body-html"
    } else {
        "article-body"
    };
    vec![
        section("header", "article-header", json!({ "slug": SLUG })),
        section("body", body, json!({ "slug": SLUG })),
        section(
            "related",
            "latest-articles",
            json!({ "heading": "More news", "count": 5 }),
        ),
        section(
            "cta",
            "rich-text",
            json!({ "body": doc("Subscribe to our newsletter for weekly updates.") }),
        ),
        section(
            "footer",
            "rich-text",
            json!({ "body": doc("© Community Gallery. All rights reserved.") }),
        ),
    ]
}

/// Logged-in page: a personalised section plus public/per-role sections that come from
/// the fragment cache once warm.
fn account_sections() -> Vec<SectionInstance> {
    vec![
        section(
            "hero",
            "hero",
            json!({ "heading": "Your gallery", "height": "short" }),
        ),
        section("mine", "personal", json!({ "user_id": USER })),
        section(
            "upcoming",
            "upcoming-events",
            json!({ "heading": "Coming up", "count": 3 }),
        ),
        section("news", "latest-articles", json!({ "count": 5 })),
        section(
            "about",
            "rich-text",
            json!({ "body": doc("Members get early booking for every event.") }),
        ),
    ]
}

/// Records the queries a render asks for, answering with a shape every template accepts.
#[derive(Default)]
struct Recorder(RefCell<Vec<ResolvedQuery>>);

impl QueryExecutor for Recorder {
    fn execute_batch(&self, queries: &[ResolvedQuery]) -> Vec<Json> {
        self.0.borrow_mut().extend(queries.iter().cloned());
        let item =
            json!({ "title": "t", "url": "/t", "starts_at": "s", "venue": null, "excerpt": "e" });
        let article = json!({ "title": "t", "published_at": "p", "excerpt": null, "body": doc("x"), "body_html": "<p>x</p>" });
        queries
            .iter()
            .map(|_| json!({ "items": [item], "next_cursor": null, "name": "n", "item": article }))
            .collect()
    }
}

fn plan(theme: &Theme, sections: Vec<SectionInstance>) -> PagePlan {
    let mut queries = Vec::new();
    let mut cache = Vec::new();
    for s in &sections {
        let rec = Recorder::default();
        let tpl = JsonTemplate {
            layout: None,
            sections: vec![s.clone()],
        };
        theme
            .render_page(&tpl, &rec)
            .unwrap_or_else(|e| panic!("planning {}: {e:?}", s.id));
        queries.push(rec.0.into_inner());
        cache.push(theme.schema(&s.kind).unwrap().cache);
    }
    PagePlan {
        sections,
        queries,
        cache,
    }
}

/// Answers a render from results fetched before it started.
struct Prefetched(Vec<(ResolvedQuery, Json)>);

impl QueryExecutor for Prefetched {
    fn execute_batch(&self, queries: &[ResolvedQuery]) -> Vec<Json> {
        queries
            .iter()
            .map(|q| {
                self.0
                    .iter()
                    .find(|(k, _)| k == q)
                    .map(|(_, v)| v.clone())
                    .unwrap_or(Json::Null)
            })
            .collect()
    }
}

fn substitute(q: &ResolvedQuery, slug: &str, user: &str) -> ResolvedQuery {
    ResolvedQuery {
        name: q.name.clone(),
        args: q.args.replace(SLUG, slug).replace(USER, user),
    }
}

fn substitute_section(s: &SectionInstance, slug: &str, user: &str) -> SectionInstance {
    let mut s = s.clone();
    for v in s.settings.values_mut() {
        if v == SLUG {
            *v = Json::from(slug);
        } else if v == USER {
            *v = Json::from(user);
        }
    }
    s
}

#[derive(Debug)]
pub enum AppError {
    NotFound,
    Unauthorized,
    Internal(String),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        match self {
            AppError::NotFound => (StatusCode::NOT_FOUND, "not found").into_response(),
            AppError::Unauthorized => (StatusCode::UNAUTHORIZED, "login required").into_response(),
            AppError::Internal(e) => {
                eprintln!("error: {e}");
                (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
            }
        }
    }
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        AppError::Internal(e.to_string())
    }
}

#[derive(sqlx::FromRow, Serialize)]
pub struct ArticleSummary {
    pub title: String,
    pub slug: String,
    pub excerpt: Option<String>,
    pub published_at: String,
}

pub async fn latest_articles(
    pool: &PgPool,
    limit: i64,
) -> Result<Vec<ArticleSummary>, sqlx::Error> {
    sqlx::query_as::<_, ArticleSummary>(r#"SELECT title, slug, excerpt, to_char(published_at at time zone 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS published_at FROM obj_core_article WHERE status = 'published' AND locale = 'en' ORDER BY obj_core_article.published_at DESC LIMIT $1"#)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Core's query layer for the declared queries the spike's sections use.
///
/// ORDER BY columns are table-qualified on purpose: an unqualified `ORDER BY published_at`
/// binds to the `to_char(...) AS published_at` output alias, sorts text, and silently
/// turns an index scan into a seq scan + sort (S6 finding).
async fn run_query(
    pool: &PgPool,
    richtext: Option<&moka::sync::Cache<String, Arc<str>>>,
    q: &ResolvedQuery,
) -> Result<Json, AppError> {
    let args: Json =
        serde_json::from_str(&q.args).map_err(|e| AppError::Internal(e.to_string()))?;
    let limit = args["limit"].as_i64().unwrap_or(5);
    Ok(match q.name.as_str() {
        "content.by_slug@1" => {
            let row: Option<(String, i32, String, String, Option<String>, Option<Json>)> = sqlx::query_as(r#"SELECT id::text, version, title, to_char(published_at at time zone 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"'), excerpt, body FROM obj_core_article WHERE locale = 'en' AND slug = $1 AND status = 'published'"#)
            .bind(args["slug"].as_str().unwrap_or_default())
            .fetch_optional(pool)
            .await?;
            match row {
                Some((id, version, title, published_at, excerpt, body)) => {
                    let body = body.unwrap_or_else(|| doc(""));
                    match richtext {
                        // The AST never enters the template context; sections get cached HTML.
                        Some(cache) => {
                            let key = format!("{id}:{version}:body");
                            let html = match cache.get(&key) {
                                Some(h) => h,
                                None => {
                                    let node: cms_richtext::Node = serde_json::from_value(body)
                                        .map_err(|e| AppError::Internal(e.to_string()))?;
                                    let h: Arc<str> = Arc::from(cms_richtext::render(&node));
                                    cache.insert(key, h.clone());
                                    h
                                }
                            };
                            json!({ "item": { "title": title, "published_at": published_at, "excerpt": excerpt, "body_html": &*html } })
                        }
                        None => {
                            json!({ "item": { "title": title, "published_at": published_at, "excerpt": excerpt, "body": body } })
                        }
                    }
                }
                None => json!({ "item": null }),
            }
        }
        "content.latest@1" => {
            let items: Vec<Json> = latest_articles(pool, limit)
                .await?
                .into_iter()
                .map(|a| json!({ "title": a.title, "url": format!("/news/{}", a.slug), "excerpt": a.excerpt }))
                .collect();
            json!({ "items": items, "next_cursor": null })
        }
        "events.upcoming@1" => {
            let rows: Vec<(String, String, String, Option<String>)> = sqlx::query_as(r#"SELECT e.title, e.slug, to_char(e.starts_at at time zone 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"'), v.name FROM obj_events_event e LEFT JOIN obj_events_venue v ON v.id = e.venue_id WHERE e.status = 'published' AND e.starts_at > now() ORDER BY e.starts_at LIMIT $1"#)
            .bind(limit)
            .fetch_all(pool)
            .await?;
            let items: Vec<Json> = rows
                .into_iter()
                .map(|(title, slug, starts_at, venue)| json!({ "title": title, "url": format!("/events/{slug}"), "starts_at": starts_at, "venue": venue }))
                .collect();
            json!({ "items": items, "next_cursor": null })
        }
        "rsvps.mine@1" => {
            let user = args["user"].as_str().unwrap_or_default();
            let rows: Vec<(String, String, String)> = sqlx::query_as(r#"SELECT e.title, e.slug, to_char(e.starts_at at time zone 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM obj_events_rsvp r JOIN obj_events_event e ON e.id = r.event_id WHERE r.user_id = $1::uuid AND r.deleted_at IS NULL ORDER BY e.starts_at LIMIT 5"#)
            .bind(user)
            .fetch_all(pool)
            .await?;
            let name: Option<String> =
                sqlx::query_scalar("SELECT name FROM users WHERE id = $1::uuid")
                    .bind(user)
                    .fetch_optional(pool)
                    .await?
                    .flatten();
            let items: Vec<Json> = rows
                .into_iter()
                .map(|(title, slug, starts_at)| json!({ "title": title, "url": format!("/events/{slug}"), "starts_at": starts_at }))
                .collect();
            json!({ "items": items, "next_cursor": null, "name": name.unwrap_or_default() })
        }
        other => return Err(AppError::Internal(format!("undeclared query {other}"))),
    })
}

/// Runs every distinct query concurrently on the pool (one round trip each, in parallel).
async fn prefetch(
    pool: &PgPool,
    richtext: Option<&moka::sync::Cache<String, Arc<str>>>,
    queries: Vec<ResolvedQuery>,
) -> Result<Prefetched, AppError> {
    let mut distinct: Vec<ResolvedQuery> = Vec::new();
    for q in queries {
        if !distinct.contains(&q) {
            distinct.push(q);
        }
    }
    let results =
        futures::future::try_join_all(distinct.iter().map(|q| run_query(pool, richtext, q)))
            .await?;
    Ok(Prefetched(distinct.into_iter().zip(results).collect()))
}

fn layout(title: &str, nav: &str, body: &str) -> String {
    let title = title.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\
         <title>{title}</title></head><body>{nav}<main>\n{body}\n</main></body></html>\n"
    )
}

fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn cms_richtext_render(json: &str) -> String {
    cms_richtext::render(&cms_richtext::parse(json).unwrap())
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct NavItem {
    pub label: String,
    pub url: String,
}

impl AppState {
    pub async fn new(pool: PgPool, cfg: Config) -> Self {
        let theme = load_theme(&cfg.theme_dirs);
        let article = plan(&theme, article_sections(cfg.richtext_cache));
        let account = plan(&theme, account_sections());
        let engine = s1_host::engine(cfg.module_pool).expect("engine");
        let ticker = s1_host::EpochTicker::start(&engine);
        let wasm = std::fs::read(&cfg.fixture_wasm).unwrap_or_else(|e| {
            panic!(
                "{}: {e} (run ./run.sh build first)",
                cfg.fixture_wasm.display()
            )
        });
        let module = s1_host::LoadedModule::load(&engine, &wasm, &s1_host::Capabilities::default())
            .expect("module");

        let sessions = moka::sync::Cache::builder().max_capacity(100_000).build();
        let users: Vec<(String,)> =
            sqlx::query_as("SELECT id::text FROM users ORDER BY email LIMIT 100")
                .fetch_all(&pool)
                .await
                .expect("users (run seed first)");
        for (i, (id,)) in users.into_iter().enumerate() {
            let name: Option<String> =
                sqlx::query_scalar("SELECT name FROM users WHERE id = $1::uuid")
                    .bind(&id)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            sessions.insert(
                format!("sess-{}", i + 1),
                Session {
                    user_id: id,
                    name: name.unwrap_or_default(),
                    role: "member",
                },
            );
        }

        Self {
            pool,
            theme,
            article,
            account,
            page_cache: moka::future::Cache::builder().max_capacity(50_000).build(),
            fragments: moka::sync::Cache::builder().max_capacity(100_000).build(),
            sessions,
            richtext_cache: cfg
                .richtext_cache
                .then(|| moka::sync::Cache::builder().max_capacity(50_000).build()),
            engine,
            module,
            filter_hist: Mutex::new(Histogram::new(3).unwrap()),
            _ticker: ticker,
        }
    }

    /// Phase timings for one uncached article render: (prefetch, render) in µs. Diagnostics only.
    pub async fn profile_article(&self, slug: &str) -> (u64, u64) {
        let t0 = Instant::now();
        let queries = self
            .article
            .queries
            .iter()
            .flatten()
            .map(|q| substitute(q, slug, ""))
            .collect();
        let data = prefetch(&self.pool, self.richtext_cache.as_ref(), queries)
            .await
            .unwrap();
        let t1 = Instant::now();
        let sections = self
            .article
            .sections
            .iter()
            .map(|s| substitute_section(s, slug, ""))
            .collect();
        let rendered = self
            .theme
            .render_page(
                &JsonTemplate {
                    layout: None,
                    sections,
                },
                &data,
            )
            .unwrap();
        std::hint::black_box(s4_sections::concat(&rendered));
        (
            (t1 - t0).as_micros() as u64,
            t1.elapsed().as_micros() as u64,
        )
    }

    /// Diagnostics: µs to render each article section alone, from prefetched data.
    pub async fn profile_sections(&self, slug: &str) -> Vec<(String, u64)> {
        let queries = self
            .article
            .queries
            .iter()
            .flatten()
            .map(|q| substitute(q, slug, ""))
            .collect();
        let data = prefetch(&self.pool, self.richtext_cache.as_ref(), queries)
            .await
            .unwrap();
        let mut out = Vec::new();
        for s in &self.article.sections {
            let t = Instant::now();
            let tpl = JsonTemplate {
                layout: None,
                sections: vec![substitute_section(s, slug, "")],
            };
            std::hint::black_box(self.theme.render_page(&tpl, &data).unwrap());
            out.push((s.id.clone(), t.elapsed().as_micros() as u64));
        }
        let body = &data
            .0
            .iter()
            .find(|(q, _)| q.name == "content.by_slug@1")
            .unwrap()
            .1["item"]["body"];
        if !body.is_null() {
            let body = body.to_string();
            let t = Instant::now();
            std::hint::black_box(cms_richtext_render(&body));
            out.push((
                "richtext parse+render only".into(),
                t.elapsed().as_micros() as u64,
            ));
        }
        out
    }

    async fn render_article(&self, slug: &str) -> Result<String, AppError> {
        if !valid_slug(slug) {
            return Err(AppError::NotFound);
        }
        let queries = self
            .article
            .queries
            .iter()
            .flatten()
            .map(|q| substitute(q, slug, ""))
            .collect();
        let data = prefetch(&self.pool, self.richtext_cache.as_ref(), queries).await?;
        let title = match data.0.iter().find(|(q, _)| q.name == "content.by_slug@1") {
            Some((_, v)) if !v["item"].is_null() => {
                v["item"]["title"].as_str().unwrap_or_default().to_string()
            }
            _ => return Err(AppError::NotFound),
        };
        let sections = self
            .article
            .sections
            .iter()
            .map(|s| substitute_section(s, slug, ""))
            .collect();
        let rendered = self
            .theme
            .render_page(
                &JsonTemplate {
                    layout: None,
                    sections,
                },
                &data,
            )
            .map_err(|e| AppError::Internal(format!("{e:?}")))?;
        Ok(layout(&title, "", &s4_sections::concat(&rendered)))
    }

    /// One module filter call (fresh store from `InstancePre`, call, drop), timed.
    pub async fn module_filter(&self, input: &[u8]) -> Result<Vec<u8>, AppError> {
        let started = Instant::now();
        let mut store = wasmtime::Store::new(&self.engine, s1_host::HostState::new());
        store.set_epoch_deadline(FILTER_DEADLINE_TICKS);
        store.epoch_deadline_trap();
        let instance = self
            .module
            .pre
            .instantiate_async(&mut store)
            .await
            .map_err(|e| AppError::Internal(e.to_string()))?;
        let out = instance
            .cms_guest_handlers()
            .call_run_filter(
                &mut store,
                &s1_host::invocation(),
                "navigation.items.transform@1",
                &input.to_vec(),
            )
            .await
            .map_err(|e| AppError::Internal(format!("trap: {e}")))?
            .map_err(|e| AppError::Internal(e.message))?;
        drop(store);
        let _ = self
            .filter_hist
            .lock()
            .unwrap()
            .record(started.elapsed().as_nanos() as u64);
        Ok(out)
    }

    async fn render_account(&self, session: &Session) -> Result<String, AppError> {
        // Navigation passes through one module filter (CBOR payload, PLAN §8.2).
        let nav = vec![
            NavItem {
                label: "Home".into(),
                url: "/".into(),
            },
            NavItem {
                label: "Events".into(),
                url: "/events".into(),
            },
            NavItem {
                label: "News".into(),
                url: "/news".into(),
            },
            NavItem {
                label: "Account".into(),
                url: "/account".into(),
            },
        ];
        let filtered: Vec<NavItem> = minicbor_serde::from_slice(
            &self
                .module_filter(&minicbor_serde::to_vec(&nav).unwrap())
                .await?,
        )
        .map_err(|e| AppError::Internal(e.to_string()))?;
        let mut nav_html = String::from("<nav><ul>");
        for item in &filtered {
            let esc = |s: &str| {
                s.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('"', "&quot;")
            };
            nav_html.push_str(&format!(
                "<li><a href=\"{}\">{}</a></li>",
                esc(&item.url),
                esc(&item.label)
            ));
        }
        nav_html.push_str("</ul></nav>");

        // Fragment cache: public and per-role sections are reused; per-user ones always render.
        let plan = &self.account;
        let mut parts: Vec<Option<Arc<str>>> = vec![None; plan.sections.len()];
        let mut todo = Vec::new();
        let mut queries = Vec::new();
        for (i, s) in plan.sections.iter().enumerate() {
            let key = match plan.cache[i] {
                Cacheability::Public => Some(format!("{}|public", s.id)),
                Cacheability::PerRole => Some(format!("{}|role:{}", s.id, session.role)),
                _ => None,
            };
            if let Some(hit) = key.as_ref().and_then(|k| self.fragments.get(k)) {
                parts[i] = Some(hit);
                continue;
            }
            todo.push((i, key, substitute_section(s, "", &session.user_id)));
            queries.extend(
                plan.queries[i]
                    .iter()
                    .map(|q| substitute(q, "", &session.user_id)),
            );
        }
        let data = prefetch(&self.pool, self.richtext_cache.as_ref(), queries).await?;
        let tpl = JsonTemplate {
            layout: None,
            sections: todo.iter().map(|(_, _, s)| s.clone()).collect(),
        };
        let rendered = self
            .theme
            .render_page(&tpl, &data)
            .map_err(|e| AppError::Internal(format!("{e:?}")))?;
        for ((i, key, _), r) in todo.into_iter().zip(rendered) {
            let html: Arc<str> = Arc::from(r.html);
            if let Some(k) = key {
                self.fragments.insert(k, html.clone());
            }
            parts[i] = Some(html);
        }
        let body: Vec<&str> = parts.iter().map(|p| p.as_deref().unwrap()).collect();
        Ok(layout("Your account", &nav_html, &body.join("\n")))
    }

    pub fn module_stats(&self) -> Json {
        let h = self.filter_hist.lock().unwrap();
        let us = |v: u64| v as f64 / 1000.0;
        json!({
            "count": h.len(),
            "p50_us": us(h.value_at_quantile(0.5)),
            "p95_us": us(h.value_at_quantile(0.95)),
            "p99_us": us(h.value_at_quantile(0.99)),
            "p999_us": us(h.value_at_quantile(0.999)),
            "max_us": us(h.max()),
        })
    }
}

fn html(body: impl Into<Bytes>, cache: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, cache),
        ],
        body.into(),
    )
        .into_response()
}

async fn cached_article(
    State(app): State<Arc<AppState>>,
    Path(slug): Path<String>,
) -> Result<Response, AppError> {
    let key = format!("/news/{slug}");
    if let Some(hit) = app.page_cache.get(&key).await {
        return Ok(html(hit, "public, max-age=60"));
    }
    let page = Bytes::from(app.render_article(&slug).await?);
    app.page_cache.insert(key, page.clone()).await;
    Ok(html(page, "public, max-age=60"))
}

async fn uncached_article(
    State(app): State<Arc<AppState>>,
    Path(slug): Path<String>,
) -> Result<Response, AppError> {
    Ok(html(app.render_article(&slug).await?, "no-store"))
}

async fn account(
    State(app): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let token = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| {
            c.split(';')
                .map(str::trim)
                .find_map(|kv| kv.strip_prefix("session="))
        })
        .ok_or(AppError::Unauthorized)?;
    let session = app.sessions.get(token).ok_or(AppError::Unauthorized)?;
    Ok(html(
        app.render_account(&session).await?,
        "private, no-store",
    ))
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<i64>,
}

async fn api_latest(
    State(app): State<Arc<AppState>>,
    Query(q): Query<LimitQuery>,
) -> Result<Response, AppError> {
    let limit = q.limit.unwrap_or(20).clamp(1, 100);
    let items = latest_articles(&app.pool, limit).await?;
    Ok(axum::Json(json!({ "items": items, "next_cursor": null })).into_response())
}

async fn bench_module(State(app): State<Arc<AppState>>) -> Result<StatusCode, AppError> {
    app.module_filter(
        &minicbor_serde::to_vec(&vec![NavItem {
            label: "Home".into(),
            url: "/".into(),
        }])
        .unwrap(),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn module_metrics(State(app): State<Arc<AppState>>) -> axum::Json<Json> {
    axum::Json(app.module_stats())
}

async fn reset_metrics(State(app): State<Arc<AppState>>) -> StatusCode {
    app.filter_hist.lock().unwrap().reset();
    StatusCode::NO_CONTENT
}

pub fn router(app: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/news/{slug}", get(cached_article))
        .route("/_uncached/news/{slug}", get(uncached_article))
        .route("/account", get(account))
        .route("/api/v1/content.latest", get(api_latest))
        .route("/bench/module", get(bench_module))
        .route("/metrics/module", get(module_metrics))
        .route("/metrics/module/reset", post(reset_metrics))
        .with_state(app)
}
