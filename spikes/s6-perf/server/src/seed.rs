//! Seed: S2-generated tables, 10k articles, 1k events, 50 venues, 1k users, RSVPs.
//! Idempotent: a `s6_seed_done` marker table short-circuits a second run.

use std::path::Path;

use sqlx::{Connection, PgConnection, PgPool};

pub const ARTICLES: i64 = 10_000;
pub const EVENTS: i64 = 1_000;
pub const USERS: i64 = 1_000;

/// Creates the database named in `url` if it doesn't exist (connects to `postgres`).
pub async fn ensure_database(url: &str) -> Result<(), sqlx::Error> {
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let (server, db) = base.rsplit_once('/').expect("database name in url");
    let admin = format!(
        "{server}/postgres{}",
        if query.is_empty() {
            String::new()
        } else {
            format!("?{query}")
        }
    );
    let mut conn = PgConnection::connect(&admin).await?;
    let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM pg_database WHERE datname = $1")
        .bind(db)
        .fetch_optional(&mut conn)
        .await?;
    if exists.is_none() {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE DATABASE {db}")))
            .execute(&mut conn)
            .await?;
    }
    Ok(())
}

fn schema_sources(root: &Path) -> Vec<(String, String)> {
    let s2 = root.join("../s2-schema/fixtures/v1");
    let files = [
        (s2.join("core/tag.toml"), "core/tag.toml"),
        (s2.join("events/venue.toml"), "events/venue.toml"),
        (s2.join("events/event.toml"), "events/event.toml"),
        (s2.join("events/rsvp.toml"), "events/rsvp.toml"),
        (root.join("schemas/core/article.toml"), "core/article.toml"),
    ];
    files
        .iter()
        .map(|(p, label)| {
            (
                label.to_string(),
                std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display())),
            )
        })
        .collect()
}

/// Returns `true` when it seeded, `false` when the marker says it already had.
pub async fn seed(pool: &PgPool) -> Result<bool, Box<dyn std::error::Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let done: Option<String> = sqlx::query_scalar("SELECT to_regclass('s6_seed_done')::text")
        .fetch_one(pool)
        .await?;
    if done.is_some() {
        return seed_v2(pool, &root).await;
    }
    let set = cms_schema::load::load_set(&schema_sources(&root)).map_err(|e| format!("{e:?}"))?;

    sqlx::raw_sql(cms_schema::ddl::CORE_BOOTSTRAP)
        .execute(pool)
        .await?;
    sqlx::raw_sql("ALTER TABLE users ADD COLUMN name text")
        .execute(pool)
        .await?;
    for t in &set.types {
        for step in cms_schema::ddl::create_type(t) {
            sqlx::raw_sql(sqlx::AssertSqlSafe(step.sql().to_string()))
                .execute(pool)
                .await?;
        }
    }

    let body = article_body(&root)?;

    sqlx::query(
        "INSERT INTO users (id, email, name) SELECT gen_random_uuid(), 'user' || lpad(g::text, 5, '0') || '@example.com', 'Member ' || g \
         FROM generate_series(1, $1) g",
    )
    .bind(USERS)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO obj_events_venue (id, status, translation_group, name, kind, published_at) \
         SELECT gen_random_uuid(), 'published', gen_random_uuid(), 'Venue ' || g, (ARRAY['indoor','outdoor','online'])[1 + g % 3], now() \
         FROM generate_series(1, 50) g",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "WITH v AS (SELECT id, row_number() OVER (ORDER BY name) - 1 AS n FROM obj_events_venue) \
         INSERT INTO obj_events_event (id, status, translation_group, title, slug, starts_at, ends_at, venue_id, capacity, body, published_at) \
         SELECT gen_random_uuid(), 'published', gen_random_uuid(), 'Community event ' || g, 'event-' || g, \
                now() + make_interval(hours => g::int), now() + make_interval(hours => g::int + 2), v.id, 50, $2, now() \
         FROM generate_series(1, $1) g JOIN v ON v.n = g % 50",
    )
    .bind(EVENTS)
    .bind(&body)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO obj_core_article (id, status, translation_group, title, slug, excerpt, body, published_at) \
         SELECT gen_random_uuid(), 'published', gen_random_uuid(), 'Article number ' || g, 'article-' || g, \
                'A short excerpt for article ' || g || ', with enough words to look like a real summary.', $2, \
                now() - make_interval(mins => g::int) \
         FROM generate_series(1, $1) g",
    )
    .bind(ARTICLES)
    .bind(&body)
    .execute(pool)
    .await?;
    sqlx::query(
        "WITH u AS (SELECT id, row_number() OVER (ORDER BY email) AS n FROM users), \
              e AS (SELECT id, row_number() OVER (ORDER BY starts_at) AS n FROM obj_events_event) \
         INSERT INTO obj_events_rsvp (id, event_id, user_id) \
         SELECT gen_random_uuid(), e.id, u.id FROM u JOIN e ON e.n IN ((u.n * 3) % 1000 + 1, (u.n * 3) % 1000 + 2, (u.n * 3) % 1000 + 3)",
    )
    .execute(pool)
    .await?;
    sqlx::raw_sql(
        "ANALYZE; CREATE TABLE s6_seed_done (at timestamptz NOT NULL DEFAULT now()); INSERT INTO s6_seed_done DEFAULT VALUES; \
         CREATE TABLE s6_seed_v2 (at timestamptz NOT NULL DEFAULT now());",
    )
    .execute(pool)
    .await?;
    Ok(true)
}

/// The S4 fixture is one short article (~0.4 KB of HTML). Repeat its content 8× so the
/// body is closer to a real article (~3 KB of HTML with headings, lists, quotes, images, code).
fn article_body(root: &Path) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let text =
        std::fs::read_to_string(root.join("../s4-render/fixtures/richtext/29-mixed-article.json"))?;
    let mut body: serde_json::Value = serde_json::from_str(&text)?;
    let content = body["content"].as_array().cloned().unwrap_or_default();
    body["content"] = serde_json::Value::Array(
        content
            .iter()
            .cycle()
            .take(content.len() * 8)
            .cloned()
            .collect(),
    );
    Ok(body)
}

/// Seed v2: databases seeded before the longer body get it applied in place.
async fn seed_v2(pool: &PgPool, root: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    let v2: Option<String> = sqlx::query_scalar("SELECT to_regclass('s6_seed_v2')::text")
        .fetch_one(pool)
        .await?;
    if v2.is_some() {
        return Ok(false);
    }
    let body = article_body(root)?;
    sqlx::query("UPDATE obj_core_article SET body = $1")
        .bind(&body)
        .execute(pool)
        .await?;
    sqlx::query("UPDATE obj_events_event SET body = $1")
        .bind(&body)
        .execute(pool)
        .await?;
    // A multi-statement simple query runs as one transaction, so VACUUM goes one at a time.
    sqlx::raw_sql("VACUUM ANALYZE obj_core_article")
        .execute(pool)
        .await?;
    sqlx::raw_sql("VACUUM ANALYZE obj_events_event")
        .execute(pool)
        .await?;
    sqlx::raw_sql("CREATE TABLE s6_seed_v2 (at timestamptz NOT NULL DEFAULT now())")
        .execute(pool)
        .await?;
    Ok(true)
}
