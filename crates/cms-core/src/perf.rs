//! Perf harness support (E15-01): the deterministic seed data set of
//! docs/performance.md §8 and the sessions the logged-in scenario uses.
//!
//! The seed is bulk SQL (seconds for 10k items) rather than the object API,
//! with every id, title, date and body derived from the row number, so two
//! seeds of the same size are identical and runs compare across commits.
//! It writes the same rows the API would for reads: items, canonical routes,
//! terms and their assignments, a menu, users and sessions. It doesn't write
//! revisions or audit rows (nothing on the read path uses them).

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::state::AppState;

/// How much to seed.
#[derive(Debug, Clone, Serialize)]
pub struct SeedConfig {
    pub articles: i64,
    /// PLAN §7 says 1k events; core has no event type, so pages stand in [I].
    pub pages: i64,
    pub users: i64,
    pub categories: i64,
    pub tags: i64,
}

impl Default for SeedConfig {
    fn default() -> Self {
        Self {
            articles: 10_000,
            pages: 1_000,
            users: 1_000,
            categories: 50,
            tags: 200,
        }
    }
}

/// The session cookie value of seeded user `n` (1-based): deterministic, for
/// the logged-in scenario. Seeded sessions only exist in seeded databases.
pub fn session_token(n: i64) -> String {
    hex::encode(Sha256::digest(
        format!("wordrust-perf-session-{n}").as_bytes(),
    ))
}

/// What [`seed`] wrote.
#[derive(Debug, Serialize)]
pub struct SeedReport {
    pub config: SeedConfig,
    pub article_paths: Vec<String>,
    pub seconds: f64,
}

/// Whether [`seed`] already ran on this database.
pub async fn is_seeded(state: &AppState) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM obj_core_article WHERE id = md5('article-1')::uuid)",
    )
    .fetch_one(&state.pool)
    .await?)
}

/// The canonical paths of the published articles, oldest first.
pub async fn article_paths(state: &AppState) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT r.path FROM routes r JOIN obj_core_article t ON t.id = r.target_id
          WHERE r.kind = 'object' AND t.status = 'published' ORDER BY t.published_at",
    )
    .fetch_all(&state.pool)
    .await?)
}

