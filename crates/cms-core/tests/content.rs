//! M1 content features against Postgres: scheduling (E04-05), revisions and
//! autosave (E03-11), preview links (E04-06), trash purge and sticky (E04-07),
//! terms (E03-12), menus (E04-09), redirect rules (E04-10), sitemap and feeds
//! (E04-11).
mod common;

use axum::http::{Method, StatusCode, header};
use chrono::{Duration, Utc};
use cms_core::auth::Role;
use cms_core::jobs::worker::{Worker, WorkerConfig};
use cms_core::jobs::{self, NewJob, PUBLISH_SCHEDULED, PURGE_TRASH};
use cms_core::objects::{self, PublicListQuery};
use common::{Session, TestApp, setup};
use serde_json::{Value, json};
use uuid::Uuid;

async fn create(app: &TestApp, s: &Session, type_id: &str, body: Value) -> Value {
    let res = app
        .call(
            Method::POST,
            &format!("/api/v1/objects/{type_id}"),
            Some(s),
            Some(body),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()
}

fn item_path(item: &Value) -> String {
    format!(
        "/api/v1/objects/{}/{}",
        item["type"].as_str().unwrap(),
        item["id"].as_str().unwrap()
    )
}

async fn patch(app: &TestApp, s: &Session, item: &Value, body: Value) -> common::Res {
    app.call(Method::PATCH, &item_path(item), Some(s), Some(body))
        .await
}

async fn published_events(app: &TestApp, id: &Value) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM event_outbox WHERE name = 'content.core.article.published@1' AND payload->>'id' = $1",
    )
    .bind(id.as_str().unwrap())
    .fetch_one(&app.state.pool)
    .await
    .unwrap()
}

fn id_of(item: &Value) -> Uuid {
    item["id"].as_str().unwrap().parse().unwrap()
}

fn worker(app: &TestApp) -> Worker {
    Worker::new(
        app.state.clone(),
        WorkerConfig {
            retry_base: std::time::Duration::from_millis(10),
            ..WorkerConfig::default()
        },
    )
}

// ── E04-05 scheduling ────────────────────────────────────────────────────

#[tokio::test]
async fn scheduled_items_publish_once_when_their_time_comes() {
    let app = setup("content_schedule").await;
    let s = app.admin().await;
    let at = Utc::now() + Duration::hours(1);
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Later", "status": "scheduled", "published_at": at}),
    )
    .await;
    assert_eq!(post["status"], "scheduled");
    assert_eq!(published_events(&app, &post["id"]).await, 0);
    assert_eq!(
        app.get(post["path"].as_str().unwrap()).await.status,
        StatusCode::NOT_FOUND
    );

    // Not yet due: nothing happens.
    assert_eq!(
        objects::publish_due(&app.state, Utc::now()).await.unwrap(),
        0
    );

    // The clock moves past the publish time: published, with one event.
    let later = at + Duration::seconds(1);
    assert_eq!(objects::publish_due(&app.state, later).await.unwrap(), 1);
    let now = objects::get(&app.state, "core.article", id_of(&post))
        .await
        .unwrap();
    assert_eq!(now["status"], "published");
    assert_eq!(now["version"], post["version"].as_i64().unwrap() + 1);
    assert_eq!(published_events(&app, &post["id"]).await, 1);
    let audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'object.publish_scheduled'",
    )
    .fetch_one(&app.state.pool)
    .await
    .unwrap();
    assert_eq!(audit, 1);

    // A retry (or a second worker) is a no-op: still exactly one event.
    assert_eq!(objects::publish_due(&app.state, later).await.unwrap(), 0);
    assert_eq!(published_events(&app, &post["id"]).await, 1);
}

#[tokio::test]
async fn the_publish_job_runs_on_the_queue_and_retries_are_idempotent() {
    let app = setup("content_schedule_job").await;
    let s = app.admin().await;
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Soon", "status": "scheduled", "published_at": Utc::now() + Duration::hours(1)}),
    )
    .await;
    // Its time comes (moved into the past directly, as the job reads the real clock).
    sqlx::query(
        "UPDATE obj_core_article SET published_at = now() - interval '1 second' WHERE id = $1",
    )
    .bind(id_of(&post))
    .execute(&app.state.pool)
    .await
    .unwrap();
    // Visible as soon as it's due, even before the job flips it.
    assert_eq!(
        app.get(post["path"].as_str().unwrap()).await.status,
        StatusCode::OK
    );

    for _ in 0..2 {
        jobs::enqueue(&app.state.pool, NewJob::new(PUBLISH_SCHEDULED, Vec::new()))
            .await
            .unwrap();
        worker(&app).tick().await.unwrap();
    }
    let done = jobs::list(&app.state.pool, Some(PUBLISH_SCHEDULED), 10)
        .await
        .unwrap();
    assert!(
        done.iter().filter(|j| j.status == "done").count() >= 2,
        "{done:?}"
    );
    let now = objects::get(&app.state, "core.article", id_of(&post))
        .await
        .unwrap();
    assert_eq!(now["status"], "published");
    assert_eq!(published_events(&app, &post["id"]).await, 1);
}

