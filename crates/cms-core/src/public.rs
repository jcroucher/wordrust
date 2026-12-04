//! Public pages. The handler resolves a request to a [`Page`] (an object, the home
//! page, a term archive, or not found) and hands it to the [`Renderer`]; the theme
//! crate plugs in its own renderer with [`AppState::with_renderer`].

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::LazyLock;

use axum::extract::{Query, State};
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::error::ApiResult;
use crate::objects;
use crate::redirects;
use crate::routes::{self, Resolved};
use crate::state::AppState;
use crate::terms::{self, Term};

/// What a public request resolved to.
#[derive(Debug, Clone)]
pub enum Page {
    /// A visible object in the API shape (see [`objects::get`]).
    Object {
        type_id: String,
        object: Value,
    },
    /// The home page: latest posts. `page` starts at 1.
    Home {
        page: u32,
    },
    /// The page chosen as the front page, shown at `/`.
    Front {
        object: Value,
    },
    /// The latest posts at the posts page's address (when there's a front page).
    Posts {
        object: Value,
        page: u32,
    },
    /// A category or tag archive.
    Archive {
        taxonomy: String,
        term: Term,
        page: u32,
    },
    NotFound {
        path: String,
    },
    /// Site search (`/search?q=`, or WordPress's `/?s=`), E03-13. The renderer
    /// runs the search ([`objects::rest::search_public`]). `page` starts at 1.
    Search {
        query: String,
        page: u32,
    },
    /// A storefront page ([`crate::commerce::http`]): `view` is `cart`,
    /// `checkout` or `order`, and the theme's template of that name shows
    /// `data` (the cart or the order). Personal: never cached.
    Commerce {
        view: String,
        title: String,
        data: Value,
    },
}

pub type RenderFuture<'a> = Pin<Box<dyn Future<Output = ApiResult<Response>> + Send + 'a>>;

/// Turns a [`Page`] into an HTML response. Implementations query what they need
/// (menus, post lists) through `state`. The handler forces a 404 status for
/// [`Page::NotFound`] whatever the renderer returns.
pub trait Renderer: Send + Sync + 'static {
    fn render<'a>(&'a self, state: &'a AppState, page: Page) -> RenderFuture<'a>;

    /// Template names an item of `type_id` may choose (the `template` field).
    /// `"default"` always comes first.
    fn templates(&self, type_id: &str) -> Vec<String> {
        let _ = type_id;
        vec!["default".to_string()]
    }

    /// Menu locations the theme declares: `(id, label)`, e.g.
    /// `("primary", "Main navigation")` (E04-09).
    fn menu_locations(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// A theme asset under [`ASSET_PREFIX`] (the hashed stylesheet, island
    /// scripts, E06-06/E06-08). `name` is the part after the prefix.
    fn asset(&self, name: &str) -> Option<Asset> {
        let _ = name;
        None
    }

    /// Which theme this is (Appearance, E06-10; email templates, E09b-02).
    fn info(&self) -> Option<ThemeInfo> {
        None
    }

    /// The section types a section-list body may use (E04-04), for the
    /// admin's section editor: `[{type, name, description, settings: [{key,
    /// type, label, default, min, max, options}]}]`, plus `colors` (the
    /// colour-token names `color-token` settings take).
    fn page_sections(&self) -> serde_json::Value {
        serde_json::json!({ "items": [], "colors": [] })
    }

    /// Checks a section-list body (already shape-checked) against the theme:
    /// known section types that pages may use, valid settings. `Err` is a
    /// message for the editor.
    fn validate_sections(&self, sections: &serde_json::Value) -> Result<(), String> {
        let _ = sections;
        Ok(())
    }

    /// A renderer for this theme with some declared-data files replaced
    /// (the visual editor's draft, E16a-03): `files` maps a path in the theme
    /// (`tokens.json`, `overrides.json`, `templates/<name>.json`) to its new
    /// contents. Its assets are named under `asset_prefix`. `Err` says why
    /// the draft doesn't load, naming the file.
    fn draft(
        &self,
        files: &std::collections::BTreeMap<String, String>,
        asset_prefix: &str,
    ) -> Result<Arc<dyn Renderer>, String> {
        let _ = (files, asset_prefix);
        Err("This site has no theme the visual editor can edit.".into())
    }

    /// What the visual editor shows of this theme (E16a-04): its templates
    /// as written, section and block types, tokens, overrides, breakpoints,
    /// orphaned overrides, the stylesheet URL. `None` when there's no theme.
    fn editor(&self) -> Option<serde_json::Value> {
        None
    }
}

