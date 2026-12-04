//! The WordPress REST API as an import source (E14-15), for hosts where the
//! export screen isn't available: an application password (Users → Profile →
//! Application Passwords) reads the site with `context=edit`, and what it
//! reads becomes the same [`Wxr`] an export parses to, so the importer, the
//! inventory and the wizard take it unchanged ([`cms_wp::write_wxr`] saves it
//! as the migration's export).
//!
//! Read: the site's name, address and reading settings; users; categories and
//! tags; posts and pages in every status but the trash; media. Not read:
//! comments, menus, and post meta the site hasn't registered for the REST API
//! (custom fields, SEO plugins' titles) — the export has those.
//!
//! Requests use `?rest_route=`, which works whatever the permalink settings,
//! and go through [`sources::fetch_with`]: the site's own host only, public
//! addresses only unless an operator's command allows private ones, bodies
//! capped, the credentials never sent to another host.

use std::collections::{BTreeMap, HashMap};

use base64::Engine;
use chrono::NaiveDateTime;
use cms_wp::wxr::{Author, Channel, Item, Term, TermRef, Wxr};
use serde_json::Value;
use url::Url;

use super::sources::{self, FetchHosts, FetchOptions};

/// Where to read and as whom.
pub struct RestSource {
    /// The site's address, e.g. `https://example.com`.
    pub site: String,
    pub user: String,
    /// An application password (spaces as WordPress shows them are fine).
    pub app_password: String,
    /// Allow private and loopback addresses (an operator's local site).
    pub allow_private: bool,
}

/// What the REST API gave: the site as an export, and the reading settings
/// the import copies (`show_on_front`, `page_on_front`, `page_for_posts`).
pub struct RestSite {
    pub wxr: Wxr,
    pub options: BTreeMap<String, String>,
}

const PER_PAGE: usize = 100;
/// Most bytes read from the site in all (the size limit of an uploaded export).
const MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;
/// Most pages of one collection read (100 items each).
const MAX_PAGES: usize = 1000;

struct Client<'a> {
    base: Url,
    hosts: FetchHosts,
    auth: String,
    src: &'a RestSource,
    /// Bytes read so far, against `max_bytes`.
    read: std::sync::atomic::AtomicUsize,
    max_bytes: usize,
}

impl Client<'_> {
    fn url(&self, route: &str, query: &[(&str, String)]) -> String {
        let mut u = self.base.clone();
        {
            let mut q = u.query_pairs_mut();
            q.clear().append_pair("rest_route", route);
            for (k, v) in query {
                q.append_pair(k, v);
            }
        }
        u.to_string()
    }

    async fn get(&self, route: &str, query: &[(&str, String)]) -> Result<Value, String> {
        let url = self.url(route, query);
        let body = sources::fetch_with(
            &url,
            &FetchOptions {
                allowed: &self.hosts,
                authorization: Some(&self.auth),
                allow_private: self.src.allow_private,
            },
        )
        .await
        .and_then(|body| {
            use std::sync::atomic::Ordering;
            let total = self.read.fetch_add(body.len(), Ordering::Relaxed) + body.len();
            if total > self.max_bytes {
                Err(format!(
                    "the site is larger than {} MB over the REST API; use an export file instead",
                    self.max_bytes / 1024 / 1024
                ))
            } else {
                Ok(body)
            }
        })
        .map_err(|e| match e.as_str() {
            s if s.contains("401") || s.contains("403") => format!(
                "WordPress refused the credentials for {route} ({e}). Check the username and application password, and that the account is an administrator."
            ),
            _ => format!("{route}: {e}"),
        })?;
        serde_json::from_slice(&body).map_err(|e| format!("{route}: not JSON ({e})"))
    }

    /// Every item of a collection, a page of 100 at a time.
    async fn all(&self, route: &str, query: &[(&str, String)]) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        for page in 1..=MAX_PAGES {
            let mut q = query.to_vec();
            q.push(("context", "edit".into()));
            q.push(("per_page", PER_PAGE.to_string()));
            q.push(("page", page.to_string()));
            q.push(("orderby", "id".into()));
            q.push(("order", "asc".into()));
            let batch = match self.get(route, &q).await {
                Ok(Value::Array(items)) => items,
                Ok(other) => return Err(format!("{route}: expected a list, got {other}")),
                // Asking past the last page is a 400: that's the end.
                Err(e) if page > 1 && e.contains("400") => break,
                Err(e) => return Err(e),
            };
            let n = batch.len();
            out.extend(batch);
            if n < PER_PAGE {
                break;
            }
        }
        Ok(out)
    }
}