#[tokio::test]
async fn scheduling_in_the_past_publishes_now_and_edits_dont_republish() {
    let app = setup("content_schedule_past").await;
    let s = app.admin().await;
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Back-dated", "status": "scheduled", "published_at": "2020-01-01T00:00:00Z"}),
    )
    .await;
    assert_eq!(post["status"], "published");
    assert_eq!(published_events(&app, &post["id"]).await, 1);
    let res = patch(
        &app,
        &s,
        &post,
        json!({"version": post["version"], "title": "Edited"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(
        objects::publish_due(&app.state, Utc::now()).await.unwrap(),
        0
    );
    assert_eq!(published_events(&app, &post["id"]).await, 1);

    // A due item edited before the scheduler ran is published by that save, once.
    let due = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Due", "status": "scheduled", "published_at": Utc::now() + Duration::hours(1)}),
    )
    .await;
    sqlx::query(
        "UPDATE obj_core_article SET published_at = now() - interval '1 minute' WHERE id = $1",
    )
    .bind(id_of(&due))
    .execute(&app.state.pool)
    .await
    .unwrap();
    let res = patch(
        &app,
        &s,
        &due,
        json!({"version": due["version"], "title": "Due!"}),
    )
    .await;
    assert_eq!(res.json()["status"], "published");
    assert_eq!(
        objects::publish_due(&app.state, Utc::now()).await.unwrap(),
        0
    );
    assert_eq!(published_events(&app, &due["id"]).await, 1);
}

// ── E03-11 revisions and autosave ────────────────────────────────────────

#[tokio::test]
async fn revisions_list_restore_and_autosave() {
    let app = setup("content_revisions").await;
    let s = app.admin().await;
    let mut post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "One", "status": "published"}),
    )
    .await;
    for title in ["Two", "Three"] {
        let res = patch(
            &app,
            &s,
            &post,
            json!({"version": post["version"], "title": title}),
        )
        .await;
        post = res.json();
    }
    let revs = app
        .call(
            Method::GET,
            &format!("{}/revisions", item_path(&post)),
            Some(&s),
            None,
        )
        .await
        .json();
    let items = revs["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "N saves give N revisions");
    assert_eq!(items[0]["rev"], 3);
    assert_eq!(items[0]["title"], "Three");
    assert_eq!(items[2]["title"], "One");
    assert!(items[2]["author_name"].is_string());

    let one = app
        .call(
            Method::GET,
            &format!("{}/revisions/1", item_path(&post)),
            Some(&s),
            None,
        )
        .await
        .json();
    assert_eq!(one["title"], "One");

    // A stale version is refused.
    let stale = app
        .call(
            Method::POST,
            &format!("{}/revisions/1/restore", item_path(&post)),
            Some(&s),
            Some(json!({"version": 1})),
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);

    let restored = app
        .call(
            Method::POST,
            &format!("{}/revisions/1/restore", item_path(&post)),
            Some(&s),
            Some(json!({"version": post["version"]})),
        )
        .await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.text());
    let restored = restored.json();
    assert_eq!(restored["title"], "One");
    assert_eq!(
        restored["status"], "published",
        "restoring keeps the status"
    );
    let revs = app
        .call(
            Method::GET,
            &format!("{}/revisions", item_path(&post)),
            Some(&s),
            None,
        )
        .await
        .json();
    let items = revs["items"].as_array().unwrap();
    assert_eq!(items.len(), 4, "restore adds a revision");
    assert_eq!(items[0]["restored_from"], 1);
    assert_eq!(items[1]["title"], "Three", "history is not rewritten");

    // Autosave: stored per user, never touches the item, cleared by a save.
    let auto = app
        .call(
            Method::PUT,
            &format!("{}/autosave", item_path(&post)),
            Some(&s),
            Some(json!({"version": restored["version"], "data": {"title": "Draft in progress", "bogus": 1}})),
        )
        .await;
    assert_eq!(auto.status, StatusCode::OK, "{}", auto.text());
    assert!(auto.json()["data"].get("bogus").is_none());
    let row = objects::get(&app.state, "core.article", id_of(&post))
        .await
        .unwrap();
    assert_eq!(row["title"], "One");
    assert_eq!(row["version"], restored["version"]);
    let public = app.get(row["path"].as_str().unwrap()).await;
    assert!(!public.text().contains("Draft in progress"));
    let got = app
        .call(
            Method::GET,
            &format!("{}/autosave", item_path(&post)),
            Some(&s),
            None,
        )
        .await;
    assert_eq!(got.json()["data"]["title"], "Draft in progress");

    let other = {
        app.user("ed@example.com", Role::Editor).await;
        app.login("ed@example.com").await
    };
    let theirs = app
        .call(
            Method::GET,
            &format!("{}/autosave", item_path(&post)),
            Some(&other),
            None,
        )
        .await;
    assert_eq!(
        theirs.status,
        StatusCode::NO_CONTENT,
        "autosaves are per user"
    );

    let res = patch(
        &app,
        &s,
        &row,
        json!({"version": row["version"], "title": "Saved"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    let gone = app
        .call(
            Method::GET,
            &format!("{}/autosave", item_path(&post)),
            Some(&s),
            None,
        )
        .await;
    assert_eq!(
        gone.status,
        StatusCode::NO_CONTENT,
        "a save clears the autosave"
    );
}

#[tokio::test]
async fn authors_cant_restore_or_autosave_others_posts() {
    let app = setup("content_revisions_perm").await;
    let admin = app.admin().await;
    let post = create(&app, &admin, "core.article", json!({"title": "Admin's"})).await;
    app.user("au@example.com", Role::Author).await;
    let author = app.login("au@example.com").await;
    let res = app
        .call(
            Method::POST,
            &format!("{}/revisions/1/restore", item_path(&post)),
            Some(&author),
            Some(json!({"version": post["version"]})),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = app
        .call(
            Method::PUT,
            &format!("{}/autosave", item_path(&post)),
            Some(&author),
            Some(json!({"version": post["version"], "data": {"title": "x"}})),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = app
        .call(
            Method::POST,
            &format!("{}/preview", item_path(&post)),
            Some(&author),
            Some(json!({})),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

// ── E04-06 preview links ─────────────────────────────────────────────────

#[tokio::test]
async fn preview_links_show_drafts_and_revisions_and_are_never_cached() {
    let app = setup("content_preview").await;
    let s = app.admin().await;
    let post = create(&app, &s, "core.article", json!({"title": "Secret draft"})).await;
    assert_eq!(
        app.get(post["path"].as_str().unwrap()).await.status,
        StatusCode::NOT_FOUND
    );

    let link = app
        .call(
            Method::POST,
            &format!("{}/preview", item_path(&post)),
            Some(&s),
            Some(json!({})),
        )
        .await;
    assert_eq!(link.status, StatusCode::OK, "{}", link.text());
    let link = link.json();
    let path = link["path"].as_str().unwrap().to_string();
    assert!(
        link["url"]
            .as_str()
            .unwrap()
            .starts_with("http://test.local/_preview/")
    );
    let expires: chrono::DateTime<Utc> = link["expires_at"].as_str().unwrap().parse().unwrap();
    assert!(
        expires > Utc::now() + Duration::hours(23) && expires < Utc::now() + Duration::hours(25)
    );

    // No session needed: the signed link is the credential.
    let res = app.get(&path).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.text().contains("Secret draft"));
    assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(res.headers["x-robots-tag"], "noindex, nofollow");
    assert_eq!(res.headers[header::REFERRER_POLICY], "no-referrer");

    // A changed expiry or signature, or another item: 404, still uncached.
    let forged = path.replace("exp=", "exp=9");
    let res = app.get(&forged).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    let other = create(&app, &s, "core.article", json!({"title": "Other"})).await;
    let res = app
        .get(&path.replace(post["id"].as_str().unwrap(), other["id"].as_str().unwrap()))
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    // An expired link (signed for a time already past) is a 404.
    let key = std::fs::read(
        app.state
            .config
            .data_root()
            .secrets()
            .join("content-preview.key"),
    )
    .unwrap();
    let past = Utc::now().timestamp() - 10;
    let sig = {
        use hmac::{Hmac, KeyInit, Mac};
        let mut m = Hmac::<sha2::Sha256>::new_from_slice(&key).unwrap();
        m.update(b"content-preview\0core.article\0");
        m.update(id_of(&post).as_bytes());
        m.update(format!("\00\0{past}").as_bytes());
        hex::encode(m.finalize().into_bytes())
    };
    let expired = format!(
        "/_preview/core.article/{}?exp={past}&sig={sig}",
        post["id"].as_str().unwrap()
    );
    assert_eq!(app.get(&expired).await.status, StatusCode::NOT_FOUND);

    // A revision preview renders that revision's data.
    let res = patch(
        &app,
        &s,
        &post,
        json!({"version": post["version"], "title": "Renamed draft"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    let link = app
        .call(
            Method::POST,
            &format!("{}/preview", item_path(&post)),
            Some(&s),
            Some(json!({"rev": 1})),
        )
        .await
        .json();
    let html = app.get(link["path"].as_str().unwrap()).await.text();
    assert!(
        html.contains("Secret draft") && !html.contains("Renamed draft"),
        "{html}"
    );
    let missing = app
        .call(
            Method::POST,
            &format!("{}/preview", item_path(&post)),
            Some(&s),
            Some(json!({"rev": 99})),
        )
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

// ── E04-07 trash, restore, purge and sticky ──────────────────────────────

#[tokio::test]
async fn trash_restore_and_purge_after_retention() {
    let app = setup("content_trash").await;
    let s = app.admin().await;
    let post = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Bin me", "status": "published"}),
    )
    .await;
    let keep = create(
        &app,
        &s,
        "core.article",
        json!({"title": "Recently binned", "status": "published"}),
    )
    .await;
    let path = post["path"].as_str().unwrap().to_string();
    for item in [&post, &keep] {
        let res = app
            .call(Method::DELETE, &item_path(item), Some(&s), None)
            .await;
        assert_eq!(res.status, StatusCode::NO_CONTENT);
    }
    assert_eq!(
        app.get(&path).await.status,
        StatusCode::NOT_FOUND,
        "trashed items leave the site"
    );
    let latest = objects::list_public_brief(
        &app.state,
        "core.article",
        &PublicListQuery {
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(latest.is_empty());

    // Restore brings the route back.
    let trashed = objects::get(&app.state, "core.article", id_of(&post))
        .await
        .unwrap();
    let res = patch(
        &app,
        &s,
        &trashed,
        json!({"version": trashed["version"], "status": "published"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(app.get(&path).await.status, StatusCode::OK);
    let restored = res.json();
    app.call(Method::DELETE, &item_path(&restored), Some(&s), None)
        .await;

    // Past retention: purged with its route, terms and revisions; newer trash stays.
    sqlx::query(
        "UPDATE obj_core_article SET updated_at = now() - interval '31 days' WHERE id = $1",
    )
    .bind(id_of(&post))
    .execute(&app.state.pool)
    .await
    .unwrap();
    jobs::enqueue(&app.state.pool, NewJob::new(PURGE_TRASH, Vec::new()))
        .await
        .unwrap();
    worker(&app).tick().await.unwrap();
    let res = app
        .call(Method::GET, &item_path(&post), Some(&s), None)
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    for table in [
        "routes WHERE target_id = $1",
        "revisions WHERE object_id = $1",
    ] {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .bind(id_of(&post))
                .fetch_one(&app.state.pool)
                .await
                .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    let res = app
        .call(Method::GET, &item_path(&keep), Some(&s), None)
        .await;
    assert_eq!(res.status, StatusCode::OK);

    // Retention 0 turns purging off.
    cms_core::settings::set(&app.state.pool, "content.trash_days", &json!(0))
        .await
        .unwrap();
    sqlx::query("UPDATE obj_core_article SET updated_at = now() - interval '400 days'")
        .execute(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(
        objects::purge_trash(&app.state, Utc::now()).await.unwrap(),
        0
    );
    cms_core::settings::set(&app.state.pool, "content.trash_days", &json!(30))
        .await
        .unwrap();
    assert_eq!(
        objects::purge_trash(&app.state, Utc::now()).await.unwrap(),
        1
    );
}

#[tokio::test]
async fn sticky_posts_sort_first() {
    let app = setup("content_sticky").await;
    let s = app.admin().await;
    create(&app, &s, "core.article", json!({"title": "Old sticky", "status": "published", "published_at": "2020-01-01T00:00:00Z", "sticky": true})).await;
    create(
        &app,
        &s,
        "core.article",
        json!({"title": "New", "status": "published"}),
    )
    .await;
    let titles = |items: Vec<Value>| {
        items
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let plain = objects::list_public_brief(
        &app.state,
        "core.article",
        &PublicListQuery {
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(titles(plain), ["New", "Old sticky"]);
    let sticky = objects::list_public_brief(
        &app.state,
        "core.article",
        &PublicListQuery {
            limit: 10,
            sticky_first: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(titles(sticky), ["Old sticky", "New"]);
}

// ── E03-12 terms ─────────────────────────────────────────────────────────

async fn term(app: &TestApp, s: &Session, taxonomy: &str, body: Value) -> Value {
    let res = app
        .call(
            Method::POST,
            &format!("/api/v1/terms/{taxonomy}"),
            Some(s),
            Some(body),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()
}

#[tokio::test]
async fn terms_update_delete_reject_cycles_and_include_children() {
    let app = setup("content_terms").await;
    let s = app.admin().await;
    let travel = term(&app, &s, "core.category", json!({"name": "Travel"})).await;
    let europe = term(
        &app,
        &s,
        "core.category",
        json!({"name": "Europe", "parent_id": travel["id"]}),
    )
    .await;
    let paris = term(
        &app,
        &s,
        "core.category",
        json!({"name": "Paris", "parent_id": europe["id"]}),
    )
    .await;
    create(
        &app,
        &s,
        "core.article",
        json!({"title": "Croissants", "status": "published", "categories": [paris["id"]]}),
    )
    .await;
    create(
        &app,
        &s,
        "core.article",
        json!({"title": "Elsewhere", "status": "published"}),
    )
    .await;

    // "Posts in Travel, including children."
    let travel_id: Uuid = travel["id"].as_str().unwrap().parse().unwrap();
    let q = |children| PublicListQuery {
        term: Some(travel_id),
        term_children: children,
        limit: 10,
        ..Default::default()
    };
    let with = objects::list_public_brief(&app.state, "core.article", &q(true))
        .await
        .unwrap();
    assert_eq!(with.len(), 1);
    assert_eq!(with[0]["title"], "Croissants");
    assert!(
        objects::list_public_brief(&app.state, "core.article", &q(false))
            .await
            .unwrap()
            .is_empty()
    );

    // Cycles are rejected: Travel under its grandchild, or under itself.
    let url = |t: &Value| format!("/api/v1/terms/core.category/{}", t["id"].as_str().unwrap());
    for parent in [&paris, &travel] {
        let res = app
            .call(
                Method::PATCH,
                &url(&travel),
                Some(&s),
                Some(json!({"parent_id": parent["id"]})),
            )
            .await;
        assert_eq!(
            res.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            res.text()
        );
        assert!(res.json()["error"]["fields"]["parent_id"].is_string());
    }
    // Tags are flat.
    let tag = term(&app, &s, "core.tag", json!({"name": "food"})).await;
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/terms/core.tag/{}", tag["id"].as_str().unwrap()),
            Some(&s),
            Some(json!({"parent_id": tag["id"]})),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    // Rename with a new slug: the old archive 301s to the new one.
    let res = app
        .call(
            Method::PATCH,
            &url(&travel),
            Some(&s),
            Some(json!({"name": "Journeys", "slug": "journeys"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["path"], "/category/journeys");
    let old = app.get("/category/travel").await;
    assert_eq!(old.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(old.location(), "/category/journeys");
    assert_eq!(app.get("/category/journeys").await.status, StatusCode::OK);
    // A taken slug is a conflict.
    let res = app
        .call(
            Method::PATCH,
            &url(&europe),
            Some(&s),
            Some(json!({"slug": "paris"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);

    // Counts in the list.
    let list = app
        .call(Method::GET, "/api/v1/terms/core.category", Some(&s), None)
        .await
        .json();
    let paris_row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["slug"] == "paris")
        .unwrap();
    assert_eq!(paris_row["count"], 1);

    // Deleting Europe moves Paris up to Journeys; the post keeps existing.
    let res = app
        .call(Method::DELETE, &url(&europe), Some(&s), None)
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let list = app
        .call(Method::GET, "/api/v1/terms/core.category", Some(&s), None)
        .await
        .json();
    let paris_row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["slug"] == "paris")
        .unwrap();
    assert_eq!(paris_row["parent_id"], travel["id"]);

    // Authors can't change terms.
    app.user("au@example.com", Role::Author).await;
    let author = app.login("au@example.com").await;
    let res = app
        .call(Method::DELETE, &url(&paris), Some(&author), None)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

// ── E04-09 menus ─────────────────────────────────────────────────────────

#[tokio::test]
async fn menus_validate_assign_and_drop_gone_targets() {
    let app = setup("content_menus").await;
    let s = app.admin().await;
    let about = create(
        &app,
        &s,
        "core.page",
        json!({"title": "About", "status": "published"}),
    )
    .await;
    let team = create(
        &app,
        &s,
        "core.page",
        json!({"title": "Team", "status": "published"}),
    )
    .await;
    let draft = create(&app, &s, "core.page", json!({"title": "Hidden"})).await;
    let news = term(&app, &s, "core.category", json!({"name": "News"})).await;

    let bad = app
        .call(Method::POST, "/api/v1/menus", Some(&s), Some(json!({"name": "Main", "items": [{"kind": "url", "label": "X", "url": "javascript:alert(1)"}]})))
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
    let deep = json!([{"kind": "url", "label": "1", "url": "/a", "children": [{"kind": "url", "label": "2", "url": "/b", "children": [{"kind": "url", "label": "3", "url": "/c", "children": [{"kind": "url", "label": "4", "url": "/d"}]}]}]}]);
    let bad = app
        .call(
            Method::POST,
            "/api/v1/menus",
            Some(&s),
            Some(json!({"name": "Deep", "items": deep})),
        )
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);

    let items = json!([
        {"kind": "object", "type": "core.page", "target": about["id"], "children": [
            {"kind": "object", "type": "core.page", "target": team["id"], "label": "Our team"}
        ]},
        {"kind": "object", "type": "core.page", "target": draft["id"]},
        {"kind": "term", "taxonomy": "core.category", "target": news["id"]},
        {"kind": "url", "label": "Docs", "url": "https://example.org/docs"}
    ]);
    let menu = app
        .call(
            Method::POST,
            "/api/v1/menus",
            Some(&s),
            Some(json!({"name": "Main", "items": items})),
        )
        .await;
    assert_eq!(menu.status, StatusCode::CREATED, "{}", menu.text());
    let menu = menu.json();

    let locations = app
        .call(Method::GET, "/api/v1/menu-locations", Some(&s), None)
        .await
        .json();
    assert_eq!(locations["items"][0]["location"], "primary");
    assert!(locations["items"][0]["menu_id"].is_null());
    let res = app
        .call(
            Method::PUT,
            "/api/v1/menu-locations/primary",
            Some(&s),
            Some(json!({"menu_id": menu["id"]})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let res = app
        .call(
            Method::PUT,
            "/api/v1/menu-locations/sidebar",
            Some(&s),
            Some(json!({"menu_id": menu["id"]})),
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "unknown location");

    let nav = cms_core::menus::resolve_location(&app.state, "primary")
        .await
        .unwrap()
        .unwrap();
    let flat: Vec<(String, String)> = nav
        .iter()
        .map(|n| (n.title.clone(), n.path.clone()))
        .collect();
    assert_eq!(
        flat,
        [
            ("About".to_string(), "/about".to_string()),
            ("News".to_string(), "/category/news".to_string()),
            ("Docs".to_string(), "https://example.org/docs".to_string()),
        ],
        "the draft page is left out"
    );
    assert_eq!(nav[0].children[0].title, "Our team");

    // Trashing a referenced page drops it; its child moves up.
    app.call(Method::DELETE, &item_path(&about), Some(&s), None)
        .await;
    let nav = cms_core::menus::resolve_location(&app.state, "primary")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(nav[0].title, "Our team");

    // Optimistic lock on menu edits; authors can't edit.
    let stale = app
        .call(
            Method::PATCH,
            &format!("/api/v1/menus/{}", menu["id"].as_str().unwrap()),
            Some(&s),
            Some(json!({"version": 0, "name": "X"})),
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    app.user("au@example.com", Role::Author).await;
    let author = app.login("au@example.com").await;
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/menus/{}", menu["id"].as_str().unwrap()),
            Some(&author),
            Some(json!({"version": 1, "name": "X"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // Deleting the menu clears the location.
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/menus/{}", menu["id"].as_str().unwrap()),
            Some(&s),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert!(
        cms_core::menus::resolve_location(&app.state, "primary")
            .await
            .unwrap()
            .is_none()
    );
}

// ── E04-10 redirect rules ────────────────────────────────────────────────

async fn rule(app: &TestApp, s: &Session, body: Value) -> common::Res {
    app.call(Method::POST, "/api/v1/redirects", Some(s), Some(body))
        .await
}

#[tokio::test]
async fn redirect_rules_match_and_loops_are_rejected() {
    let app = setup("content_redirects").await;
    let s = app.admin().await;
    let page = create(
        &app,
        &s,
        "core.page",
        json!({"title": "Contact", "status": "published"}),
    )
    .await;

    let res = rule(
        &app,
        &s,
        json!({"source": "/old-contact", "target": "/contact"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let res = rule(
        &app,
        &s,
        json!({"source": "/blog", "match": "prefix", "target": "/news", "status_code": 302}),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());

    let r = app.get("/old-contact/").await;
    assert_eq!(r.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(r.location(), "/contact");
    let r = app.get("/blog/2019/hello").await;
    assert_eq!(r.status, StatusCode::FOUND);
    assert_eq!(r.location(), "/news/2019/hello");
    assert_eq!(
        app.get("/blogroll").await.status,
        StatusCode::NOT_FOUND,
        "prefixes match whole segments"
    );

    // Loops: direct, via a chain, and a prefix that redirects into itself.
    let res = rule(
        &app,
        &s,
        json!({"source": "/contact-us", "target": "/old-contact-2"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED);
    let res = rule(
        &app,
        &s,
        json!({"source": "/old-contact-2", "target": "/contact-us"}),
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );
    assert_eq!(res.json()["error"]["code"], "redirect_loop");
    let res = rule(&app, &s, json!({"source": "/self", "target": "/self"})).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = rule(
        &app,
        &s,
        json!({"source": "/docs", "match": "prefix", "target": "/docs/v2"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = rule(
        &app,
        &s,
        json!({"source": "/away", "target": "http://test.local/away"}),
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "an absolute URL back to the same path"
    );

    // A page's own path can't be redirected; a duplicate rule is a conflict.
    let res = rule(&app, &s, json!({"source": page["path"], "target": "/x"})).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    let res = rule(
        &app,
        &s,
        json!({"source": "/old-contact", "target": "/elsewhere"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::CONFLICT);

    // Update, list and delete.
    let list = app
        .call(Method::GET, "/api/v1/redirects", Some(&s), None)
        .await
        .json();
    let first = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["source"] == "/old-contact")
        .unwrap()
        .clone();
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/redirects/{}", first["id"].as_str().unwrap()),
            Some(&s),
            Some(json!({"source": "/old-contact", "target": "https://example.org/"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(
        app.get("/old-contact").await.location(),
        "https://example.org/"
    );
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/redirects/{}", first["id"].as_str().unwrap()),
            Some(&s),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get("/old-contact").await.status, StatusCode::NOT_FOUND);

    // Authors can't manage redirects.
    app.user("au@example.com", Role::Author).await;
    let author = app.login("au@example.com").await;
    assert_eq!(
        app.call(Method::GET, "/api/v1/redirects", Some(&author), None)
            .await
            .status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn slug_change_redirect_still_works_and_beats_rules() {
    let app = setup("content_slug_redirect").await;
    let s = app.admin().await;
    let page = create(
        &app,
        &s,
        "core.page",
        json!({"title": "Pricing", "status": "published"}),
    )
    .await;
    let res = patch(
        &app,
        &s,
        &page,
        json!({"version": page["version"], "slug": "plans"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    let r = app.get("/pricing").await;
    assert_eq!(r.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(r.location(), "/plans");
    // A manual exact rule on that path replaces the automatic redirect.
    let res = rule(
        &app,
        &s,
        json!({"source": "/pricing", "target": "/contact"}),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    assert_eq!(app.get("/pricing").await.location(), "/contact");
}

// ── E04-11 sitemap and feeds ─────────────────────────────────────────────

/// Parses `xml` (failing on malformed XML) and returns the element names in
/// document order, with the root's namespace.
fn elements(xml: &str) -> Vec<String> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut out = Vec::new();
    loop {
        match reader
            .read_event()
            .unwrap_or_else(|e| panic!("malformed XML: {e}\n{xml}"))
        {
            Event::Start(e) | Event::Empty(e) => {
                out.push(e.name().as_ref().to_string());
            }
            Event::Eof => break,
            _ => {}
        }
    }
    out
}

/// Validates `xml` against a sitemaps.org XSD in `fixtures/xsd/` with
/// `xmllint`. Skipped when `xmllint` isn't installed, unless
/// `CMS_REQUIRE_XMLLINT` is set (CI sets it).
fn validate_xsd(xml: &str, xsd: &str) {
    let schema = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/xsd")
        .join(xsd);
    let mut file = tempfile::NamedTempFile::new().unwrap();
    std::io::Write::write_all(&mut file, xml.as_bytes()).unwrap();
    let out = match std::process::Command::new("xmllint")
        .arg("--noout")
        .arg("--schema")
        .arg(&schema)
        .arg(file.path())
        .output()
    {
        Ok(out) => out,
        Err(e) if std::env::var_os("CMS_REQUIRE_XMLLINT").is_none() => {
            eprintln!("skipping XSD validation: xmllint unavailable ({e})");
            return;
        }
        Err(e) => panic!("xmllint is required (CMS_REQUIRE_XMLLINT): {e}"),
    };
    assert!(
        out.status.success(),
        "{xsd}: {}\n{xml}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn texts_of(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    xml.split(&open)
        .skip(1)
        .filter_map(|s| s.split(&close).next().map(str::to_string))
        .collect()
}

#[tokio::test]
async fn sitemap_lists_public_indexable_items_and_feeds_are_well_formed() {
    let app = setup("content_sitemap").await;
    let s = app.admin().await;
    let fish = create(&app, &s, "core.article", json!({"title": "Fish & chips <3", "status": "published", "body": {"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "See ", "marks": [{"type": "link", "attrs": {"href": "/about"}}]}]}]}})).await;
    create(
        &app,
        &s,
        "core.article",
        json!({"title": "Hidden from search", "status": "published", "noindex": true}),
    )
    .await;
    create(&app, &s, "core.article", json!({"title": "Draft"})).await;
    create(
        &app,
        &s,
        "core.page",
        json!({"title": "About", "status": "published"}),
    )
    .await;

    let index = app.get("/sitemap.xml").await;
    assert_eq!(index.status, StatusCode::OK);
    assert_eq!(
        index.headers[header::CONTENT_TYPE],
        "application/xml; charset=utf-8"
    );
    let xml = index.text();
    let names = elements(&xml);
    assert_eq!(names[0], "sitemapindex");
    validate_xsd(&xml, "siteindex.xsd");
    assert!(xml.contains(r#"xmlns="http://www.sitemaps.org/schemas/sitemap/0.9""#));
    let locs = texts_of(&xml, "loc");
    assert_eq!(
        locs,
        [
            "http://test.local/sitemaps/site.xml",
            "http://test.local/sitemaps/core.article-1.xml",
            "http://test.local/sitemaps/core.page-1.xml",
        ]
    );

    let mut all = Vec::new();
    for loc in &locs {
        let res = app
            .get(loc.strip_prefix("http://test.local").unwrap())
            .await;
        assert_eq!(res.status, StatusCode::OK, "{loc}");
        let xml = res.text();
        let names = elements(&xml);
        assert_eq!(names[0], "urlset");
        validate_xsd(&xml, "sitemap.xsd");
        // Every <url> has a <loc>; every lastmod is a W3C datetime.
        assert_eq!(
            names.iter().filter(|n| *n == "url").count(),
            texts_of(&xml, "loc").len()
        );
        for lastmod in texts_of(&xml, "lastmod") {
            chrono::DateTime::parse_from_rfc3339(&lastmod).unwrap();
        }
        all.extend(texts_of(&xml, "loc"));
    }
    assert!(all.contains(&"http://test.local/".to_string()));
    assert!(all.contains(&"http://test.local/about".to_string()));
    assert!(all.contains(&format!(
        "http://test.local{}",
        fish["path"].as_str().unwrap()
    )));
    assert!(
        !all.iter().any(|l| l.contains("hidden-from-search")),
        "noindex items are excluded"
    );
    assert!(!all.iter().any(|l| l.contains("draft")));
    assert_eq!(
        app.get("/sitemaps/core.article-2.xml").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get("/sitemaps/nope-1.xml").await.status,
        StatusCode::NOT_FOUND
    );

    // RSS 2.0.
    let rss = app.get("/feed").await;
    assert_eq!(rss.status, StatusCode::OK);
    assert_eq!(
        rss.headers[header::CONTENT_TYPE],
        "application/rss+xml; charset=utf-8"
    );
    let xml = rss.text();
    let names = elements(&xml);
    assert_eq!(&names[..2], ["rss", "channel"]);
    for required in ["title", "link", "description", "item", "guid", "pubDate"] {
        assert!(names.iter().any(|n| n == required), "missing {required}");
    }
    assert_eq!(
        names.iter().filter(|n| *n == "item").count(),
        2,
        "published posts only"
    );
    assert!(
        xml.contains("<title>Fish &amp; chips &lt;3</title>"),
        "{xml}"
    );
    for date in texts_of(&xml, "pubDate") {
        chrono::DateTime::parse_from_rfc2822(&date).unwrap();
    }
    assert!(
        xml.contains("href=&quot;http://test.local/about&quot;"),
        "links are absolute: {xml}"
    );

    // Atom 1.0.
    let atom = app.get("/feed/atom").await;
    assert_eq!(
        atom.headers[header::CONTENT_TYPE],
        "application/atom+xml; charset=utf-8"
    );
    let xml = atom.text();
    let names = elements(&xml);
    assert_eq!(names[0], "feed");
    assert!(xml.contains(r#"xmlns="http://www.w3.org/2005/Atom""#));
    for required in ["id", "title", "updated", "author", "entry"] {
        assert!(names.iter().any(|n| n == required), "missing {required}");
    }
    assert_eq!(
        texts_of(&xml, "id").len(),
        3,
        "the feed id plus one per entry"
    );
    for updated in texts_of(&xml, "updated") {
        chrono::DateTime::parse_from_rfc3339(&updated).unwrap();
    }
}
