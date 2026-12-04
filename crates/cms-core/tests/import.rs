//! WordPress import against the real fixture export (`fixtures/wp`).
mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::auth::Role;
use cms_core::import::{self, Options, report::Report};
use common::{Session, TestApp, setup};
use serde_json::{Value, json};

fn fixture(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/wp")
        .join(rel)
}

async fn import_fixture(app: &TestApp, options: Options) -> Report {
    let (_, report) = import::run_local(
        &app.state,
        None,
        &fixture("basic-site.xml"),
        Some(&fixture("uploads")),
        options,
    )
    .await
    .expect("import runs");
    report
}

async fn count(app: &TestApp, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn page_by_slug(app: &TestApp, slug: &str) -> Value {
    let (id,): (uuid::Uuid,) = sqlx::query_as("SELECT id FROM obj_core_page WHERE slug = $1")
        .bind(slug)
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    cms_core::objects::get(&app.state, "core.page", id)
        .await
        .unwrap()
}

/// Published items in the fixture: (WordPress permalink path, new path).
const PUBLISHED: &[(&str, &str)] = &[
    ("/about/", "/about"),
    ("/about/team/", "/about/team"),
    ("/about/team/history/", "/about/team/history"),
    ("/contact/", "/contact"),
    ("/services/", "/services"),
    ("/sample-page/", "/sample-page"),
    ("/2024/02/hello-rust/", "/2024/02/hello-rust"),
    (
        "/2024/02/classic-editor-post/",
        "/2024/02/classic-editor-post",
    ),
    ("/2024/05/benchmarks/", "/2024/05/benchmarks"),
    ("/2024/06/embed-and-html/", "/2024/06/embed-and-html"),
    (
        "/2024/06/migration-checklist/",
        "/2024/06/migration-checklist",
    ),
    ("/2024/07/unicode-post/", "/2024/07/unicode-post"),
    ("/2024/07/yoast-post/", "/2024/07/yoast-post"),
    ("/2024/07/rank-math-post/", "/2024/07/rank-math-post"),
    ("/2024/08/editor-post/", "/2024/08/editor-post"),
];

#[tokio::test]
async fn imports_the_fixture_site() {
    let app = setup("import_full").await;
    app.user("admin@example.com", Role::Admin).await;
    let report = import_fixture(&app, Options::default()).await;

    assert_eq!(report.count("posts"), 12, "{:#?}", report.counts);
    assert_eq!(report.count("pages"), 8);
    assert_eq!(report.count("attachments"), 4);
    assert_eq!(report.count("categories"), 4);
    assert_eq!(report.count("tags"), 4);
    assert_eq!(report.count("authors"), 2);
    assert_eq!(report.count("users_created"), 2);
    assert_eq!(report.count("created"), 20);
    assert!(
        report.media_failures.is_empty(),
        "{:?}",
        report.media_failures
    );
    assert_eq!(count(&app, "obj_core_article").await, 12);
    assert_eq!(count(&app, "obj_core_page").await, 8);
    assert_eq!(count(&app, "media").await, 4);

    // Every published item is reachable, at its new path and its old permalink.
    for (old, new) in PUBLISHED {
        let res = app.get(new).await;
        assert_eq!(res.status, StatusCode::OK, "{new}");
        let res = app.get(old).await;
        assert!(
            res.status == StatusCode::OK || res.status == StatusCode::MOVED_PERMANENTLY,
            "{old}: {}",
            res.status
        );
    }
    // Drafts, private and trashed items aren't public.
    for path in ["/internal-notes", "/privacy-policy", "/2024/08/draft-post"] {
        assert_eq!(app.get(path).await.status, StatusCode::NOT_FOUND, "{path}");
    }
    assert!(
        report
            .skipped
            .iter()
            .any(|s| s.wp_id == 25 && s.reason.contains("trash"))
    );

    // ?p= / ?page_id= links go to the new address.
    let res = app.get("/?p=14").await;
    assert_eq!(res.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(res.location(), "/2024/02/hello-rust");
    let res = app.get("/?page_id=8").await;
    assert_eq!(res.location(), "/about");

    // Media: stored, served, linked from content, old upload URLs redirect.
    let about = page_by_slug(&app, "about").await;
    let image = about["body"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["type"] == "image")
        .expect("about has an image");
    let src = image["attrs"]["src"].as_str().unwrap();
    assert!(src.starts_with("/media/"), "{src}");
    assert!(image["attrs"]["mediaId"].is_string());
    assert!(image["attrs"].get("wpId").is_none());
    let res = app.get(src).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers[header::CONTENT_TYPE], "image/jpeg");
    let res = app
        .get("/wp-content/uploads/2024/03/harbour-300x46.jpg")
        .await;
    assert_eq!(res.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(res.location(), src);
    assert!(about["featured_image"].is_string(), "{about}");
    assert_eq!(about["seo_title"], "About Us | Fixture Site");

    // Links to the old site point at the new paths (including later items).
    let body = about["body"].to_string();
    assert!(body.contains("\"/2024/02/hello-rust\""), "{body}");
    assert!(!body.contains("fixture.example.test"), "{body}");

    // The site takes the WordPress title while it still has the default.
    assert_eq!(
        cms_core::settings::get_str(&app.state.pool, "site.title", "")
            .await
            .unwrap(),
        "Fixture Site"
    );

    // Parent pages and hierarchy.
    let history = page_by_slug(&app, "history").await;
    assert_eq!(history["path"], "/about/team/history");

    // SEO from Yoast and Rank Math.
    let yoast: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT seo_title, seo_description FROM obj_core_article WHERE slug = 'yoast-post'",
    )
    .fetch_one(&app.state.pool)
    .await
    .unwrap();
    assert_eq!(yoast.0.as_deref(), Some("SEO Title From Yoast"));
    assert_eq!(yoast.1.as_deref(), Some("Meta description from Yoast."));

    // Plugin meta with no field here isn't kept as hidden extra data unless
    // someone chose that in the migration wizard: it can hold personal data.
    let ext: Vec<String> = sqlx::query_scalar(
        "SELECT ext::text FROM obj_core_article WHERE ext <> '{}'::jsonb \
         UNION ALL SELECT ext::text FROM obj_core_page WHERE ext <> '{}'::jsonb",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap();
    assert!(ext.is_empty(), "{ext:?}");

    // Unsupported content is reported per item.
    let services = report
        .items
        .iter()
        .find(|i| i.title == "Services")
        .expect("services needs review");
    assert!(
        services
            .warnings
            .iter()
            .any(|w| w.kind == "unsupported_block" && w.name == "acme/pricing-table")
    );
    let private = report.items.iter().find(|i| i.wp_id == 13).unwrap();
    assert!(private.warnings[0].message.contains("private"));

    // Authors became accounts without a usable password.
    let emails: Vec<&str> = report
        .users_created
        .iter()
        .map(|u| u.email.as_str())
        .collect();
    assert_eq!(emails, ["ada@example.test", "eddie@example.test"]);
    assert!(report.users_created.iter().all(|u| u.needs_reset));
    let hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE email = 'ada@example.test'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert!(hash.is_none());
}

#[tokio::test]
async fn re_import_is_idempotent_and_keeps_edits() {
    let app = setup("import_rerun").await;
    let admin = app.admin().await;
    import_fixture(&app, Options::default()).await;
    let revisions = count(&app, "revisions").await;

    let again = import_fixture(&app, Options::default()).await;
    assert_eq!(again.count("created"), 0, "{:#?}", again.counts);
    assert_eq!(again.count("unchanged"), 20);
    assert_eq!(count(&app, "obj_core_article").await, 12);
    assert_eq!(count(&app, "obj_core_page").await, 8);
    assert_eq!(count(&app, "media").await, 4);
    assert_eq!(count(&app, "users").await, 3);
    assert_eq!(count(&app, "terms").await, 8);
    assert_eq!(
        count(&app, "revisions").await,
        revisions,
        "no writes on a no-op re-run"
    );
    // Warnings are still reported on a re-run.
    assert!(again.items.iter().any(|i| i.title == "Services"));

    // Someone edits a page: a re-run keeps the edit.
    let about = page_by_slug(&app, "about").await;
    let edited = json!({"type": "doc", "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": "Edited by a person."}]}
    ]});
    let res = app
        .call(
            Method::PATCH,
            &format!(
                "/api/v1/objects/core.page/{}",
                about["id"].as_str().unwrap()
            ),
            Some(&admin),
            Some(json!({"version": about["version"], "body": edited})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    let kept = import_fixture(&app, Options::default()).await;
    assert_eq!(kept.count("kept_edited"), 1);
    assert!(
        kept.skipped
            .iter()
            .any(|s| s.wp_id == 8 && s.reason.contains("Edited"))
    );
    assert_eq!(page_by_slug(&app, "about").await["body"], edited);

    // With overwrite, the WordPress version comes back.
    let over = import_fixture(
        &app,
        Options {
            overwrite: true,
            ..Options::default()
        },
    )
    .await;
    assert_eq!(over.count("updated"), 1, "{:#?}", over.counts);
    let restored = page_by_slug(&app, "about").await;
    assert_ne!(restored["body"], edited);
    assert!(restored["body"].to_string().contains("We build "));
    // And it counts as unedited again.
    let after = import_fixture(&app, Options::default()).await;
    assert_eq!(after.count("unchanged"), 20);
}

fn zip_of(dir: &Path, prefix: &str) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let rel = path
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                zip.start_file(format!("{prefix}{rel}"), opts).unwrap();
                zip.write_all(&std::fs::read(&path).unwrap()).unwrap();
            }
        }
        zip.finish().unwrap();
    }
    buf.into_inner()
}

