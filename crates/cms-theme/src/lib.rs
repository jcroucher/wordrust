//! The theme engine and the public page renderer.
//!
//! - [`theme`]: loads and validates a theme directory, renders sections and layouts.
//! - [`section`]: section front-matter (settings, queries, cacheability, region).
//! - [`queries`]: declared section queries, batched and run once per page.
//! - [`fragments`]: the per-section fragment cache (E15-05).
//! - [`richtext`]: the rich-text HTML cache; templates never see the Tiptap AST.
//! - [`tokens`]: `tokens.json` → CSS variables in a hashed stylesheet.
//! - [`overrides`]: the visual editor's `overrides.json`, compiled into the
//!   same stylesheet (E16a-02).
//! - [`csp`]: the strict Content-Security-Policy of public pages.
//! - `picture()`: responsive images from core's media variants (`media.rs`).
//!
//! Module slot contributions (`[[theme.slots]]`) come from
//! [`cms_core::theme_slots`] and are cached per live registry.
//!
//! [`ThemeRenderer`] implements [`cms_core::public::Renderer`]; plug it in with
//! [`cms_core::AppState::with_renderer`].

pub mod csp;
pub mod fragments;
pub mod overrides;
pub mod queries;
pub mod richtext;
pub mod section;
pub mod theme;
pub mod tokens;
pub mod tree;

mod context;
/// The `seo.meta.transform@1` output check (E08-08).
pub use context::valid_seo;
mod media;

use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::http::{HeaderValue, header};
use axum::response::{Html, IntoResponse};
use cms_core::AppState;
use cms_core::error::{ApiError, ApiResult};
use cms_core::extension::Registry;
use cms_core::public::{Asset, Page, RenderFuture, Renderer, ThemeInfo};
use cms_core::theme_slots::{self, RenderedSlots};
use minijinja::Value;
use minijinja::value::Serde;

use crate::richtext::RichTextCache;
use crate::theme::{Slots, Theme};

/// Whether `v` is a path on this site: one leading `/` (not `//` or `/\\`,
/// which browsers treat as another host), and no backslash, whitespace or
/// control character anywhere.
pub fn site_path(v: &str) -> bool {
    let mut chars = v.chars();
    chars.next() == Some('/')
        && !matches!(chars.next(), Some('/') | Some('\\'))
        && !v
            .chars()
            .any(|c| c == '\\' || c.is_whitespace() || c.is_control())
}

