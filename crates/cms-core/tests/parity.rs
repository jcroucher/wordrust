//! E14-12 self-test: two small sites with seeded discrepancies, each of which
//! the parity crawler must report (and nothing else).

use axum::Router;
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use cms_core::import::parity::{CrawlOptions, RouterFetcher, Site, crawl};

fn page(title: &str, h1: &str, extra_head: &str, body: &str) -> Response {
    Html(format!("<html><head><title>{title}</title>{extra_head}</head><body><h1>{h1}</h1>{body}</body></html>")).into_response()
}

fn redirect(to: &'static str) -> Response {
    (StatusCode::MOVED_PERMANENTLY, [(header::LOCATION, to)]).into_response()
}

fn old_site() -> Router {
    Router::new()
        .route("/", get(|| async {
            page("Home – Site", "Home", "", r#"<a href="/a/">a</a> <a href="https://old.test/b/">b</a> <a href="//www.old.test/c/">c</a>
               <a href="/d/">d</a> <a href="/e/">e</a> <a href="/gone/">gone</a> <a href="/moved/">moved</a> <a href="/broken-on-old/">x</a> <a href="/2024/01/">jan</a> <a href="/members/">members</a> <a href="/a/2/">a2</a>
               <a href="/wp-content/uploads/x.jpg">file</a> <a href="mailto:a@b.test">mail</a> <a href="https://elsewhere.test/">out</a>"#)
        }))
        .route("/a/", get(|| async { page("A – Site", "A", r#"<meta name="description" content="Alpha"><link rel="canonical" href="https://old.test/a/">"#, "") }))
        .route("/b/", get(|| async { page("B – Site", "B", r#"<link rel="canonical" href="https://old.test/b/">"#, "") }))
        .route("/c/", get(|| async { page("C – Site", "C", r#"<link rel="canonical" href="https://old.test/c/">"#, "") }))
        .route("/d/", get(|| async { page("D – Site", "D", r#"<meta name="description" content="Delta"><link rel="canonical" href="https://old.test/d/">"#, "") }))
        // A list the new site maps to the home page: compared for status only.
        .route("/2024/01/", get(|| async { page("January 2024 – Site", "Month: January 2024", "", "") }))
        .route("/a/2/", get(|| async { page("A – Page 2 – Site", "A", r#"<link rel="canonical" href="https://old.test/a/2/">"#, "") }))
        .route("/members/", get(|| async { page("Members – Site", "Members", r#"<link rel="canonical" href="https://old.test/members/">"#, "") }))
        .route("/e/", get(|| async { page("E – Site", "E", r#"<link rel="canonical" href="https://old.test/e/">"#, "") }))
        .route("/f/", get(|| async { page("F – Site", "F", "", "") }))
        .route("/gone/", get(|| async { page("Gone – Site", "Gone", "", "") }))
        .route("/moved/", get(|| async { page("Moved – Site", "Moved", "", "") }))
        .route("/wp-sitemap.xml", get(|| async {
            ([(header::CONTENT_TYPE, "application/xml")], "<sitemapindex><sitemap><loc>https://old.test/wp-sitemap-posts-1.xml</loc></sitemap></sitemapindex>").into_response()
        }))
        .route("/wp-sitemap-posts-1.xml", get(|| async {
            ([(header::CONTENT_TYPE, "application/xml")], "<urlset><url><loc>https://old.test/f/</loc></url></urlset>").into_response()
        }))
}

fn new_site() -> Router {
    Router::new()
        .route("/", get(|| async { page("Home · Site", "Home", "", "") }))
        // Same, with another separator; it links to a page that doesn't exist.
        .route(
            "/a",
            get(|| async {
                page(
                    "A · Site",
                    "A",
                    r#"<meta name="description" content="Alpha">"#,
                    r#"<a href="/nowhere">x</a> <a href="/moved/">m</a>"#,
                )
            }),
        )
        .route("/a/", get(|| async { redirect("/a") }))
        .route("/b/", get(|| async { page("Bee · Site", "B", "", "") }))
        .route("/c/", get(|| async { page("C · Site", "See", "", "") }))
        .route(
            "/d/",
            get(|| async {
                page(
                    "D · Site",
                    "D",
                    r#"<meta name="description" content="Different">"#,
                    "",
                )
            }),
        )
        .route(
            "/e/",
            get(|| async {
                page(
                    "E · Site",
                    "E",
                    r#"<link rel="canonical" href="/elsewhere">"#,
                    "",
                )
            }),
        )
        .route("/f/", get(|| async { page("F · Site", "F", "", "") }))
        .route("/moved/", get(|| async { redirect("/moved-here") }))
        .route(
            "/moved-here",
            get(|| async { page("Moved · Site", "Moved", "", "") }),
        )
        .route("/2024/01/", get(|| async { redirect("/") }))
        .route("/a/2/", get(|| async { redirect("/a/") }))
}

#[tokio::test]
async fn reports_every_seeded_discrepancy_and_nothing_else() {
    let (old_f, new_f) = (
        RouterFetcher::new(old_site()),
        RouterFetcher::new(new_site()),
    );
    let old = Site {
        fetcher: &old_f,
        hosts: vec!["old.test".into()],
    };
    let new = Site {
        fetcher: &new_f,
        hosts: vec!["new.test".into()],
    };
    let expected = std::collections::BTreeMap::from([(
        "/members".to_string(),
        "password-protected; a draft here".to_string(),
    )]);
    let r = crawl(
        &old,
        &new,
        &CrawlOptions {
            site_title: "Site".into(),
            expected,
            ..Default::default()
        },
    )
    .await;

    let issues: Vec<(&str, Vec<&str>)> = r
        .pages
        .iter()
        .map(|p| {
            (
                p.url.as_str(),
                p.issues.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        issues,
        [
            ("/", vec![]),
            ("/f/", vec![]),
            ("/2024/01/", vec![]),
            ("/a/", vec![]),
            ("/a/2/", vec![]),
            ("/b/", vec!["title"]),
            ("/c/", vec!["h1"]),
            ("/d/", vec!["description"]),
            ("/e/", vec!["canonical"]),
            ("/gone/", vec!["missing"]),
            ("/members/", vec!["expected"]),
            ("/moved/", vec![]),
        ]
    );
    let moved = r.pages.iter().find(|p| p.url == "/moved/").unwrap();
    assert_eq!(moved.new.redirects, ["301 /moved/ → /moved-here"]);
    assert_eq!(moved.new.status, 200);
    // Linked from the old site but broken there too: not held against the new one.
    assert_eq!(r.old_not_ok.get("/broken-on-old/"), Some(&404));
    let broken: Vec<(&str, &str, u16)> = r
        .broken_links
        .iter()
        .map(|b| (b.on.as_str(), b.href.as_str(), b.status))
        .collect();
    assert_eq!(broken, [("/a", "/nowhere", 404)]);
    let s = &r.summary;
    assert_eq!(
        (s.urls, s.reachable, s.missing, s.excluded, s.broken_links),
        (12, 10, 1, 1, 1)
    );
    assert_eq!(
        (
            s.title_mismatches,
            s.description_mismatches,
            s.h1_mismatches,
            s.canonical_mismatches
        ),
        (1, 1, 1, 1)
    );
    // The report is JSON.
    let json = serde_json::to_value(&r).unwrap();
    assert_eq!(json["pages"][5]["old"]["title"], "B – Site");
}