fn s(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// `title.raw` (edit context), or `title.rendered`.
fn raw(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(o) => o
            .get("raw")
            .or_else(|| o.get("rendered"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        None => String::new(),
    }
}

fn n(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn date(v: &Value, key: &str) -> Option<NaiveDateTime> {
    v.get(key)
        .and_then(Value::as_str)
        .and_then(|d| NaiveDateTime::parse_from_str(d, "%Y-%m-%dT%H:%M:%S").ok())
}

/// A REST meta value as WordPress would store it (strings as they are).
fn meta_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "1" } else { "" }.to_string()),
        _ => None,
    }
}

/// Reads the whole site.
pub async fn read_site(src: &RestSource) -> Result<RestSite, String> {
    read_site_capped(src, MAX_TOTAL_BYTES).await
}

async fn read_site_capped(src: &RestSource, max_bytes: usize) -> Result<RestSite, String> {
    let mut base = Url::parse(src.site.trim())
        .map_err(|_| "Enter the site's address, like https://example.com.".to_string())?;
    if !matches!(base.scheme(), "http" | "https") {
        return Err("The address must start with https:// (or http://).".into());
    }
    let host = base
        .host_str()
        .ok_or_else(|| "The address needs a host name.".to_string())?
        .to_string();
    base.set_query(None);
    base.set_fragment(None);
    if !base.path().ends_with('/') {
        let p = format!("{}/", base.path());
        base.set_path(&p);
    }
    let token = base64::engine::general_purpose::STANDARD.encode(format!(
        "{}:{}",
        src.user.trim(),
        src.app_password.trim()
    ));
    let c = Client {
        base,
        hosts: FetchHosts::new([host.as_str()]),
        auth: format!("Basic {token}"),
        src,
        read: std::sync::atomic::AtomicUsize::new(0),
        max_bytes,
    };

    let index = c.get("/", &[]).await?;
    let settings = c.get("/wp/v2/settings", &[]).await.unwrap_or(Value::Null);
    let mut options = BTreeMap::new();
    for key in ["show_on_front", "page_on_front", "page_for_posts"] {
        if let Some(v) = settings.get(key).and_then(meta_text) {
            options.insert(key.to_string(), v);
        }
    }
    let channel = Channel {
        title: s(&index, "name"),
        link: s(&index, "home"),
        description: s(&index, "description"),
        language: s(&settings, "language").replace('_', "-"),
        wxr_version: "1.2".into(),
        base_site_url: s(&index, "url"),
        base_blog_url: s(&index, "home"),
        generator: String::new(),
    };

    let users = c.all("/wp/v2/users", &[]).await?;
    let logins: HashMap<u64, String> = users
        .iter()
        .map(|u| (n(u, "id"), s(u, "username")))
        .collect();
    let authors = users
        .iter()
        .map(|u| Author {
            id: n(u, "id"),
            login: s(u, "username"),
            email: s(u, "email"),
            display_name: s(u, "name"),
            first_name: s(u, "first_name"),
            last_name: s(u, "last_name"),
        })
        .collect();

    let mut terms = Vec::new();
    let mut by_id: HashMap<(&str, u64), (String, String)> = HashMap::new();
    let cats = c.all("/wp/v2/categories", &[]).await?;
    let tags = c.all("/wp/v2/tags", &[]).await?;
    for (taxonomy, list) in [("category", &cats), ("post_tag", &tags)] {
        for t in list.iter() {
            by_id.insert((taxonomy, n(t, "id")), (s(t, "slug"), s(t, "name")));
        }
    }
    for (taxonomy, list) in [("category", &cats), ("post_tag", &tags)] {
        for t in list.iter() {
            let parent = match n(t, "parent") {
                0 => String::new(),
                p => by_id
                    .get(&(taxonomy, p))
                    .map(|x| x.0.clone())
                    .unwrap_or_default(),
            };
            terms.push(Term {
                id: n(t, "id"),
                taxonomy: taxonomy.into(),
                slug: s(t, "slug"),
                parent,
                name: s(t, "name"),
                description: s(t, "description"),
                meta: Vec::new(),
            });
        }
    }

    let statuses = "publish,future,draft,pending,private".to_string();
    let mut items = Vec::new();
    for (route, post_type) in [("/wp/v2/pages", "page"), ("/wp/v2/posts", "post")] {
        for v in c.all(route, &[("status", statuses.clone())]).await? {
            items.push(item(&v, post_type, &logins, &by_id));
        }
    }
    for v in c
        .all("/wp/v2/media", &[("status", "inherit,private".into())])
        .await?
    {
        items.push(item(&v, "attachment", &logins, &by_id));
    }
    items.sort_by_key(|i| i.post_id);
    Ok(RestSite {
        wxr: Wxr {
            channel,
            authors,
            terms,
            items,
        },
        options,
    })
}