/// Seeds an empty site (it refuses when articles exist). Runs `ANALYZE` after.
pub async fn seed(state: &AppState, config: &SeedConfig) -> anyhow::Result<SeedReport> {
    let started = std::time::Instant::now();
    let existing: i64 = sqlx::query_scalar("SELECT count(*) FROM obj_core_article")
        .fetch_one(&state.pool)
        .await?;
    anyhow::ensure!(
        existing == 0,
        "the site already has {existing} articles; seed an empty database"
    );
    let mut tx = state.pool.begin().await?;
    let steps: [(&str, String); 10] = [
        (
            "users",
            format!(
                "INSERT INTO users (id, email, display_name, role, status)
                 SELECT md5('user-' || i)::uuid, 'perf-' || i || '@example.com', 'Perf User ' || i,
                        (ARRAY['author', 'editor', 'subscriber', 'subscriber'])[1 + i % 4], 'active'
                   FROM generate_series(1, {}) i",
                config.users
            ),
        ),
        (
            "sessions",
            "INSERT INTO sessions (id, user_id, csrf_token, expires_at)
             SELECT encode(sha256(convert_to(encode(sha256(convert_to('wordrust-perf-session-' || i, 'UTF8')), 'hex'), 'UTF8')), 'hex'),
                    md5('user-' || i)::uuid, md5('csrf-' || i), now() + interval '30 days'
               FROM generate_series(1, (SELECT count(*) FROM users WHERE email LIKE 'perf-%')) i"
                .into(),
        ),
        (
            "terms",
            format!(
                "INSERT INTO terms (id, taxonomy, slug, name, description)
                 SELECT md5('cat-' || i)::uuid, 'core.category', 'category-' || i, 'Category ' || i, 'Posts about topic ' || i
                   FROM generate_series(1, {c}) i
                 UNION ALL
                 SELECT md5('tag-' || i)::uuid, 'core.tag', 'tag-' || i, 'Tag ' || i, ''
                   FROM generate_series(1, {t}) i",
                c = config.categories,
                t = config.tags
            ),
        ),
        (
            "articles",
            format!(
                "INSERT INTO obj_core_article
                   (id, status, translation_group, author_id, created_at, updated_at, published_at,
                    title, slug, excerpt, body, sticky, search_text)
                 SELECT md5('article-' || i)::uuid,
                        CASE WHEN i % 50 = 0 THEN 'draft' ELSE 'published' END,
                        md5('article-group-' || i)::uuid,
                        md5('user-' || (1 + i % {u}))::uuid,
                        at, at, at,
                        'Article ' || i || ': ' || w.words,
                        'article-' || i,
                        CASE WHEN i % 3 = 0 THEN 'A short summary of article ' || i ELSE NULL END,
                        jsonb_build_object('type', 'doc', 'content', (
                          SELECT jsonb_agg(CASE WHEN p % 7 = 1
                            THEN jsonb_build_object('type', 'heading', 'attrs', jsonb_build_object('level', 2),
                                   'content', jsonb_build_array(jsonb_build_object('type', 'text', 'text', 'Section ' || p)))
                            ELSE jsonb_build_object('type', 'paragraph', 'content', jsonb_build_array(
                                   jsonb_build_object('type', 'text', 'text', repeat(w.words || ' lorem ipsum dolor sit amet. ', 3)),
                                   jsonb_build_object('type', 'text', 'text', 'bold words', 'marks', jsonb_build_array(jsonb_build_object('type', 'bold')))))
                            END ORDER BY p)
                          FROM generate_series(1, 5 + i % 26) p)),
                        i % 997 = 0,
                        repeat(w.words || ' lorem ipsum dolor sit amet ', 5 + i % 26)
                   FROM generate_series(1, {a}) i,
                        LATERAL (SELECT timestamptz '2023-01-01 00:00:00+00' + (i * interval '2 hours 37 minutes') AS at) d,
                        LATERAL (SELECT (ARRAY['alpha','bravo','charlie','delta','echo','foxtrot','golf','hotel','india','juliet'])[1 + i % 10]
                                     || ' ' || (ARRAY['kilo','lima','mike','november','oscar','papa','quebec','romeo'])[1 + (i / 10) % 8] AS words) w",
                u = config.users.max(1),
                a = config.articles
            ),
        ),
        (
            "pages",
            format!(
                "INSERT INTO obj_core_page
                   (id, status, translation_group, created_at, updated_at, published_at,
                    title, slug, body, parent_id, menu_order, search_text)
                 SELECT md5('page-' || i)::uuid, 'published', md5('page-group-' || i)::uuid,
                        timestamptz '2023-01-01 00:00:00+00', timestamptz '2023-01-01 00:00:00+00',
                        timestamptz '2023-01-01 00:00:00+00',
                        'Page ' || i, 'page-' || i,
                        jsonb_build_object('type', 'doc', 'content', jsonb_build_array(
                          jsonb_build_object('type', 'paragraph', 'content', jsonb_build_array(
                            jsonb_build_object('type', 'text', 'text', 'About page ' || i || ' lorem ipsum.'))))),
                        CASE WHEN i > 20 THEN md5('page-' || (1 + i % 20))::uuid END,
                        i,
                        'About page ' || i || ' lorem ipsum'
                   FROM generate_series(1, {p}) i",
                p = config.pages
            ),
        ),
        (
            "routes",
            "INSERT INTO routes (path, target_type, target_id, kind)
             SELECT '/' || to_char(published_at AT TIME ZONE 'UTC', 'YYYY/MM') || '/' || slug, 'core.article', id, 'object'
               FROM obj_core_article
             UNION ALL
             SELECT CASE WHEN p.parent_id IS NULL THEN '/' || p.slug ELSE '/' || parent.slug || '/' || p.slug END,
                    'core.page', p.id, 'object'
               FROM obj_core_page p LEFT JOIN obj_core_page parent ON parent.id = p.parent_id"
                .into(),
        ),
        (
            "term assignments",
            format!(
                "INSERT INTO term_assignments (term_id, type, object_id, field, position)
                 SELECT md5('cat-' || (1 + i % {c}))::uuid, 'core.article', md5('article-' || i)::uuid, 'categories', 0
                   FROM generate_series(1, {a}) i
                 UNION ALL
                 SELECT md5('cat-' || (1 + (i * 7) % {c}))::uuid, 'core.article', md5('article-' || i)::uuid, 'categories', 1
                   FROM generate_series(1, {a}) i WHERE i % 2 = 0 AND (i * 7) % {c} <> i % {c}
                 UNION ALL
                 SELECT md5('tag-' || (1 + (i * k) % {t}))::uuid, 'core.article', md5('article-' || i)::uuid, 'tags', k
                   FROM generate_series(1, {a}) i, generate_series(1, 3) k
                  WHERE k <= i % 4
                 ON CONFLICT DO NOTHING",
                c = config.categories.max(1),
                t = config.tags.max(1),
                a = config.articles
            ),
        ),
        (
            "menu",
            "INSERT INTO menus (id, name, items)
             SELECT md5('menu-main')::uuid, 'Main',
                    (SELECT jsonb_agg(item) FROM (
                       SELECT jsonb_build_object('kind', 'object', 'type', 'core.page', 'target', md5('page-' || i)::uuid) AS item
                         FROM generate_series(1, 5) i
                       UNION ALL
                       SELECT jsonb_build_object('kind', 'term', 'taxonomy', 'core.category', 'target', md5('cat-' || i)::uuid)
                         FROM generate_series(1, 2) i
                       UNION ALL
                       SELECT jsonb_build_object('kind', 'url', 'label', 'Docs', 'url', 'https://example.org/docs')) x)
              WHERE EXISTS (SELECT 1 FROM obj_core_page)"
                .into(),
        ),
        (
            "menu location",
            "INSERT INTO menu_locations (location, menu_id)
             SELECT 'primary', id FROM menus WHERE id = md5('menu-main')::uuid
             ON CONFLICT (location) DO UPDATE SET menu_id = EXCLUDED.menu_id"
                .into(),
        ),
        (
            "site",
            "INSERT INTO settings (key, value) VALUES ('site.title', '\"Perf Site\"'), ('site.tagline', '\"Seeded for the perf harness\"')
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value"
                .into(),
        ),
    ];
    for (name, sql) in steps {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .map_err(|e| anyhow::anyhow!("seeding {name}: {e}"))?;
    }
    tx.commit().await?;
    sqlx::raw_sql("ANALYZE").execute(&state.pool).await?;
    let article_paths = article_paths(state).await?;
    Ok(SeedReport {
        config: config.clone(),
        article_paths,
        seconds: started.elapsed().as_secs_f64(),
    })
}

