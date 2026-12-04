//! The migration wizard's Source → Inventory → Mapping API (E14-04) against
//! the M5 fixture site (`fixtures/wp-site`).
mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::auth::Role;
use cms_core::import::migration;
use cms_core::objects::Actor;
use common::{Session, TestApp, setup};
use serde_json::{Value, json};

const SITE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/wp-site/site.xml"
);

async fn upload(app: &TestApp, s: &Session, filename: &str, bytes: &[u8]) -> common::Res {
    let boundary = "wordrust-test-boundary";
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"wxr\"; filename=\"{filename}\"\r\nContent-Type: application/xml\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    app.send(
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/migrations")
            .header(header::COOKIE, &s.cookie)
            .header("x-csrf-token", &s.csrf)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap(),
    )
    .await
}

fn rule<'a>(plan: &'a mut Value, key: &str) -> &'a mut Value {
    plan["fields"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["from"] == key && r["post_type"] == "post")
        .unwrap()
}

#[tokio::test]
async fn inventory_plan_and_preview() {
    let app = setup("migrations_api").await;
    let admin = app.admin().await;
    let site = std::fs::read(SITE).unwrap();

    // Editors can't start a migration.
    app.user("ed@example.com", Role::Editor).await;
    let editor = app.login("ed@example.com").await;
    assert_eq!(
        upload(&app, &editor, "site.xml", &site).await.status,
        StatusCode::FORBIDDEN
    );

    let res = upload(&app, &admin, "site.xml", &site).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let id = res.json()["id"].as_str().unwrap().to_string();
    // The export is kept under the data root for the dry run.
    let kept = app
        .state
        .config
        .data_dir
        .join("migrations")
        .join(&id)
        .join("export.xml");
    assert_eq!(std::fs::read(&kept).unwrap(), site);

    let m = app
        .call(
            Method::GET,
            &format!("/api/v1/migrations/{id}"),
            Some(&admin),
            None,
        )
        .await
        .json();
    assert_eq!(m["source"], "site.xml");
    assert_eq!(m["site_url"], "https://fixture.example.test");
    assert_eq!(
        m["inventory"]["post_types"]["post"]["by_status"]["publish"],
        200
    );
    assert_eq!(
        m["inventory"]["post_types"]["page"]["by_status"]["publish"],
        50
    );
    assert_eq!(m["errors"], json!([]));
    assert!(
        m["targets"]["types"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == "core.article")
    );
    let article_fields: Vec<&str> = m["targets"]["fields"]["core.article"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(
        !article_fields.contains(&"title"),
        "the importer's own fields aren't offered"
    );

    let list = app
        .call(Method::GET, "/api/v1/migrations", Some(&admin), None)
        .await
        .json();
    assert_eq!(list[0]["id"], id.as_str());

    // Rename custom_rating → rating; the preview shows the new name.
    let mut plan = m["plan"].clone();
    let r = rule(&mut plan, "custom_rating");
    r["to"] = json!("rating");
    r["origin"] = json!("user");
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/migrations/{id}/plan"),
            Some(&admin),
            Some(plan.clone()),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    let wxr =
        cms_wp::parse_wxr(std::io::BufReader::new(std::fs::File::open(SITE).unwrap())).unwrap();
    let wp_id = wxr
        .items
        .iter()
        .find(|i| i.post_name == "serialized-meta")
        .unwrap()
        .post_id;
    let p = app
        .call(
            Method::GET,
            &format!("/api/v1/migrations/{id}/preview?wp_id={wp_id}"),
            Some(&admin),
            None,
        )
        .await
        .json();
    let item = &p["items"][0];
    assert_eq!(item["target"], "core.article");
    assert_eq!(item["ext"]["rating"], 5);
    assert!(item["ext"].get("custom_rating").is_none());
    assert!(
        item["problems"]["_fixture_foreign_object"]
            .as_str()
            .unwrap()
            .contains("Acme_Widget")
    );

    let p = app
        .call(
            Method::GET,
            &format!("/api/v1/migrations/{id}/preview?post_type=page&limit=3"),
            Some(&admin),
            None,
        )
        .await
        .json();
    assert_eq!(p["items"].as_array().unwrap().len(), 3);
    assert!(
        p["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["target"] == "core.page")
    );

    // A bad edit is refused, keyed by where it is, and the saved plan is unchanged.
    let mut bad = plan.clone();
    rule(&mut bad, "custom_rating")["to"] = json!("Not A Name");
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/migrations/{id}/plan"),
            Some(&admin),
            Some(bad),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        res.json()["error"]["fields"]["fields.post.custom_rating"].is_string(),
        "{}",
        res.text()
    );
    let m = app
        .call(
            Method::GET,
            &format!("/api/v1/migrations/{id}"),
            Some(&admin),
            None,
        )
        .await
        .json();
    let mut saved = m["plan"].clone();
    assert_eq!(rule(&mut saved, "custom_rating")["to"], "rating");
}

#[tokio::test]
async fn a_file_that_isnt_an_export_is_refused_and_not_kept() {
    let app = setup("migrations_bad_upload").await;
    let admin = app.admin().await;
    let res = upload(&app, &admin, "notes.xml", b"<html><body>hi</body></html>").await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );
    assert!(res.json()["error"]["fields"]["wxr"].is_string());
    let dir = app.state.config.data_dir.join("migrations");
    let left = std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
    assert_eq!(left, 0, "nothing left in {}", dir.display());
}