/// Where theme assets are served. Names carry a content hash, so responses
/// are cacheable forever.
pub const ASSET_PREFIX: &str = "/_theme/";

/// A file served under [`ASSET_PREFIX`].
#[derive(Debug, Clone)]
pub struct Asset {
    pub content_type: &'static str,
    pub bytes: axum::body::Bytes,
}

/// The identity of the active theme.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ThemeInfo {
    /// The theme's id (`themes/<id>`), e.g. `default`.
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    /// The directory it was loaded from (email template overrides live in `email/`).
    #[serde(skip)]
    pub dir: Option<std::path::PathBuf>,
}

/// Bare HTML until the theme renderer is plugged in.
pub struct PlaceholderRenderer;

impl Renderer for PlaceholderRenderer {
    fn menu_locations(&self) -> Vec<(String, String)> {
        vec![("primary".into(), "Main navigation".into())]
    }

    fn templates(&self, type_id: &str) -> Vec<String> {
        match type_id {
            "core.page" => vec!["default".into(), "full-width".into()],
            _ => vec!["default".into()],
        }
    }

    fn render<'a>(&'a self, state: &'a AppState, page: Page) -> RenderFuture<'a> {
        Box::pin(async move {
            let body = match page {
                Page::Object { object, .. } | Page::Front { object } => {
                    let title = object.get("title").and_then(Value::as_str).unwrap_or("");
                    format!("<h1>{}</h1>", escape(title))
                }
                Page::Home { page } | Page::Posts { page, .. } => {
                    let items = objects::list_public(
                        state,
                        "core.article",
                        &objects::PublicQuery {
                            term: None,
                            term_children: false,
                            limit: 10,
                            offset: i64::from(page.saturating_sub(1)) * 10,
                        },
                    )
                    .await
                    .unwrap_or_default();
                    let links: String = items
                        .iter()
                        .map(|i| {
                            format!(
                                "<li><a href=\"{}\">{}</a></li>",
                                escape(i.get("path").and_then(Value::as_str).unwrap_or("#")),
                                escape(i.get("title").and_then(Value::as_str).unwrap_or(""))
                            )
                        })
                        .collect();
                    format!("<h1>Latest posts</h1><ul>{links}</ul>")
                }
                Page::Archive { term, .. } => format!("<h1>{}</h1>", escape(&term.name)),
                Page::Search { query, .. } => {
                    let hits = objects::rest::search_public(state, &query, 10, 0)
                        .await
                        .unwrap_or_default();
                    let links: String = hits
                        .iter()
                        .map(|i| {
                            format!(
                                "<li><a href=\"{}\">{}</a></li>",
                                escape(i["path"].as_str().unwrap_or("#")),
                                escape(i["title"].as_str().unwrap_or(""))
                            )
                        })
                        .collect();
                    format!(
                        "<h1>Search results for “{}”</h1><ul>{links}</ul>",
                        escape(&query)
                    )
                }
                Page::NotFound { .. } => "<h1>Page not found</h1>".to_string(),
                Page::Commerce { title, .. } => format!("<h1>{}</h1>", escape(&title)),
            };
            Ok(Html(format!(
                "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>wordrust</title><body>{body}</body></html>"
            ))
            .into_response())
        })
    }
}

