//! `test-host --goldens <module>`: replays a converted module's goldens
//! (E16c-11, `docs/migration/plugins.md` §3.4) against the site with the
//! module, and scores them.
//!
//! The module's `tests/goldens/` holds the oracle's goldens (normalised,
//! one `<id>.json` each), `setup.json` (the same content and site settings
//! the oracle's `setup.php` made: `{site: {title, tagline}, objects: [{type,
//! title, slug, text or doc}]}`) and optionally `waivers.json` (`{id: reason}`).
//! Each golden's request is made as WordPress's was (anonymous only, for
//! now [I]); WordPress's trailing-slash paths map to ours.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context;
use axum::body::Body;
use axum::http::Request;
use cms_plugconv::{goldens, replay};
use serde_json::{Value, json};
use tower::ServiceExt;

/// Our path for a WordPress one: `/a/b/` → `/a/b`.
fn our_path(wp: &str) -> String {
    let (path, query) = wp.split_once('?').map_or((wp, None), |(p, q)| (p, Some(q)));
    let path = if path.len() > 1 {
        path.trim_end_matches('/')
    } else {
        path
    };
    match query {
        Some(q) => format!("{path}?{q}"),
        None => path.to_string(),
    }
}

async fn setup(state: &cms_core::AppState, setup: &Value) -> anyhow::Result<()> {
    for (key, setting) in [
        ("title", cms_core::site_settings::TITLE),
        ("tagline", cms_core::site_settings::TAGLINE),
    ] {
        if let Some(v) = setup["site"].get(key) {
            cms_core::settings::set(&state.pool, setting, v).await?;
        }
    }
    let writer = cms_core::objects::Writer::Module {
        module: "goldens",
        user: None,
    };
    for o in setup["objects"].as_array().into_iter().flatten() {
        let ty = o["type"].as_str().context("an object needs a type")?;
        let mut input = json!({ "title": o["title"], "status": "published" });
        if let Some(slug) = o["slug"].as_str() {
            input["slug"] = json!(slug);
        }
        if o["doc"].is_object() {
            input["body"] = o["doc"].clone();
        } else if let Some(text) = o["text"].as_str() {
            input["body"] = json!({ "type": "doc", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": text }] }] });
        }
        let mut conn = state.pool.acquire().await?;
        cms_core::objects::create_in(
            &mut conn,
            state,
            &writer,
            ty,
            input.as_object().expect("an object"),
        )
        .await
        .map_err(|e| anyhow::anyhow!("creating {ty} {}: {}", o["title"], e.message))?;
    }
    Ok(())
}

pub async fn run(state: cms_core::AppState, module: &Path) -> anyhow::Result<replay::Score> {
    let dir = module.join("tests/goldens");
    let read = |name: &str| -> anyhow::Result<Option<Value>> {
        let p = dir.join(name);
        if !p.is_file() {
            return Ok(None);
        }
        Ok(Some(
            serde_json::from_slice(&std::fs::read(&p)?)
                .with_context(|| format!("parsing {}", p.display()))?,
        ))
    };
    setup(&state, &read("setup.json")?.unwrap_or(Value::Null)).await?;
    let waivers: BTreeMap<String, String> = read("waivers.json")?
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".json") && !matches!(n.as_str(), "setup.json" | "waivers.json"))
        .collect();
    names.sort();
    let app = cms_core::server::app(state.clone());
    let mut outcomes = Vec::new();
    for name in names {
        let golden = goldens::normalise(&read(&name)?.unwrap_or_default());
        let mut ours = json!({ "id": golden["id"], "mail": [], "egress": [] });
        let before: i64 = sqlx::query_scalar("SELECT count(*) FROM emails")
            .fetch_one(&state.pool)
            .await?;
        if let Some(path) = golden["request"]["path"].as_str() {
            let method = golden["request"]["method"].as_str().unwrap_or("GET");
            let req = Request::builder()
                .method(method)
                .uri(our_path(path))
                .header("host", "goldens.invalid")
                .body(Body::empty())?;
            let res = app.clone().oneshot(req).await?;
            let status = res.status().as_u16();
            let body = axum::body::to_bytes(res.into_body(), 16 * 1024 * 1024).await?;
            let html = String::from_utf8_lossy(&body);
            let body = match golden["select"].as_str() {
                Some(sel) => json!(replay::select(&html, sel)),
                None => json!(html),
            };
            ours["http"] = json!({ "status": status, "body": body });
        }
        // Mail the request sent, as the oracle records it.
        let mails: Vec<(String, Value)> =
            sqlx::query_as("SELECT to_addr, data FROM emails ORDER BY created_at, id OFFSET $1")
                .bind(before)
                .fetch_all(&state.pool)
                .await?;
        ours["mail"] =
            json!(mails
            .into_iter()
            .map(|(to, d)| json!({ "to": [to], "subject": d["subject"], "message": d["text"] }))
            .collect::<Vec<_>>());
        let ours = goldens::normalise(&ours);
        outcomes.push(replay::compare(&golden, &ours));
    }
    Ok(replay::score(outcomes, &waivers))
}

#[cfg(test)]
mod tests {
    #[test]
    fn paths_map() {
        assert_eq!(super::our_path("/opening-night/"), "/opening-night");
        assert_eq!(super::our_path("/"), "/");
        assert_eq!(super::our_path("/a/?x=1"), "/a?x=1");
    }
}