fn evil_zip() -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("../../evil.txt", opts).unwrap();
        zip.write_all(b"pwned").unwrap();
        zip.finish().unwrap();
    }
    buf.into_inner()
}

/// A multipart body with files (`name`, `filename`, bytes) and text fields.
fn form(files: &[(&str, &str, &[u8])], fields: &[(&str, &str)]) -> (String, Vec<u8>) {
    let boundary = "wordrust-test-boundary";
    let mut body = Vec::new();
    for (name, filename, bytes) in files {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn post_form(app: &TestApp, s: &Session, ct: String, body: Vec<u8>) -> common::Res {
    app.send(
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/imports/wxr")
            .header(header::COOKIE, &s.cookie)
            .header("x-csrf-token", &s.csrf)
            .header(header::CONTENT_TYPE, ct)
            .body(Body::from(body))
            .unwrap(),
    )
    .await
}

#[test]
fn zip_slip_is_rejected() {
    let dir = std::env::temp_dir().join("wordrust-zip-slip");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("evil.zip");
    std::fs::write(&path, evil_zip()).unwrap();
    let err = import::sources::check_zip(&path).unwrap_err();
    assert!(err.contains("unsafe path"), "{err}");
    let out = dir.join("out");
    assert!(import::sources::extract_zip(&path, &out).is_err());
    assert!(!dir.join("evil.txt").exists());
}

#[tokio::test]
async fn import_over_http() {
    let app = setup("import_http").await;
    let admin = app.admin().await;
    let wxr = std::fs::read(fixture("basic-site.xml")).unwrap();
    let uploads = zip_of(&fixture("uploads"), "wp-content/uploads/");

    // Authors and editors can't import.
    app.user("ed@example.com", Role::Editor).await;
    let editor = app.login("ed@example.com").await;
    let (ct, body) = form(&[("wxr", "export.xml", &wxr)], &[]);
    assert_eq!(
        post_form(&app, &editor, ct, body).await.status,
        StatusCode::FORBIDDEN
    );

    // Not a WXR file.
    let (ct, body) = form(&[("wxr", "notes.txt", b"hello")], &[]);
    let res = post_form(&app, &admin, ct, body).await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );
    assert!(res.json()["error"]["fields"]["wxr"].is_string());

    // A zip-slip uploads zip is refused before anything runs.
    let evil = evil_zip();
    let (ct, body) = form(
        &[("wxr", "export.xml", &wxr), ("uploads", "u.zip", &evil)],
        &[],
    );
    let res = post_form(&app, &admin, ct, body).await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );
    assert!(res.json()["error"]["fields"]["uploads"].is_string());

    // The real thing.
    let (ct, body) = form(
        &[
            ("wxr", "export.xml", &wxr),
            ("uploads", "uploads.zip", &uploads),
        ],
        &[("fetch_media", "false"), ("overwrite", "false")],
    );
    let res = post_form(&app, &admin, ct, body).await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    let run_id = res.json()["run_id"].as_str().unwrap().to_string();

    let mut run = Value::Null;
    for _ in 0..200 {
        run = app
            .call(
                Method::GET,
                &format!("/api/v1/imports/{run_id}"),
                Some(&admin),
                None,
            )
            .await
            .json();
        if matches!(run["status"].as_str(), Some("done" | "failed")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(run["status"], "done", "{run:#}");
    assert_eq!(run["source"], "https://fixture.example.test");
    assert_eq!(run["report"]["counts"]["posts"], 12);
    assert_eq!(run["report"]["counts"]["pages"], 8);
    assert_eq!(run["report"]["counts"]["attachments"], 4);
    assert!(
        run["report"]["media_failures"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(run["progress"]["phase"], "done");
    assert!(run["started_at"].is_string());

    let list = app
        .call(Method::GET, "/api/v1/imports", Some(&admin), None)
        .await
        .json();
    assert_eq!(list[0]["id"], run_id.as_str());
    assert_eq!(list[0]["report"]["counts"]["posts"], 12);

    // The uploaded files are cleaned up after the run.
    let work = import::work_dir(&app.state, run_id.parse().unwrap());
    for _ in 0..50 {
        if !work.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!work.exists());
    assert_eq!(app.get("/about").await.status, StatusCode::OK);
}

#[tokio::test]
async fn missing_media_is_reported() {
    let app = setup("import_nomedia").await;
    app.user("admin@example.com", Role::Admin).await;
    let (_, report) = import::run_local(
        &app.state,
        None,
        &fixture("basic-site.xml"),
        None,
        Options::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.count("media_failures"), 4);
    assert!(report.media_failures[0].reason.contains("uploads"));
    // Content still imports, with the featured image flagged.
    assert_eq!(report.count("posts"), 12);
    assert!(report.items.iter().any(|i| {
        i.warnings
            .iter()
            .any(|w| w.message.contains("featured image"))
    }));
}

/// E14-09: the same photo uploaded twice in WordPress (two attachments, two
/// file names, identical bytes) is one media item here, and both old URLs and
/// the content that used either point at it.
#[tokio::test]
async fn identical_uploads_are_one_media_item() {
    let app = setup("import_dedupe").await;
    app.user("admin@example.com", Role::Admin).await;
    let dir = std::env::temp_dir().join(format!("wordrust-dedupe-{}", std::process::id()));
    let uploads = dir.join("uploads/2024/01");
    std::fs::create_dir_all(&uploads).unwrap();
    let photo = std::fs::read(fixture("uploads/2024/03/ferris.jpg")).unwrap();
    std::fs::write(uploads.join("photo.jpg"), &photo).unwrap();
    std::fs::write(uploads.join("photo-1.jpg"), &photo).unwrap();
    let attachment = |id: u32, file: &str| {
        format!(
            r#"<item><title><![CDATA[{file}]]></title><link>https://dup.test/{file}/</link><guid isPermaLink="false">https://dup.test/?attachment_id={id}</guid>
<wp:post_id>{id}</wp:post_id><wp:post_date><![CDATA[2024-01-05 09:00:00]]></wp:post_date><wp:post_date_gmt><![CDATA[2024-01-05 09:00:00]]></wp:post_date_gmt>
<wp:post_name><![CDATA[{id}]]></wp:post_name><wp:status><![CDATA[inherit]]></wp:status><wp:post_type><![CDATA[attachment]]></wp:post_type>
<wp:attachment_url><![CDATA[https://dup.test/wp-content/uploads/2024/01/{file}]]></wp:attachment_url>
<wp:postmeta><wp:meta_key><![CDATA[_wp_attached_file]]></wp:meta_key><wp:meta_value><![CDATA[2024/01/{file}]]></wp:meta_value></wp:postmeta></item>"#
        )
    };
    let wxr = format!(
        r#"<?xml version="1.0" encoding="UTF-8" ?>
<rss version="2.0" xmlns:excerpt="http://wordpress.org/export/1.2/excerpt/" xmlns:content="http://purl.org/rss/1.0/modules/content/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:wp="http://wordpress.org/export/1.2/">
<channel><title>Dup</title><link>https://dup.test</link><wp:wxr_version>1.2</wp:wxr_version><wp:base_site_url>https://dup.test</wp:base_site_url><wp:base_blog_url>https://dup.test</wp:base_blog_url>
{}{}
<item><title><![CDATA[Two photos]]></title><link>https://dup.test/2024/01/two/</link><guid isPermaLink="false">https://dup.test/?p=3</guid><dc:creator><![CDATA[x]]></dc:creator>
<content:encoded><![CDATA[<img src="https://dup.test/wp-content/uploads/2024/01/photo.jpg" alt="a"/> <img src="https://dup.test/wp-content/uploads/2024/01/photo-1.jpg" alt="b"/>]]></content:encoded>
<wp:post_id>3</wp:post_id><wp:post_date><![CDATA[2024-01-06 09:00:00]]></wp:post_date><wp:post_date_gmt><![CDATA[2024-01-06 09:00:00]]></wp:post_date_gmt>
<wp:post_name><![CDATA[two]]></wp:post_name><wp:status><![CDATA[publish]]></wp:status><wp:post_type><![CDATA[post]]></wp:post_type></item>
</channel></rss>"#,
        attachment(1, "photo.jpg"),
        attachment(2, "photo-1.jpg")
    );
    let path = dir.join("dup.xml");
    std::fs::write(&path, wxr).unwrap();
    let (_, report) = import::run_local(
        &app.state,
        None,
        &path,
        Some(&dir.join("uploads")),
        Options::default(),
    )
    .await
    .expect("import");
    assert_eq!(report.counts["attachments"], 2, "{:?}", report.counts);
    assert_eq!(
        count(&app, "media").await,
        1,
        "identical bytes, one media item"
    );
    let (sha, name): (String, String) = sqlx::query_as("SELECT sha256, filename FROM media")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    let stored = format!("/media/{sha}/{name}");
    let body: String =
        sqlx::query_scalar("SELECT body::text FROM obj_core_article WHERE slug = 'two'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(body.matches(&stored).count(), 2, "{body}");
    for old in [
        "/wp-content/uploads/2024/01/photo.jpg",
        "/wp-content/uploads/2024/01/photo-1.jpg",
    ] {
        let loc: Option<String> = sqlx::query_scalar("SELECT location FROM routes WHERE path = $1")
            .bind(old)
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
        assert_eq!(loc.as_deref(), Some(stored.as_str()), "{old}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