/// Minimal HTML escaping for the placeholder.
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[derive(Debug, Default, Deserialize)]
pub struct PublicParams {
    page: Option<u32>,
    /// WordPress `?p=ID`, `?page_id=ID` and `?attachment_id=ID` links,
    /// resolved through the import map.
    p: Option<i64>,
    page_id: Option<i64>,
    attachment_id: Option<i64>,
    /// WordPress archive links without pretty permalinks: `?cat=ID` (through
    /// the import map), `?tag=slug`, `?author=ID`.
    cat: Option<i64>,
    tag: Option<String>,
    author: Option<i64>,
    /// `/search?q=`.
    q: Option<String>,
    /// WordPress search links: `/?s=`.
    s: Option<String>,
}

impl PublicParams {
    /// A WordPress-style search (`?s=`): user input, never page-cached.
    pub fn has_search(&self) -> bool {
        self.s.is_some()
    }
}

/// The fallback handler for every path not claimed by the API, media or admin
/// (behind the page cache, [`crate::cache::page::handler`]).
pub async fn handler(
    State(state): State<AppState>,
    uri: Uri,
    Query(params): Query<PublicParams>,
) -> Response {
    if let Some(name) = uri.path().strip_prefix(ASSET_PREFIX) {
        return asset(&state, name);
    }
    match resolve(&state, &uri, &params).await {
        Ok(Resolution::Page(page)) => render(&state, page).await,
        Ok(Resolution::Redirect(location, status)) => redirect(&location, status),
        Err(e) => e.into_response(),
    }
}

fn asset(state: &AppState, name: &str) -> Response {
    match state.renderer().asset(name) {
        Some(a) => (
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(a.content_type),
                ),
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=31536000, immutable"),
                ),
            ],
            a.bytes,
        )
            .into_response(),
        None => (
            StatusCode::NOT_FOUND,
            [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        )
            .into_response(),
    }
}

enum Resolution {
    Page(Page),
    Redirect(String, u16),
}

async fn resolve(state: &AppState, uri: &Uri, params: &PublicParams) -> ApiResult<Resolution> {
    // Browsers send `/о-нас` as `/%D0%BE-…`; routes hold the text.
    let path = routes::normalize(&decode_path(uri.path()));
    let page = params.page.unwrap_or(1).max(1);
    if path == "/search" || (path == "/" && params.s.is_some()) {
        let query = params
            .q
            .as_ref()
            .or(params.s.as_ref())
            .cloned()
            .unwrap_or_default();
        // Keep the query to a sane length; it ends up in a SQL bind and the page.
        let query: String = query.trim().chars().take(200).collect();
        return Ok(Resolution::Page(Page::Search { query, page }));
    }
    if path == "/" {
        if let Some(wp_id) = params.p.or(params.page_id).or(params.attachment_id)
            && let Some(location) = wp_redirect(state, wp_id).await?
        {
            return Ok(Resolution::Redirect(location, 301));
        }
        if let Some(location) = wp_archive(state, params).await? {
            return Ok(Resolution::Redirect(location, 301));
        }
        if let Some(id) = crate::site_settings::identity(state).await?.front_page
            && let Some(object) = objects::get_public(state, "core.page", id).await?
        {
            // Page 2 of the post list lives at the posts page.
            return Ok(match params.page {
                None => Resolution::Page(Page::Front { object }),
                Some(_) => match posts_list(state).await?.as_str() {
                    "/" => Resolution::Page(Page::Home { page }),
                    at => Resolution::Redirect(format!("{at}?page={page}"), 301),
                },
            });
        }
        return Ok(Resolution::Page(Page::Home { page }));
    }
    for (prefix, taxonomy) in [("/category/", "core.category"), ("/tag/", "core.tag")] {
        if let Some(slug) = path.strip_prefix(prefix) {
            let slug = slug.rsplit('/').next().unwrap_or(slug);
            if let Some(term) = terms::find_by_slug(&state.pool, taxonomy, slug).await? {
                return Ok(Resolution::Page(Page::Archive {
                    taxonomy: taxonomy.to_string(),
                    term,
                    page,
                }));
            }
            // A renamed term's old archive is a redirect in the route table.
            break;
        }
    }
    Ok(match routes::resolve_cached(state, &path).await? {
        Some(Resolved::Redirect { location, status }) => Resolution::Redirect(location, status),
        Some(Resolved::Object { type_id, id }) => {
            let (front, posts) = if type_id == "core.page" {
                let i = crate::site_settings::identity(state).await?;
                (i.front_page, i.posts_page)
            } else {
                (None, None)
            };
            match objects::get_public(state, &type_id, id).await? {
                // The front page lives at `/`, as in WordPress.
                Some(_) if front == Some(id) => Resolution::Redirect("/".into(), 301),
                Some(object) if posts == Some(id) => Resolution::Page(Page::Posts { object, page }),
                Some(object) => Resolution::Page(Page::Object { type_id, object }),
                None => Resolution::Page(Page::NotFound { path }),
            }
        }
        // Manual redirect rules apply only where the route table has nothing.
        None => match redirects::find_match(&state.pool, &path).await? {
            Some((location, status)) => Resolution::Redirect(location, status),
            None => match wordpress_compat(state, &path).await? {
                Some(location) => Resolution::Redirect(location, 301),
                None => Resolution::Page(Page::NotFound { path }),
            },
        },
    })
}