/// Whether `v` is a URL a theme may link to: a site path, a `#fragment`, or
/// an http(s) or mailto URL, with no backslash, whitespace or control
/// character.
pub fn safe_url(v: &str) -> bool {
    if v.chars()
        .any(|c| c == '\\' || c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let lower = v.to_ascii_lowercase();
    site_path(v)
        || v.starts_with('#')
        || lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("mailto:")
}

pub struct ThemeRenderer {
    theme: Theme,
    rich: RichTextCache,
    /// Module slot entries for the live registry (recomputed after a release).
    slots: Mutex<Option<(Arc<Registry>, Arc<RenderedSlots>)>>,
    /// Distinguishes this theme instance in fragment keys.
    id: u64,
    /// A visual-editor draft (E16a-03): rendered fresh every time, never
    /// through the fragment cache.
    draft: bool,
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl ThemeRenderer {
    /// Loads the theme at `dir` (e.g. `themes/default`).
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        Ok(Self::new(Theme::load(dir)?))
    }

    pub fn new(theme: Theme) -> Self {
        Self {
            theme,
            rich: RichTextCache::default(),
            slots: Mutex::new(None),
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            draft: false,
        }
    }

    /// The modules' slot entries, rendered once per registry.
    fn module_slots(&self, state: &AppState) -> Arc<RenderedSlots> {
        let registry = state.registry();
        let mut cached = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((r, slots)) = cached.as_ref()
            && Arc::ptr_eq(r, &registry)
        {
            return slots.clone();
        }
        let slots = Arc::new(theme_slots::render_all(&registry.manifests));
        *cached = Some((registry, slots.clone()));
        slots
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Rich-text cache misses so far (tests and metrics).
    pub fn rich_text_renders(&self) -> u64 {
        self.rich.renders()
    }

    async fn render_page(
        &self,
        state: &AppState,
        page: Page,
    ) -> ApiResult<axum::response::Response> {
        let caches = &state.cache;
        let start = caches.inv.begin();
        let identity = identity_tags(&page);
        let (data, mut page_tags) =
            cms_core::cache::collect(context::build(state, &self.theme, &self.rich, page)).await;
        let mut data = data?;
        data.seo = cms_core::extension::filter::apply(
            state,
            cms_core::extension::registry::SEO_META,
            std::mem::take(&mut data.seo),
            context::valid_seo,
        )
        .await?;
        // What `page` depends on: the context, the page's own item or term,
        // and whatever the request read before the renderer (route, item).
        page_tags.tags.extend(identity);
        if let Some(outer) = cms_core::cache::snapshot() {
            page_tags.tags.extend(outer.tags);
            page_tags.no_store |= outer.no_store;
        }
        let base = self
            .theme
            .template(&data.template)
            .ok_or_else(|| ApiError::internal(format!("missing template {}", data.template)))?;
        // A page with a section-list body (E04-04): its sections replace the
        // template's `body` section.
        let own;
        let tpl = match &data.sections {
            Some(sections) => {
                let owner = data
                    .owner
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("-");
                own = self
                    .theme
                    .page_template(base, sections, owner, |sid, key, doc| {
                        self.rich
                            .get_nested(&data.owner, &format!("sections/{sid}/{key}"), doc)
                            .html
                            .clone()
                    });
                &own
            }
            None => base,
        };
        let plan = self
            .theme
            .plan_queries(tpl, &data.args)
            .map_err(ApiError::internal)?;
        let site = Value::from(Serde(&data.site));
        let nonce = csp::nonce();
        let regions = self
            .render_regions(state, tpl, &data, &plan, &site, &page_tags, start, &nonce)
            .await?;
        let modules = self.module_slots(state);
        let slots = Slots {
            head: modules.head.clone(),
            body_end: format!("{}{}", self.theme.islands(), modules.body_end),
        };
        let html = self
            .theme
            .render_layout(
                &tpl.layout,
                regions,
                &slots,
                &data.page,
                &site,
                &Value::from(Serde(&data.seo)),
                &nonce,
            )
            .map_err(|e| ApiError::internal(format!("layout {}: {e:#}", tpl.layout)))?;
        let used = html.contains(&format!("nonce=\"{nonce}\""));
        let policy = csp::policy(used.then_some(nonce.as_str()));
        let mut res = Html(html).into_response();
        if let Ok(v) = HeaderValue::from_str(&policy) {
            res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, v);
        }
        Ok(res)
    }
}

/// Tags for the item or term a page shows (its terms too), so fragments that
/// read `page` follow it even when it was loaded outside a cache collection.
fn identity_tags(page: &Page) -> Vec<String> {
    match page {
        Page::Object { type_id, object } => {
            let mut tags = Vec::new();
            if let Some(id) = object.get("id").and_then(serde_json::Value::as_str) {
                tags.push(format!("obj:{type_id}:{id}"));
            }
            if let Some(path) = object.get("path").and_then(serde_json::Value::as_str) {
                tags.push(format!("path:{path}"));
            }
            // Terms fields hold arrays of term ids; tagging every uuid in an
            // array field is a superset, which is safe.
            if let Some(map) = object.as_object() {
                for v in map.values() {
                    for id in v
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x.as_str())
                    {
                        if id.parse::<uuid::Uuid>().is_ok() {
                            tags.push(format!("term:{id}"));
                        }
                    }
                }
            }
            tags
        }
        Page::Archive { term, .. } => vec![format!("term:{}", term.id)],
        Page::Home { .. } | Page::Front { .. } => vec!["path:/".into()],
        Page::Posts { object, .. } => vec![format!(
            "path:{}",
            object
                .get("path")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("/")
        )],
        Page::Search { .. } => vec!["path:/search".into()],
        Page::NotFound { path } => vec![format!("path:{path}")],
        Page::Commerce { .. } => Vec::new(),
    }
}