fn item(
    v: &Value,
    post_type: &str,
    logins: &HashMap<u64, String>,
    terms: &HashMap<(&str, u64), (String, String)>,
) -> Item {
    let media = post_type == "attachment";
    let mut refs = Vec::new();
    for (field, taxonomy) in [("categories", "category"), ("tags", "post_tag")] {
        for id in v.get(field).and_then(Value::as_array).into_iter().flatten() {
            if let Some((slug, name)) = id.as_u64().and_then(|id| terms.get(&(taxonomy, id))) {
                refs.push(TermRef {
                    domain: taxonomy.into(),
                    slug: slug.clone(),
                    name: name.clone(),
                });
            }
        }
    }
    let mut postmeta = Vec::new();
    if let Some(id) = v
        .get("featured_media")
        .and_then(Value::as_u64)
        .filter(|id| *id > 0)
    {
        postmeta.push(("_thumbnail_id".to_string(), id.to_string()));
    }
    if let Some(t) = v
        .get("template")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    {
        postmeta.push(("_wp_page_template".to_string(), t.to_string()));
    }
    if media {
        if let Some(file) = v.pointer("/media_details/file").and_then(Value::as_str) {
            postmeta.push(("_wp_attached_file".to_string(), file.to_string()));
        }
        let alt = s(v, "alt_text");
        if !alt.is_empty() {
            postmeta.push(("_wp_attachment_image_alt".to_string(), alt));
        }
    }
    if let Some(Value::Object(meta)) = v.get("meta") {
        for (k, val) in meta {
            if let Some(text) = meta_text(val).filter(|t| !t.is_empty()) {
                postmeta.push((k.clone(), text));
            }
        }
    }
    Item {
        title: raw(v, "title"),
        link: s(v, "link"),
        guid: raw(v, "guid"),
        creator: logins.get(&n(v, "author")).cloned().unwrap_or_default(),
        content: raw(v, if media { "description" } else { "content" }),
        excerpt: raw(v, if media { "caption" } else { "excerpt" }),
        post_id: n(v, "id"),
        post_date: date(v, "date"),
        post_date_gmt: date(v, "date_gmt"),
        post_modified_gmt: date(v, "modified_gmt"),
        post_name: s(v, "slug"),
        status: s(v, "status"),
        comment_status: s(v, "comment_status"),
        ping_status: s(v, "ping_status"),
        post_parent: if media { n(v, "post") } else { n(v, "parent") },
        menu_order: v.get("menu_order").and_then(Value::as_i64).unwrap_or(0),
        post_type: post_type.into(),
        post_password: s(v, "password"),
        is_sticky: v.get("sticky").and_then(Value::as_bool).unwrap_or(false),
        attachment_url: media.then(|| s(v, "source_url")),
        terms: refs,
        postmeta,
        comments: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A site whose users never end: the total cap stops the read.
    #[tokio::test]
    async fn a_huge_site_stops_at_the_cap() {
        use axum::extract::Query;
        let app = axum::Router::new().route(
            "/",
            axum::routing::get(|Query(q): Query<HashMap<String, String>>| async move {
                let route = q.get("rest_route").cloned().unwrap_or_default();
                let body = if route == "/wp/v2/users" {
                    let user =
                        serde_json::json!({"id": 1, "username": "u", "name": "x".repeat(1000)});
                    serde_json::to_string(&vec![user; PER_PAGE]).unwrap()
                } else {
                    "{}".to_string()
                };
                (
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    body,
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let src = RestSource {
            site: format!("http://{addr}"),
            user: "admin".into(),
            app_password: "pw".into(),
            allow_private: true,
        };
        let err = read_site_capped(&src, 1024 * 1024)
            .await
            .err()
            .expect("refused");
        assert!(err.contains("larger than 1 MB"), "{err}");
    }
}