/// WordPress URL shapes this site has no page for, sent to their nearest
/// equivalent so links and bookmarks into a migrated site keep working
/// (E14-11). Consulted last: a real page, route or rule always wins.
async fn wordpress_compat(state: &AppState, path: &str) -> ApiResult<Option<String>> {
    static PAGED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.*?)/page/(\d+)$").expect("static regex"));
    static DATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^/\d{4}(/\d{2}(/\d{2})?)?$").expect("static regex"));
    static AUTHOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^/author/[^/]+$").expect("static regex"));
    // `/page/2` → `/?page=2`; `/category/news/page/2` → `/category/news?page=2`.
    if let Some(c) = PAGED.captures(path) {
        let list = if c[1].is_empty() {
            posts_list(state).await?
        } else {
            String::new()
        };
        let base = if c[1].is_empty() { &list } else { &c[1] };
        return Ok(Some(format!("{base}?page={}", &c[2])));
    }
    // Every WordPress feed (comments, a category's, a post's): the site feed.
    if path.ends_with("/feed") || path.contains("/feed/") {
        return Ok(Some("/feed".into()));
    }
    // Date and author archives: the post list.
    if DATE.is_match(path) || AUTHOR.is_match(path) {
        return Ok(Some(posts_list(state).await?));
    }
    // Page N of a post split with <!--nextpage--> (one page here): the post.
    static NEXT_PAGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(/.+)/(\d{1,3})$").expect("static regex"));
    if let Some(c) = NEXT_PAGE.captures(path)
        && let Some(Resolved::Object { .. }) = routes::resolve_cached(state, &c[1]).await?
    {
        return Ok(Some(c[1].to_string()));
    }
    // A post's oEmbed view: the post.
    if let Some(item) = path.strip_suffix("/embed")
        && routes::resolve_cached(state, item).await?.is_some()
    {
        return Ok(Some(item.to_string()));
    }
    Ok(None)
}

/// A request path with its percent-escapes decoded, when they decode to UTF-8.
/// Never into a backslash or a control character: paths end up in redirect
/// targets, and a browser reads `/\evil.example` as `//evil.example`.
fn decode_path(raw: &str) -> std::borrow::Cow<'_, str> {
    if !raw.contains('%') {
        return raw.into();
    }
    match crate::import::links::percent_decode(raw) {
        d if d.contains('\u{FFFD}') || d.chars().any(|c| c == '\\' || c.is_control()) => raw.into(),
        d => d.into(),
    }
}

/// Where the latest posts are listed: the posts page when there's a static
/// front page and a posts page, else `/`.
async fn posts_list(state: &AppState) -> ApiResult<String> {
    let identity = crate::site_settings::identity(state).await?;
    let (Some(_), Some(posts)) = (identity.front_page, identity.posts_page) else {
        return Ok("/".into());
    };
    let mut conn = state.pool.acquire().await?;
    Ok(routes::canonical_path(&mut conn, "core.page", posts)
        .await?
        .unwrap_or_else(|| "/".into()))
}