fn zip_dir(dir: &std::path::Path) -> Vec<u8> {
    use std::io::Write;
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    let rel = p
                        .strip_prefix(dir)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    zip.start_file(format!("wp-content/uploads/{rel}"), opts)
                        .unwrap();
                    zip.write_all(&std::fs::read(&p).unwrap()).unwrap();
                }
            }
        }
        zip.finish().unwrap();
    }
    buf.into_inner()
}

async fn upload_with_media(app: &TestApp, s: &Session) -> String {
    let site = std::fs::read(SITE).unwrap();
    let uploads = zip_dir(&std::path::Path::new(SITE).with_file_name("uploads"));
    let boundary = "wordrust-test-boundary";
    let mut body = Vec::new();
    let dump = std::fs::read(std::path::Path::new(SITE).with_file_name("site.sql")).unwrap();
    for (name, filename, bytes) in [
        ("wxr", "site.xml", &site),
        ("uploads", "uploads.zip", &uploads),
        ("users", "site.sql", &dump),
    ] {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let res = app
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/migrations")
                .header(header::COOKIE, &s.cookie)
                .header("x-csrf-token", &s.csrf)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()["id"].as_str().unwrap().to_string()
}

async fn staging_count(pool: &sqlx::PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn dry_run_into_staging() {
    let app = setup("migrations_dry_run").await;
    let admin = app.admin().await;
    let id = upload_with_media(&app, &admin).await;
    let mid: uuid::Uuid = id.parse().unwrap();
    let actor_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@example.com'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    let actor = Actor {
        id: actor_id,
        role: Role::Admin,
    };

    // Rename a field first: the dry run follows the saved plan.
    let m = app
        .call(
            Method::GET,
            &format!("/api/v1/migrations/{id}"),
            Some(&admin),
            None,
        )
        .await
        .json();
    assert_eq!(m["has_uploads"], true);
    // E14-10: the accounts are inventoried, and only they are kept, owner-only.
    assert_eq!(m["inventory"]["users"]["total"], 6);
    let kept = std::fs::read_to_string(migration::users_path(&app.state, mid)).unwrap();
    assert!(kept.starts_with("user_login,user_email,user_pass,roles,display_name\n"));
    assert!(!kept.contains("CREATE TABLE") && !kept.contains("wpfx_posts"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(migration::users_path(&app.state, mid))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        // Uploads are owner-only from the first byte.
        let export = std::fs::metadata(migration::export_path(&app.state, mid)).unwrap();
        assert_eq!(export.permissions().mode() & 0o777, 0o600);
    }
    let mut plan = m["plan"].clone();
    rule(&mut plan, "custom_rating")["to"] = json!("rating");
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/migrations/{id}/plan"),
            Some(&admin),
            Some(plan),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    let run =
        migration::prepare_dry_run(&app.state, actor, mid, migration::DryRunOptions::default())
            .await
            .unwrap();
    let report = run.run(&app.state).await.expect("dry run");
    let staging = migration::staging_state(&app.state, mid).await.unwrap();
    let pool = &staging.pool;

    // Every published post and page, and every attachment with a file, is there.
    let wxr =
        cms_wp::parse_wxr(std::io::BufReader::new(std::fs::File::open(SITE).unwrap())).unwrap();
    for (wp_type, want) in [("post", 200), ("page", 50)] {
        let ids: Vec<i64> = wxr
            .items
            .iter()
            .filter(|i| i.post_type == wp_type && i.status == "publish")
            .map(|i| i.post_id as i64)
            .collect();
        assert_eq!(ids.len(), want);
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM import_id_map WHERE wp_type = $1 AND wp_id = ANY($2)",
        )
        .bind(wp_type)
        .bind(&ids)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(n, want as i64, "{wp_type}");
    }
    assert_eq!(
        staging_count(
            pool,
            "SELECT count(*) FROM import_id_map WHERE wp_type = 'attachment'"
        )
        .await,
        9
    );
    assert_eq!(
        report.media_failures.len(),
        1,
        "lost.jpg has no file: {:?}",
        report.media_failures
    );
    assert!(report.media_failures[0].url.ends_with("lost.jpg"));
    // Every row keeps its WordPress guid.
    assert_eq!(staging_count(pool, "SELECT count(*) FROM import_id_map WHERE wp_type IN ('post','page','attachment') AND guid IS NULL").await, 0);

    // Parent and child, terms, featured image, and the renamed meta in ext.
    let history_parent: String = sqlx::query_scalar(
        "SELECT p.slug FROM obj_core_page c JOIN obj_core_page p ON p.id = c.parent_id WHERE c.slug = 'history'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(history_parent, "team");
    let hello: (uuid::Uuid, Option<uuid::Uuid>) = sqlx::query_as(
        "SELECT id, featured_image_id FROM obj_core_article WHERE slug = 'hello-rust'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(hello.1.is_some(), "featured image");
    let hello_obj = cms_core::objects::get(&staging, "core.article", hello.0)
        .await
        .unwrap();
    assert_eq!(hello_obj["categories"].as_array().unwrap().len(), 1);
    let ext: serde_json::Value =
        sqlx::query_scalar("SELECT ext FROM obj_core_article WHERE slug = 'serialized-meta'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(ext["rating"], 5);
    assert!(ext.get("custom_rating").is_none());
    assert_eq!(ext["fixture_stdclass"]["colour"], "red");

    // E14-09, media: originals over -scaled, one row per file, alt and captions.
    let media: Vec<(String, String, Option<i32>, String, String)> =
        sqlx::query_as("SELECT sha256, filename, width, alt, caption FROM media ORDER BY filename")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(media.len(), 9);
    assert!(media.iter().all(|m| !m.1.contains("-scaled")), "{media:?}");
    let by_name = |n: &str| {
        media
            .iter()
            .find(|m| m.1 == n)
            .unwrap_or_else(|| panic!("{n} in {media:?}"))
    };
    assert_eq!(
        by_name("harbour.jpg").2,
        Some(2600),
        "the original, not the 2560 px copy"
    );
    assert_eq!(by_name("skyline.jpg").2, Some(3000));
    assert_eq!(
        (
            by_name("ferris.jpg").3.as_str(),
            by_name("ferris.jpg").4.as_str()
        ),
        ("Ferris the crab", "Caption for ferris.jpg")
    );
    let path_of = |n: &str| format!("/media/{}/{n}", by_name(n).0);
    // Content that linked the -scaled file now shows the original.
    let skyline_post: String = sqlx::query_scalar(
        "SELECT to_jsonb(t)::text FROM obj_core_article t WHERE slug = 'skyline-photo'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(
        skyline_post.contains(&path_of("skyline.jpg")) && !skyline_post.contains("-scaled"),
        "{skyline_post}"
    );
    // A sub-size whose file was deleted still resolves to its original.
    let media_page: String = sqlx::query_scalar(
        "SELECT to_jsonb(t)::text FROM obj_core_page t WHERE slug = 'media-library'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(
        media_page.contains(&path_of("team.jpg")) && !media_page.contains("team-300x200"),
        "{media_page}"
    );
    // Old upload URLs (original, -scaled, sub-sizes) redirect to the stored file.
    for old in [
        "/wp-content/uploads/2019/03/harbour-scaled.jpg",
        "/wp-content/uploads/2019/03/harbour.jpg",
        "/wp-content/uploads/2022/05/team-300x200.jpg",
    ] {
        let loc: Option<String> =
            sqlx::query_scalar("SELECT location FROM routes WHERE path = $1 AND kind = 'redirect'")
                .bind(old)
                .fetch_optional(pool)
                .await
                .unwrap()
                .flatten();
        let want = if old.contains("team") {
            path_of("team.jpg")
        } else {
            path_of("harbour.jpg")
        };
        assert_eq!(loc.as_deref(), Some(want.as_str()), "{old}");
    }

    // Production is untouched, and the run is logged where the admin polls it.
    assert_eq!(
        staging_count(&app.state.pool, "SELECT count(*) FROM obj_core_article").await,
        0
    );
    let m = app
        .call(
            Method::GET,
            &format!("/api/v1/migrations/{id}"),
            Some(&admin),
            None,
        )
        .await
        .json();
    assert_eq!(m["dry_run"]["status"], "done");
    assert_eq!(m["dry_run"]["plan_changed"], false);

    // A re-run is idempotent: nothing new, nothing duplicated.
    let articles = staging_count(pool, "SELECT count(*) FROM obj_core_article").await;
    let pages = staging_count(pool, "SELECT count(*) FROM obj_core_page").await;
    let media = staging_count(pool, "SELECT count(*) FROM media").await;
    let again =
        migration::prepare_dry_run(&app.state, actor, mid, migration::DryRunOptions::default())
            .await
            .unwrap()
            .run(&app.state)
            .await
            .unwrap();
    assert_eq!(
        again.counts.get("created").copied().unwrap_or(0),
        0,
        "{:?}",
        again.counts
    );
    assert_eq!(
        staging_count(pool, "SELECT count(*) FROM obj_core_article").await,
        articles
    );
    assert_eq!(
        staging_count(pool, "SELECT count(*) FROM obj_core_page").await,
        pages
    );
    assert_eq!(
        staging_count(pool, "SELECT count(*) FROM media").await,
        media
    );

    // Over HTTP: starting one returns the run to poll.
    let res = app
        .call(
            Method::POST,
            &format!("/api/v1/migrations/{id}/dry-run"),
            Some(&admin),
            Some(json!({})),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    assert!(res.json()["run_id"].is_string());
}

/// The job row `start_commit` queued, as a worker would claim it.
async fn claimed_commit(app: &TestApp) -> cms_core::jobs::ClaimedJob {
    sqlx::query_as(
        "SELECT id, name, module, payload, attempts + 1 AS attempts, max_attempts, release_id
           FROM jobs WHERE name = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(migration::COMMIT_JOB)
    .fetch_one(&app.state.pool)
    .await
    .unwrap()
}

async fn live_count(app: &TestApp, sql: &str) -> i64 {
    staging_count(&app.state.pool, sql).await
}

/// E14-13: the per-URL report after a dry run, and the commit into the live
/// site as a job that resumes after a crash without duplicating anything.
#[tokio::test]
async fn url_report_and_resumable_commit() {
    let app = setup("migrations_commit").await;
    let admin = app.admin().await;
    let id = upload_with_media(&app, &admin).await;
    let mid: uuid::Uuid = id.parse().unwrap();
    let base = format!("/api/v1/migrations/{id}");
    let get = |path: String| {
        let app = &app;
        let admin = &admin;
        async move { app.call(Method::GET, &path, Some(admin), None).await }
    };

    // No dry run yet: no report, and nothing to commit.
    let res = get(format!("{base}/urls")).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["total"], 0);
    app.step_up(&admin).await;
    let res = app
        .call(Method::POST, &format!("{base}/commit"), Some(&admin), None)
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
    assert_eq!(res.json()["error"]["code"], "dry_run_needed");

    let actor_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@example.com'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    let actor = Actor {
        id: actor_id,
        role: Role::Admin,
    };
    let run =
        migration::prepare_dry_run(&app.state, actor, mid, migration::DryRunOptions::default())
            .await
            .unwrap();
    let dry_run_id = run.run_id;
    run.run(&app.state).await.expect("dry run");

    // Every old URL answers on staging, except what was left out on purpose.
    let m = get(base.clone()).await.json();
    assert_eq!(m["urls_staging"]["run_id"], json!(dry_run_id));
    let s = &m["urls_staging"]["summary"];
    assert!(s["total"].as_u64().unwrap() > 1000, "{s}");
    assert_eq!(s["missing"], 0, "{s}");
    assert!(s["redirect"].as_u64().unwrap() > 100, "{s}");
    let excluded = get(format!("{base}/urls?outcome=excluded&limit=500"))
        .await
        .json();
    let notes: Vec<(String, String)> = excluded["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["url"].as_str().unwrap().to_string(),
                i["note"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert!(
        notes
            .iter()
            .any(|(u, n)| u.contains("password-protected") && n.contains("draft")),
        "{notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|(u, n)| u.ends_with("lost.jpg") && n.contains("couldn't be imported")),
        "{notes:?}"
    );
    // Filters: by kind and text; pages.
    let terms = get(format!("{base}/urls?kind=term&q=rust")).await.json();
    assert!(terms["total"].as_u64().unwrap() >= 1);
    assert!(
        terms["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["kind"] == "term")
    );
    let page = get(format!("{base}/urls?limit=10&offset=10")).await.json();
    assert_eq!(page["items"].as_array().unwrap().len(), 10);
    assert_eq!(
        get(format!("{base}/urls?report=nope")).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // The commit needs a fresh step-up.
    let fresh = app.login("admin@example.com").await;
    let res = app
        .call(Method::POST, &format!("{base}/commit"), Some(&fresh), None)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.json()["error"]["code"], "step_up_required");
    let res = app
        .call(Method::POST, &format!("{base}/commit"), Some(&admin), None)
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    let commit_run: uuid::Uuid = res.json()["run_id"].as_str().unwrap().parse().unwrap();
    // One at a time.
    let res = app
        .call(Method::POST, &format!("{base}/commit"), Some(&admin), None)
        .await;
    assert_eq!(res.json()["error"]["code"], "commit_running");
    assert_eq!(
        live_count(&app, "SELECT count(*) FROM obj_core_article").await,
        0,
        "nothing until the job runs"
    );

    // The worker dies part-way through: a process of its own (its own pool),
    // whose connections go with it.
    let job = claimed_commit(&app).await;
    let doomed_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect_with((*app.state.pool.connect_options()).clone())
        .await
        .unwrap();
    let doomed = cms_core::AppState::new(
        app.state.config.clone(),
        doomed_pool.clone(),
        (*app.state.active().types).clone(),
    );
    let first = {
        let job = job.clone();
        tokio::spawn(async move { migration::run_commit_job(&doomed, &job).await })
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let done: i64 = sqlx::query_scalar(
            "SELECT coalesce((progress->>'done')::bigint, 0) FROM import_runs WHERE id = $1",
        )
        .bind(commit_run)
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
        if done >= 60 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the commit didn't get going"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    first.abort();
    let _ = first.await;
    doomed_pool.close().await;
    let partial = live_count(&app, "SELECT count(*) FROM import_id_map").await;
    assert!(partial > 0, "some of it landed");

    // The job runs again (the lease ran out) and finishes: nothing doubled.
    migration::run_commit_job(&app.state, &job)
        .await
        .expect("resumed commit");
    let m = get(base.clone()).await.json();
    assert_eq!(m["commit"]["status"], "done", "{}", m["commit"]);
    let counts = &m["commit"]["report"]["counts"];
    assert!(
        counts["unchanged"].as_u64().unwrap_or(0) > 0,
        "what the first attempt imported is kept: {counts}"
    );
    for (sql, want) in [
        (
            "SELECT count(*) FROM obj_core_article WHERE status = 'published'",
            199,
        ),
        (
            "SELECT count(*) FROM obj_core_page WHERE status = 'published'",
            50,
        ),
        ("SELECT count(*) FROM media", 9),
    ] {
        assert_eq!(live_count(&app, sql).await, want, "{sql}");
    }
    let dupes = live_count(
        &app,
        "SELECT count(*) FROM (SELECT slug FROM obj_core_article GROUP BY slug HAVING count(*) > 1) d",
    )
    .await;
    assert_eq!(dupes, 0);
    // No object without its map row: an abort between the two would leave
    // one, and the resumed run would import that item again under a new slug.
    let unmapped = live_count(
        &app,
        "SELECT count(*) FROM obj_core_article a
          WHERE NOT EXISTS (SELECT 1 FROM import_id_map m WHERE m.target_id = a.id)",
    )
    .await;
    assert_eq!(unmapped, 0, "every imported article is mapped");
    // The accounts were created, so their hashes aren't kept any longer.
    assert!(!migration::users_path(&app.state, mid).exists());
    assert!(
        live_count(
            &app,
            "SELECT count(*) FROM users WHERE email = 'eddie@example.test'"
        )
        .await
            == 1
    );
    // The live site answers every old URL too.
    assert_eq!(m["urls_live"]["run_id"], json!(commit_run));
    assert_eq!(
        m["urls_live"]["summary"]["missing"], 0,
        "{}",
        m["urls_live"]
    );
    let live = get(format!("{base}/urls?report=live&outcome=missing"))
        .await
        .json();
    assert_eq!(live["total"], 0, "{}", live["items"]);
    // Delivered twice: the second run sees it's done.
    migration::run_commit_job(&app.state, &job).await.unwrap();
    // Audited.
    assert_eq!(
        live_count(
            &app,
            "SELECT count(*) FROM audit_log WHERE action = 'migration.commit'"
        )
        .await,
        1
    );

    // ----- E14-14: a delta import of a newer export -----------------------
    let xml = std::fs::read_to_string(SITE).unwrap();
    let block = |xml: &str, slug: &str| -> (usize, usize) {
        let at = xml
            .find(&format!("<wp:post_name><![CDATA[{slug}]]></wp:post_name>"))
            .unwrap();
        let start = xml[..at].rfind("<item>").unwrap();
        let end = at + xml[at..].find("</item>").unwrap() + "</item>".len();
        (start, end)
    };
    // Edited in WordPress after the import…
    let mut newer = xml.replace(
        "<p>This is our <em>first</em> post about Rust.</p>",
        "<p>This is our <em>first</em> post about Rust, updated in WordPress.</p>",
    );
    // …two pages deleted there (one of them edited here meanwhile)…
    for slug in ["wagga-wagga", "tamworth"] {
        let (a, b) = block(&newer, slug);
        newer.replace_range(a..b, "");
    }
    // …and one written there.
    let (a, b) = block(&xml, "bathurst");
    let added = xml[a..b].replace("bathurst", "bathurst-again").replace(
        "<title><![CDATA[Bathurst]]></title>",
        "<title><![CDATA[Bathurst Again]]></title>",
    );
    let added = regex::Regex::new(r"<wp:post_id>\d+</wp:post_id>")
        .unwrap()
        .replace(&added, "<wp:post_id>9001</wp:post_id>")
        .into_owned();
    let close = newer.rfind("</channel>").unwrap();
    newer.insert_str(close, &added);

    let tamworth: (uuid::Uuid, i64) =
        sqlx::query_as("SELECT id, version::bigint FROM obj_core_page WHERE slug = 'tamworth'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/objects/core.page/{}", tamworth.0),
            Some(&admin),
            Some(json!({ "version": tamworth.1, "title": "Tamworth (edited here)" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    let send = |bytes: Vec<u8>, session: &Session| {
        let boundary = "wordrust-delta-boundary";
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"wxr\"; filename=\"newer.xml\"\r\nContent-Type: application/xml\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(&bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        app.send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("{base}/delta"))
                .header(header::COOKIE, &session.cookie)
                .header("x-csrf-token", &session.csrf)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
    };
    // Needs step-up; another site's export is refused and changes nothing.
    assert_eq!(
        send(newer.clone().into_bytes(), &fresh).await.status,
        StatusCode::FORBIDDEN
    );
    let other = newer.replace(
        "<wp:base_site_url>https://fixture.example.test</wp:base_site_url>",
        "<wp:base_site_url>https://elsewhere.example</wp:base_site_url>",
    );
    let res = send(other.into_bytes(), &admin).await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );
    assert!(res.text().contains("elsewhere.example"));
    let res = send(newer.into_bytes(), &admin).await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    let delta_run = res.json()["run_id"].as_str().unwrap().to_string();
    migration::run_commit_job(&app.state, &claimed_commit(&app).await)
        .await
        .expect("delta import");
    let m = get(base.clone()).await.json();
    assert_eq!(m["commit"]["id"], json!(delta_run));
    assert_eq!(m["commit"]["status"], "done");
    let report = &m["commit"]["report"];
    let counts = &report["counts"];
    assert_eq!(counts["removed"], 1, "{counts}");
    assert_eq!(counts["removed_kept_edited"], 1, "{counts}");
    assert_eq!(counts["created"], 1, "{counts}");
    assert!(counts["unchanged"].as_u64().unwrap() > 100, "{counts}");
    assert_eq!(report["removed"].as_array().unwrap().len(), 2);

    let body: String =
        sqlx::query_scalar("SELECT body::text FROM obj_core_article WHERE slug = 'hello-rust'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert!(
        body.contains("updated in WordPress"),
        "the edited post is updated"
    );
    let status = |slug: &'static str| {
        let pool = app.state.pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT status FROM obj_core_page WHERE slug = $1")
                .bind(slug)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(status("wagga-wagga").await, "trash");
    assert_eq!(
        status("tamworth").await,
        "published",
        "edited here, so kept"
    );
    assert_eq!(status("bathurst-again").await, "published");
    // Nothing else moved, and the live URL report follows the newer export.
    assert_eq!(
        live_count(
            &app,
            "SELECT count(*) FROM obj_core_article WHERE status = 'published'"
        )
        .await,
        199
    );
    assert_eq!(
        live_count(
            &app,
            "SELECT count(*) FROM obj_core_page WHERE status = 'published'"
        )
        .await,
        50,
        "one page trashed, one added"
    );
    assert_eq!(m["urls_live"]["run_id"], json!(delta_run));
    assert_eq!(
        m["urls_live"]["summary"]["missing"], 0,
        "{}",
        m["urls_live"]
    );
}

/// E14-15: from the web, the REST source reads only public sites, and needs
/// the credentials; editors can't use it.
#[tokio::test]
async fn rest_source_refusals() {
    let app = setup("migrations_rest").await;
    let admin = app.admin().await;
    app.user("ed@example.com", Role::Editor).await;
    let editor = app.login("ed@example.com").await;
    let post = |s: &Session, body: Value| {
        let app = &app;
        let s = s.clone();
        async move {
            app.call(
                Method::POST,
                "/api/v1/migrations/rest",
                Some(&s),
                Some(body),
            )
            .await
        }
    };
    let good = json!({ "url": "http://127.0.0.1:9", "user": "admin", "app_password": "abcd efgh" });
    assert_eq!(
        post(&editor, good.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    let res = post(
        &admin,
        json!({ "url": "https://example.com", "user": "admin", "app_password": " " }),
    )
    .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.json()["error"]["fields"]["app_password"].is_string());
    let res = post(&admin, good).await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );
    let msg = res.json()["error"]["fields"]["url"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(msg.contains("private address"), "{msg}");
    let res = post(
        &admin,
        json!({ "url": "ftp://example.com", "user": "a", "app_password": "b" }),
    )
    .await;
    assert!(
        res.json()["error"]["fields"]["url"]
            .as_str()
            .unwrap()
            .contains("https://")
    );
    // Nothing was kept.
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM migrations")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}