/// The cart cookie value of seeded cart `n` (1-based), for the checkout
/// scenario (M9 DoD 9.5).
pub fn cart_token(n: i64) -> String {
    hex::encode(Sha256::digest(format!("wordrust-perf-cart-{n}").as_bytes()))
}

/// An open store for the checkout scenario: GST, flat shipping in
/// Australia, 20 products of 3 variants each (stock tracked on half), and
/// `carts` carts of 3 lines with an address and shipping chosen, so the
/// cart and checkout pages are priced in full. Idempotent. Returns the
/// variant every cart holds first (the cart-update scenario sets its
/// quantity).
pub async fn seed_store(state: &AppState, carts: i64) -> anyhow::Result<uuid::Uuid> {
    let mut tx = state.pool.begin().await?;
    sqlx::query("UPDATE commerce_settings SET enabled = true, currency = 'AUD', decimals = 2")
        .execute(&mut *tx)
        .await?;
    for sql in [
        "INSERT INTO commerce_tax_rates (country, rate_ppm, name, origin) VALUES ('AU', 100000, 'GST', 'perf:gst')
         ON CONFLICT (origin) DO NOTHING",
        r#"INSERT INTO commerce_shipping_zones (name, position, locations, methods, origin)
           VALUES ('Australia', 1, '[["AU","country"]]',
                   '[{"id":"flat_rate:1","title":"Flat rate","kind":{"kind":"flat","cost":1000,"taxable":true}},
                     {"id":"free_shipping:2","title":"Free shipping","kind":{"kind":"free","requires":"min_amount","min_amount":10000,"ignore_discounts":false}}]',
                   'perf:au')
           ON CONFLICT (origin) DO NOTHING"#,
        "INSERT INTO obj_commerce_product (id, status, translation_group, created_at, updated_at, published_at, title, slug, kind)
         SELECT md5('product-' || i)::uuid, 'published', md5('product-group-' || i)::uuid, now(), now(), now(),
                'Product ' || i, 'product-' || i, 'variable'
           FROM generate_series(1, 20) i
         ON CONFLICT DO NOTHING",
        "INSERT INTO obj_commerce_variant (id, status, translation_group, created_at, updated_at, published_at,
                title, product_id, sku, price, sale_price, requires_shipping, position)
         SELECT md5('variant-' || n)::uuid, 'published', md5('variant-group-' || n)::uuid, now(), now(), now(),
                'Size ' || v, md5('product-' || p)::uuid, 'PERF-' || n, 1000 + n * 37,
                CASE WHEN n % 4 = 0 THEN 900 + n * 30 END, true, v
           FROM generate_series(1, 20) p, generate_series(1, 3) v, LATERAL (SELECT (p - 1) * 3 + v AS n) x
         ON CONFLICT DO NOTHING",
        "INSERT INTO commerce_inventory (variant_id, on_hand)
         SELECT md5('variant-' || n)::uuid, 1000000 FROM generate_series(1, 60, 2) n
         ON CONFLICT DO NOTHING",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql.to_string())).execute(&mut *tx).await?;
    }
    let variants: Vec<uuid::Uuid> = sqlx::query_scalar(
        "SELECT id FROM obj_commerce_variant WHERE sku LIKE 'PERF-%' ORDER BY substr(sku, 6)::int",
    )
    .fetch_all(&mut *tx)
    .await?;
    anyhow::ensure!(variants.len() == 60, "the perf variants weren't seeded");
    for n in 1..=carts {
        let token = cart_token(n);
        if crate::commerce::cart::load(&mut tx, &token, false)
            .await?
            .is_some()
        {
            continue;
        }
        let mut lines: Vec<crate::commerce::cart::Line> = [1i64, 5, 9]
            .iter()
            .map(|v| crate::commerce::cart::Line {
                variant: variants[((v + n) % 60) as usize],
                qty: 1 + (n % 3) as u32,
            })
            .collect();
        lines[0].variant = variants[0];
        let cart = crate::commerce::cart::Cart {
            id: uuid::Uuid::now_v7(),
            lines,
            coupons: Vec::new(),
            email: Some(format!("perf-{n}@example.com")),
            address: Some(crate::commerce::cart::Address {
                name: format!("Perf {n}"),
                line1: "1 Harbour St".into(),
                city: "Brisbane".into(),
                state: "QLD".into(),
                postcode: "4000".into(),
                country: "AU".into(),
                ..Default::default()
            }),
            shipping: Some("flat_rate:1".into()),
        };
        crate::commerce::cart::save(&mut tx, &cart, &token).await?;
    }
    tx.commit().await?;
    Ok(variants[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_tokens_are_deterministic_and_hash_like_real_ones() {
        assert_eq!(session_token(1), session_token(1));
        assert_ne!(session_token(1), session_token(2));
        assert_eq!(session_token(1).len(), 64);
    }
}