impl ThemeRenderer {
    /// Renders every section, through the fragment cache (E15-05) when it is
    /// on: cached sections are reused, and only the declared queries of the
    /// sections that must be rendered are run.
    #[allow(clippy::too_many_arguments)]
    async fn render_regions(
        &self,
        state: &AppState,
        tpl: &theme::Template,
        data: &context::PageData,
        plan: &queries::Plan,
        site: &Value,
        page_tags: &cms_core::cache::Collected,
        start: u64,
        csp_nonce: &str,
    ) -> ApiResult<theme::Regions> {
        use section::Cacheability;
        let caches = &state.cache;
        let on = caches.fragment_active() && !self.draft;
        if on {
            caches.check_due();
        }
        let viewer = cms_core::cache::viewer();
        let qkeys: Vec<String> = plan
            .distinct
            .iter()
            .map(|q| queries::cache_key(q, queries::QueryScope::of(q)))
            .collect();
        let page_key = fragments::page_key(&data.args);
        let n = tpl.sections.len();
        let mut html: Vec<Option<String>> = vec![None; n];
        let mut keys: Vec<Option<(String, bool)>> = vec![None; n];
        for (i, (s, aliases)) in tpl.sections.iter().zip(&plan.per_section).enumerate() {
            let cache = self
                .theme
                .schema(&s.kind)
                .map_or(Cacheability::None, |schema| schema.cache);
            // A section that reads the CSP nonce is per request: never cached.
            let Some(scope) = fragments::scope_key(cache, viewer)
                .filter(|_| on && !self.theme.reads_nonce(&s.kind))
            else {
                continue;
            };
            let reads_page = self.theme.reads_page(&s.kind);
            let mut key = format!(
                "{}|{}|{}|{scope}|{}",
                self.id,
                data.template,
                s.cms_id,
                if reads_page { page_key.as_str() } else { "-" }
            );
            if let Some(content) = &s.content_key {
                key.push_str("|c:");
                key.push_str(content);
            }
            for idx in aliases.values() {
                key.push('|');
                key.push_str(&qkeys[*idx]);
            }
            let per_user = cache == Cacheability::PerUser;
            let tier = if per_user {
                &caches.user_fragments
            } else {
                &caches.fragments
            };
            if let Some(hit) = tier.get(&caches.inv, &key) {
                cms_core::cache::tags(hit.tags.iter().cloned());
                html[i] = Some(hit.value.to_string());
            }
            keys[i] = Some((key, per_user));
        }
        // Run only the queries of sections that must be rendered.
        let mut needed: Vec<usize> = tpl
            .sections
            .iter()
            .zip(&plan.per_section)
            .enumerate()
            .filter(|(i, _)| html[*i].is_none())
            .flat_map(|(_, (_, aliases))| aliases.values().copied())
            .collect();
        needed.sort_unstable();
        needed.dedup();
        let subset: Vec<queries::ResolvedQuery> =
            needed.iter().map(|i| plan.distinct[*i].clone()).collect();
        let ran = queries::execute_all_tagged(state, &self.rich, &subset).await?;
        let mut results = vec![serde_json::Value::Null; plan.distinct.len()];
        let mut query_tags: Vec<Vec<String>> = vec![Vec::new(); plan.distinct.len()];
        for (idx, (value, tags)) in needed.into_iter().zip(ran) {
            results[idx] = value;
            query_tags[idx] = tags;
        }
        let mut regions = theme::Regions::default();
        for (i, (s, aliases)) in tpl.sections.iter().zip(&plan.per_section).enumerate() {
            let out = match html[i].take() {
                Some(h) => h,
                None => {
                    let cache = self
                        .theme
                        .schema(&s.kind)
                        .map_or(Cacheability::None, |schema| schema.cache);
                    let viewer_value = fragments::viewer_value(cache, viewer);
                    let out = self.theme.render_section(
                        s,
                        aliases,
                        &results,
                        &data.page,
                        site,
                        &viewer_value,
                        csp_nonce,
                    );
                    if let Some((key, per_user)) = keys[i].take() {
                        let collected = fragments::fragment_tags(
                            aliases.values().map(|idx| &query_tags[*idx]),
                            self.theme.reads_page(&s.kind).then_some(page_tags),
                        );
                        let tier = if per_user {
                            &caches.user_fragments
                        } else {
                            &caches.fragments
                        };
                        tier.insert(&caches.inv, key, Arc::from(out.as_str()), start, &collected);
                    }
                    out
                }
            };
            let target = match s.region {
                section::Region::Header => &mut regions.header,
                section::Region::Main => &mut regions.main,
                section::Region::Footer => &mut regions.footer,
            };
            target.push_str(&out);
            target.push('\n');
        }
        Ok(regions)
    }
}

impl Renderer for ThemeRenderer {
    fn render<'a>(&'a self, state: &'a AppState, page: Page) -> RenderFuture<'a> {
        // One filter memo per page render (E08-08).
        Box::pin(cms_core::extension::filter::with_memo(
            self.render_page(state, page),
        ))
    }

    fn templates(&self, type_id: &str) -> Vec<String> {
        self.theme.variants(type_id)
    }

    fn asset(&self, name: &str) -> Option<Asset> {
        self.theme.asset(name).cloned()
    }

    fn info(&self) -> Option<ThemeInfo> {
        Some(self.theme.info())
    }

    fn page_sections(&self) -> serde_json::Value {
        self.theme.page_section_types()
    }

    fn validate_sections(&self, sections: &serde_json::Value) -> Result<(), String> {
        self.theme.validate_page_sections(sections)
    }

    fn draft(
        &self,
        files: &std::collections::BTreeMap<String, String>,
        asset_prefix: &str,
    ) -> Result<Arc<dyn Renderer>, String> {
        let theme = Theme::load_with(self.theme.dir(), files, asset_prefix)
            .map_err(|e| format!("{e:#}"))?;
        let mut renderer = ThemeRenderer::new(theme);
        renderer.draft = true;
        Ok(Arc::new(renderer))
    }

    fn editor(&self) -> Option<serde_json::Value> {
        let t = &self.theme;
        let breakpoints: Vec<serde_json::Value> = t
            .breakpoints()
            .iter()
            .map(|(name, width)| serde_json::json!({ "name": name, "width": width }))
            .collect();
        Some(serde_json::json!({
            "theme": { "id": t.id, "name": t.meta.name, "version": t.meta.version },
            "templates": t.template_sources(),
            "cms_ids": t.cms_ids(),
            "types": t.editor_types(),
            "tokens": t.tokens(),
            "token_names": t.token_names(),
            "overrides": t.overrides(),
            "orphans": t.orphaned_overrides(),
            "breakpoints": breakpoints,
            "properties": overrides::properties().collect::<Vec<_>>(),
            "stylesheet": t.stylesheet(),
        }))
    }

    fn menu_locations(&self) -> Vec<(String, String)> {
        self.theme
            .meta
            .menus
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}