/// `/?cat=ID`, `/?tag=slug` and `/?author=ID`: the archive they list.
async fn wp_archive(state: &AppState, params: &PublicParams) -> ApiResult<Option<String>> {
    if let Some(wp_id) = params.cat {
        let id: Option<Uuid> = sqlx::query_scalar(
            "SELECT target_id FROM import_id_map WHERE wp_type = 'category' AND wp_id = $1
              ORDER BY created_at DESC LIMIT 1",
        )
        .bind(wp_id)
        .fetch_optional(&state.pool)
        .await?;
        let mut conn = state.pool.acquire().await?;
        if let Some(id) = id
            && let Some(term) = terms::find(&mut conn, "core.category", id).await?
        {
            return Ok(terms::archive_path("core.category", &term.slug));
        }
    }
    if let Some(slug) = params.tag.as_deref()
        && let Some(term) = terms::find_by_slug(&state.pool, "core.tag", slug).await?
    {
        return Ok(terms::archive_path("core.tag", &term.slug));
    }
    if params.author.is_some() {
        return match posts_list(state).await?.as_str() {
            "/" => Ok(None),
            at => Ok(Some(at.to_string())),
        };
    }
    Ok(None)
}

/// The canonical path of an imported WordPress item (any post type, or an
/// attachment's file), by its WordPress id.
async fn wp_redirect(state: &AppState, wp_id: i64) -> ApiResult<Option<String>> {
    let target: Option<(String, Uuid)> = sqlx::query_as(
        "SELECT target_type, target_id FROM import_id_map
          WHERE wp_id = $1 AND wp_type NOT IN ('author', 'user', 'nav_menu', 'category', 'post_tag')
            AND target_type NOT IN ('user', 'menu')
          ORDER BY import_id_map.created_at DESC LIMIT 1",
    )
    .bind(wp_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((type_id, id)) = target else {
        return Ok(None);
    };
    if type_id == "core.media" {
        return Ok(crate::media::find(&state.pool, id).await?.map(|m| m.path()));
    }
    let mut conn = state.pool.acquire().await?;
    Ok(routes::canonical_path(&mut conn, &type_id, id).await?)
}

async fn render(state: &AppState, page: Page) -> Response {
    let not_found = matches!(page, Page::NotFound { .. });
    let mut response = match state.renderer().render(state, page).await {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    if not_found {
        *response.status_mut() = StatusCode::NOT_FOUND;
    }
    response
}

fn redirect(location: &str, status: u16) -> Response {
    let mut r = Redirect::permanent(location).into_response();
    // Redirect::permanent is 308 and ::temporary 307; WordPress links and
    // redirect rules expect a plain 301 or 302.
    *r.status_mut() = if status == 302 {
        StatusCode::FOUND
    } else {
        StatusCode::MOVED_PERMANENTLY
    };
    // A header is ASCII: `/о-нас` goes out as `/%D0%BE-…`. Backslashes and
    // control characters are escaped too (browsers read `/\x` as `//x`).
    let location: String = location
        .bytes()
        .map(|b| {
            if b.is_ascii() && b != b'\\' && !b.is_ascii_control() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    if let Ok(v) = HeaderValue::from_str(&location) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_decode_and_locations_encode() {
        assert_eq!(decode_path("/%D0%BE-%D0%BD%D0%B0%D1%81/"), "/о-нас/");
        assert_eq!(decode_path("/plain"), "/plain");
        // Not UTF-8: left as sent.
        assert_eq!(decode_path("/%ff%fe"), "/%ff%fe");
        // Never into a backslash or a control character.
        assert_eq!(decode_path("/%5Cevil.example"), "/%5Cevil.example");
        assert_eq!(decode_path("/%09/evil.example"), "/%09/evil.example");
        let r = redirect("/\\evil.example?page=2", 301);
        assert_eq!(r.headers()[header::LOCATION], "/%5Cevil.example?page=2");
        let r = redirect("/о-нас?x=1", 301);
        assert_eq!(r.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(
            r.headers()[header::LOCATION],
            "/%D0%BE-%D0%BD%D0%B0%D1%81?x=1"
        );
    }
}
