//! E14-11: every URL the old WordPress site answered keeps working after the
//! M5 fixture site is imported (200, or 301s ending in a 200), and the menus
//! keep their structure. The URLs are every shape the old site exposes for
//! its items, terms, dates, authors, feeds and pages, generated from the export.
mod common;

use std::collections::BTreeSet;
use std::path::Path;

use axum::http::StatusCode;
use cms_core::auth::Role;
use cms_core::import::{self, Options};
use common::{TestApp, setup};

const SITE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/wp-site");

/// The status at the end of the redirect chain, and the hops taken.
async fn follow(app: &TestApp, url: &str) -> (StatusCode, Vec<String>) {
    let mut hops = vec![url.to_string()];
    let mut current = url.to_string();
    for _ in 0..6 {
        let res = app.get(&current).await;
        if res.status == StatusCode::MOVED_PERMANENTLY {
            current = res.location().to_string();
            hops.push(current.clone());
            continue;
        }
        return (res.status, hops);
    }
    (StatusCode::LOOP_DETECTED, hops)
}

fn path_of(link: &str) -> String {
    let u = url::Url::parse(link).unwrap();
    match u.query() {
        Some(q) => format!("{}?{q}", u.path()),
        None => u.path().to_string(),
    }
}

#[tokio::test]
async fn every_old_url_answers_200_or_301() {
    let app = setup("url_map_site").await;
    app.user("admin@example.com", Role::Admin).await;
    let site = Path::new(SITE);
    let (_, report) = import::run_local(
        &app.state,
        None,
        &site.join("site.xml"),
        Some(&site.join("uploads")),
        Options::default(),
    )
    .await
    .expect("import");
    let wxr = cms_wp::parse_wxr(std::io::BufReader::new(
        std::fs::File::open(site.join("site.xml")).unwrap(),
    ))
    .unwrap();

    let mut urls: BTreeSet<String> = BTreeSet::new();
    let mut exceptions = Vec::new();
    for item in &wxr.items {
        let public = item.status == "publish" && item.post_password.is_empty();
        match item.post_type.as_str() {
            "post" | "page" if public => {
                urls.insert(path_of(&item.link));
                urls.insert(format!("/?p={}", item.post_id));
                if item.post_type == "page" {
                    urls.insert(format!("/?page_id={}", item.post_id));
                } else {
                    let base = path_of(&item.link).trim_end_matches('/').to_string();
                    urls.insert(format!("{base}/feed/"));
                    urls.insert(format!("{base}/embed/"));
                    let d = item.post_date.unwrap();
                    urls.insert(d.format("/%Y/").to_string());
                    urls.insert(d.format("/%Y/%m/").to_string());
                    urls.insert(d.format("/%Y/%m/%d/").to_string());
                }
            }
            // Password-protected posts are drafts here (reported): not public.
            "post" | "page" if item.status == "publish" => exceptions.push(path_of(&item.link)),
            "attachment"
                if !item
                    .attachment_url
                    .as_deref()
                    .unwrap_or("")
                    .contains("lost.jpg") =>
            {
                urls.insert(path_of(&item.link));
                urls.insert(format!("/?attachment_id={}", item.post_id));
                urls.insert(path_of(item.attachment_url.as_deref().unwrap()));
            }
            _ => {}
        }
    }
    let path_chain = |t: &cms_wp::wxr::Term| {
        let mut chain = vec![t.slug.clone()];
        let mut parent = t.parent.clone();
        while let Some(p) = wxr
            .terms
            .iter()
            .find(|x| x.taxonomy == t.taxonomy && x.slug == parent && !parent.is_empty())
        {
            chain.insert(0, p.slug.clone());
            parent = p.parent.clone();
        }
        chain.join("/")
    };
    for t in &wxr.terms {
        let base = match t.taxonomy.as_str() {
            "category" => "category",
            "post_tag" => "tag",
            _ => continue,
        };
        urls.insert(format!("/{base}/{}/", path_chain(t)));
        urls.insert(format!("/{base}/{}/feed/", path_chain(t)));
        // Without pretty permalinks: `?cat=ID`, `?tag=slug`.
        urls.insert(match base {
            "category" => format!("/?cat={}", t.id),
            _ => format!("/?tag={}", t.slug),
        });
    }
    for a in &wxr.authors {
        urls.insert(format!("/author/{}/", a.login));
        urls.insert(format!("/?author={}", a.id));
    }
    for u in [
        "/",
        "/feed/",
        "/comments/feed/",
        "/page/2/",
        "/category/news/page/2/",
        "/?s=rust",
        "/blog/",
    ] {
        urls.insert(u.to_string());
    }
    assert!(urls.len() > 700, "{} URLs", urls.len());

    let mut broken = Vec::new();
    for u in &urls {
        let (status, hops) = follow(&app, u).await;
        if status != StatusCode::OK {
            broken.push(format!("{status}: {}", hops.join(" → ")));
        }
    }
    assert!(
        broken.is_empty(),
        "{} of {} old URLs don't end in a 200:\n{}",
        broken.len(),
        urls.len(),
        broken.join("\n")
    );

    // The one exception, reported: the password-protected post is a draft.
    assert_eq!(exceptions.len(), 1);
    assert_eq!(app.get(&exceptions[0]).await.status, StatusCode::NOT_FOUND);
    assert!(report.items.iter().any(|i| {
        i.warnings
            .iter()
            .any(|w| w.message.contains("password-protected"))
    }));
}

#[tokio::test]
async fn menus_keep_their_structure() {
    let app = setup("url_map_menus").await;
    app.user("admin@example.com", Role::Admin).await;
    let site = Path::new(SITE);
    let (_, report) = import::run_local(
        &app.state,
        None,
        &site.join("site.xml"),
        None,
        Options::default(),
    )
    .await
    .expect("import");
    assert_eq!(report.counts.get("menus"), Some(&2), "{:?}", report.counts);
    assert_eq!(report.counts.get("menu_items"), Some(&12));

    let menus = cms_core::menus::list(&app.state.pool).await.unwrap();
    let main = menus.iter().find(|m| m.name == "Main").unwrap();
    let resolved = cms_core::menus::resolve(&app.state, &main.items)
        .await
        .unwrap();
    let shape: Vec<(String, String, Vec<String>)> = resolved
        .iter()
        .map(|n| {
            (
                n.title.clone(),
                n.path.clone(),
                n.children.iter().map(|c| c.title.clone()).collect(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            ("Home".into(), "/home".into(), vec![]),
            (
                "About Us".into(),
                "/about".into(),
                vec!["Team".into(), "Careers".into()]
            ),
            ("Services".into(), "/services".into(), vec![]),
            ("Blog".into(), "/blog".into(), vec![]),
            ("News".into(), "/category/news".into(), vec![]),
            ("Locations".into(), "/locations".into(), vec![]),
            ("GitHub".into(), "https://github.com/example".into(), vec![]),
        ]
    );
    let footer = menus.iter().find(|m| m.name == "Footer").unwrap();
    let footer = cms_core::menus::resolve(&app.state, &footer.items)
        .await
        .unwrap();
    let paths: Vec<&str> = footer.iter().map(|n| n.path.as_str()).collect();
    assert_eq!(paths[0], "/contact");
    assert_eq!(paths[2], "/feed", "the old site's feed link points here");

    // Run again: the same menus, updated in place.
    import::run_local(
        &app.state,
        None,
        &site.join("site.xml"),
        None,
        Options::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        cms_core::menus::list(&app.state.pool).await.unwrap().len(),
        2
    );
}
