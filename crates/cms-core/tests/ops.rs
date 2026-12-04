//! Whole-install operations at the data level (E09c-01/02, E09d-06/08,
//! E10-11): export → import round trips every table, uploads, the site repo
//! and the active release; what an export leaves out; refusals (a populated
//! root, a tampered bundle, a dump that carries code); backups, verify,
//! retention, reset and the nightly job.
//!
//! Each test uses its own databases (`wordrust_ops_<name>`, public schema,
//! dropped at the end) because snapshots dump whole databases. They need
//! `pg_dump`/`pg_restore` at least as new as the server; without them the
//! tests skip, unless `CMS_TEST_REQUIRE_PG_TOOLS=1` (CI).

mod common;

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::auth::Role;
use cms_core::extension::{NoModules, RuntimeFuture};
use cms_core::ops::{backup, bundle, pg, reset, restore, snapshot};
use cms_core::releases::{self, DeployOptions, LoadedRelease, MonitorConfig, ReleaseLoader};
use cms_core::types::TypeRegistry;
use cms_core::{AppState, Config, db, install, server, site_repo};
use common::{PASSWORD, Session, TestApp};
use image::{DynamicImage, ImageFormat, RgbImage};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgPool};

fn server_url() -> url::Url {
    let raw = std::env::var("CMS_TEST_DATABASE_URL").unwrap_or_else(|_| {
        let user = std::env::var("USER").unwrap_or_else(|_| "postgres".into());
        format!("postgres://{user}@localhost/postgres?host=/tmp")
    });
    url::Url::parse(&raw).unwrap()
}

fn db_url(name: &str) -> String {
    let mut url = server_url();
    url.set_path(&format!("/{name}"));
    url.to_string()
}

async fn admin_conn() -> sqlx::PgConnection {
    sqlx::PgConnection::connect_with(&db::connect_options(server_url().as_str()).unwrap())
        .await
        .unwrap()
}

/// Drops and recreates `wordrust_ops_<name>`; returns its URL.
async fn fresh_db(name: &str) -> String {
    let db = format!("wordrust_ops_{name}");
    let mut admin = admin_conn().await;
    for sql in [
        format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"),
        format!("CREATE DATABASE {db}"),
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut admin)
            .await
            .unwrap();
    }
    db_url(&db)
}

async fn drop_db(name: &str) {
    let mut admin = admin_conn().await;
    let sql = format!("DROP DATABASE IF EXISTS wordrust_ops_{name} WITH (FORCE)");
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&mut admin)
        .await
        .unwrap();
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn types() -> TypeRegistry {
    TypeRegistry::load(&repo().join("schemas")).unwrap()
}

fn config(url: &str, data: &Path) -> Config {
    let root = repo();
    Config {
        database_url: url.to_string(),
        data_dir: data.to_path_buf(),
        base_url: "http://test.local".into(),
        admin_dir: root.join("target/no-admin-in-tests"),
        schemas_dir: root.join("schemas"),
        themes_dir: root.join("themes"),
        site_template_dir: root.join("templates/site"),
        ..Config::default()
    }
}

async fn pool(url: &str) -> PgPool {
    PgPoolOptions::new()
        .max_connections(4)
        .connect_with(db::connect_options(url).unwrap())
        .await
        .unwrap()
}

/// An app on `url` with data root `data`: migrated, interlock passed.
async fn app_on(url: &str, data: &Path) -> TestApp {
    let config = config(url, data);
    let pool = pool(url).await;
    let types = types();
    db::migrate(&pool, &types).await.unwrap();
    let root = config.data_root();
    root.ensure_layout(false).unwrap();
    install::check(&pool, &root).await.unwrap();
    let state = AppState::new(config, pool, types);
    state.set_release_loader(Arc::new(NoModulesLoader));
    TestApp {
        app: server::app(state.clone()),
        state,
    }
}

struct NoModulesLoader;

impl ReleaseLoader for NoModulesLoader {
    fn load<'a>(
        &'a self,
        _state: &'a AppState,
        _dir: &'a Path,
        _release_id: &'a str,
    ) -> RuntimeFuture<'a, anyhow::Result<LoadedRelease>> {
        Box::pin(async {
            Ok(LoadedRelease {
                runtime: Arc::new(NoModules),
                renderer: None,
            })
        })
    }
}

const NOTE: &str = r#"
id = "site.note"
version = 1
class = "editorial"
label = { one = "Note", many = "Notes" }
permissions = { read = "public:published", write = "editor" }

[fields]
title = { type = "text", required = true, max = 200 }
"#;

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let img = RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 7])
    });
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Jpeg)
        .unwrap();
    out
}

async fn upload(app: &TestApp, s: &Session, name: &str, bytes: &[u8]) -> Value {
    let boundary = "XBOUNDARYX";
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/media")
        .header(header::COOKIE, &s.cookie)
        .header("x-csrf-token", &s.csrf)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();
    let res = app.send(req).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()
}

async fn ok(app: &TestApp, s: &Session, method: Method, path: &str, body: Value) -> Value {
    let res = app.call(method, path, Some(s), Some(body)).await;
    assert!(res.status.is_success(), "{path}: {}", res.text());
    res.json()
}

/// What the seeded site holds that the tests check afterwards.
struct Seeded {
    session_cookie: String,
    pat: String,
    reset_url: String,
    paths: Vec<String>,
    active_release: uuid::Uuid,
    commit: String,
}

/// A site with a bit of everything: users, published and draft items with
/// revisions and an autosave, terms, a menu, a redirect, media, settings, a
/// site repo with a draft branch, a deployed release, a PAT, a session and a
/// pending password-reset email.
async fn seed(app: &TestApp) -> Seeded {
    let state = &app.state;
    let root = state.config.data_root();
    let id = install::check(&state.pool, &root).await.unwrap();
    site_repo::init(
        &root.site(),
        &state.config.site_template_dir,
        &state.config.themes_dir.join("default"),
    )
    .unwrap();
    install::mark_site(&state.pool, &root, id).await.unwrap();
    {
        let repo = git2::Repository::open(root.site()).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        repo.branch("drafts/admin", &head, false).unwrap();
    }
    let s = app.admin().await;
    app.user("ed@example.com", Role::Editor).await;
    cms_core::settings::set(&state.pool, "site.title", &json!("Ops Test Site"))
        .await
        .unwrap();

    let term = ok(
        app,
        &s,
        Method::POST,
        "/api/v1/terms/core.category",
        json!({"name": "News"}),
    )
    .await;
    let article = ok(
        app,
        &s,
        Method::POST,
        "/api/v1/objects/core.article",
        json!({"title": "Hello portability", "status": "published"}),
    )
    .await;
    let path = format!(
        "/api/v1/objects/core.article/{}",
        article["id"].as_str().unwrap()
    );
    ok(
        app,
        &s,
        Method::PATCH,
        &path,
        json!({"title": "Hello again, portability", "version": article["version"]}),
    )
    .await;
    let page = ok(
        app,
        &s,
        Method::POST,
        "/api/v1/objects/core.page",
        json!({"title": "About us", "status": "published"}),
    )
    .await;
    ok(
        app,
        &s,
        Method::POST,
        "/api/v1/objects/core.page",
        json!({"title": "Secret draft"}),
    )
    .await;
    ok(
        app,
        &s,
        Method::POST,
        "/api/v1/menus",
        json!({"name": "Main", "items": [{"kind": "url", "label": "Home", "url": "/"}, {"kind": "term", "label": "News", "taxonomy": "core.category", "target": term["id"]}]}),
    )
    .await;
    ok(
        app,
        &s,
        Method::POST,
        "/api/v1/redirects",
        json!({"source": "/old-about", "target": "/about-us"}),
    )
    .await;
    let media = upload(app, &s, "photo.jpg", &jpeg(64, 48)).await;

    // A release (an artifact with a site schema), deployed with an approval.
    let tmp = root.root().join("build-tmp");
    let schemas = tmp.join("schemas");
    std::fs::create_dir_all(&schemas).unwrap();
    std::fs::write(schemas.join("site.note.toml"), NOTE).unwrap();
    let commit = {
        let repo = git2::Repository::open(root.site()).unwrap();
        repo.head()
            .unwrap()
            .peel_to_commit()
            .unwrap()
            .id()
            .to_string()
    };
    cms_release::assemble(
        &cms_release::ArtifactInputs {
            commit: commit.clone(),
            schemas_dir: Some(schemas),
            ..Default::default()
        },
        &tmp.join("out"),
    )
    .unwrap();
    let m = releases::install_artifact(state, &tmp.join("out")).unwrap();
    std::fs::remove_dir_all(&tmp).unwrap();
    let cr = releases::change_requests::create(&state.pool, "Notes", None)
        .await
        .unwrap();
    releases::change_requests::set_artifact(&state.pool, &cr.id, &commit, &m.artifact_hash())
        .await
        .unwrap();
    let token =
        releases::approval::mint_with_password(state, "admin@example.com", PASSWORD, &cr.id, &[])
            .await
            .unwrap()
            .token;
    let quiet = DeployOptions {
        monitor: Some(MonitorConfig {
            window: std::time::Duration::ZERO,
            ..Default::default()
        }),
        crash_at: None,
        backfill: Default::default(),
    };
    let active_release = releases::deploy(state, &token, Some(&commit), &quiet)
        .await
        .unwrap();

    // Credentials an export must not carry.
    let user = cms_core::users::find_by_email(&state.pool, "admin@example.com")
        .await
        .unwrap()
        .unwrap();
    let pat = cms_core::mcp::tokens::create(
        &state.pool,
        user.id,
        Role::Admin,
        cms_core::mcp::tokens::NewToken {
            name: "laptop",
            role: None,
            scopes: cms_core::mcp::tokens::parse_scopes(&["content:read"]).unwrap(),
            days: Some(30),
        },
    )
    .await
    .unwrap()
    .token;
    // An OAuth grant (rows as the store writes them: hashes and blanked records).
    let subject = user.id.to_string();
    sqlx::query("INSERT INTO oauth_clients (client_id, record) VALUES ('claude', '{}')")
        .execute(&state.pool)
        .await
        .unwrap();
    for sql in [
        "INSERT INTO oauth_codes (code_hash, client_id, subject, record, expires_ns) VALUES (repeat('c', 64), 'claude', $1, '{}', 1)",
        "INSERT INTO oauth_access_tokens (token_hash, client_id, subject, family_id, record, expires_ns) VALUES (repeat('a', 64), 'claude', $1, 'f1', '{}', 1)",
        "INSERT INTO oauth_refresh_tokens (token_hash, client_id, subject, family_id, record, expires_ns) VALUES (repeat('b', 64), 'claude', $1, 'f1', '{}', 1)",
        "INSERT INTO oauth_barriers (kind, scope, subject, recorded_ns, until_ns) VALUES ('consent', 'claude', $1, 1, 2)",
    ] {
        sqlx::query(sql)
            .bind(&subject)
            .execute(&state.pool)
            .await
            .unwrap();
    }
    // A destructive MCP call waiting on its confirmation.
    sqlx::query(
        "INSERT INTO mcp_confirmations (state_hash, user_id, tool, args_sha256, expires_at)
         VALUES (repeat('d', 64), $1, 'core_article_publish', repeat('e', 64), now() + interval '5 minutes')",
    )
    .bind(user.id)
    .execute(&state.pool)
    .await
    .unwrap();
    let res = app
        .call(
            Method::POST,
            "/api/v1/auth/password-reset",
            None,
            Some(json!({"email": "ed@example.com"})),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    // Account links live in `emails.secret` until delivery, never in `data`.
    let reset_url: String = sqlx::query_scalar("SELECT secret->>'url' FROM emails LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert!(reset_url.contains("token="), "still queued: {reset_url}");

    let mut paths = vec![
        "/sitemap.xml".to_string(),
        "/old-about".to_string(),
        media["url"].as_str().unwrap().to_string(),
    ];
    let routes: Vec<String> = sqlx::query_scalar("SELECT path FROM routes ORDER BY path")
        .fetch_all(&state.pool)
        .await
        .unwrap();
    paths.extend(routes);
    let _ = page;
    Seeded {
        session_cookie: s.cookie,
        pat,
        reset_url,
        paths,
        active_release,
        commit,
    }
}

/// Count and md5 of every table, with the rows a restore legitimately changes
/// left out: the install row (a new ID), its own audit entry, and email jobs
/// whose delivery log isn't exported.
async fn table_sums(pool: &PgPool) -> BTreeMap<String, (i64, String)> {
    let mut conn = pool.acquire().await.unwrap();
    let mut out = pg::checksums(&mut conn).await.unwrap();
    for (table, filter) in [
        ("settings", "key <> 'install'"),
        ("audit_log", "action <> 'ops.restored'"),
        ("jobs", "name <> 'core.email.send'"),
    ] {
        let sql = format!(
            "SELECT count(*), coalesce(md5(string_agg(r::text, E'\\n' ORDER BY r::text)), '') FROM {table} r WHERE {filter}"
        );
        let v: (i64, String) = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        out.insert(table.to_string(), v);
    }
    out
}

fn refs(site: &Path) -> BTreeMap<String, String> {
    let repo = git2::Repository::open(site).unwrap();
    repo.references()
        .unwrap()
        .flatten()
        .filter_map(|r| Some((r.name().ok()?.to_string(), r.target()?.to_string())))
        .collect()
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    snapshot::walk(dir)
        .unwrap()
        .into_iter()
        .map(|rel| {
            let bytes = std::fs::read(dir.join(&rel)).unwrap();
            (rel, bytes)
        })
        .collect()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// The long token-like runs in `s` (the secret part of a link or cookie).
fn secrets_in(s: &str) -> Vec<String> {
    s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .filter(|w| w.len() >= 20)
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn export_then_import_reproduces_the_site() {
    let tmp = tempfile::tempdir().unwrap();
    let src_url = fresh_db("rt_src").await;
    let src = app_on(&src_url, &tmp.path().join("src")).await;
    let seeded = seed(&src).await;
    let out = tmp.path().join("site.zip");
    let (written, manifest) = bundle::export(&src.state.config, &src.state.pool, Some(&out))
        .await
        .unwrap();
    assert_eq!(written, out);
    assert_eq!(manifest.site_title, "Ops Test Site");
    assert_eq!(
        manifest.active_release.as_ref().unwrap().id,
        seeded.active_release
    );
    assert!(manifest.releases.contains_key(&seeded.commit));
    assert!(manifest.warnings.is_empty(), "{:?}", manifest.warnings);

    // --- What the bundle must not contain (E09c-01: grep test). -----------
    // The bundle stores entries uncompressed, so the zip's bytes include
    // every table's rows as COPY text.
    let zip_bytes = std::fs::read(&out).unwrap();
    assert!(
        contains(&zip_bytes, b"Hello again, portability"),
        "content is in the bundle"
    );
    let session_token = seeded.session_cookie.split_once('=').unwrap().1.to_string();
    let mut needles: Vec<Vec<u8>> =
        vec![seeded.pat.clone().into_bytes(), session_token.into_bytes()];
    needles.extend(
        secrets_in(&seeded.reset_url)
            .into_iter()
            .map(String::into_bytes),
    );
    for (table, col) in [
        ("sessions", "id"),
        ("mcp_tokens", "token_hash"),
        ("account_tokens", "token_hash"),
        ("oauth_codes", "code_hash"),
        ("oauth_access_tokens", "token_hash"),
        ("oauth_refresh_tokens", "token_hash"),
    ] {
        let sql = format!("SELECT {col}::text FROM {table}");
        let hashes: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_all(&src.state.pool)
            .await
            .unwrap_or_default();
        needles.extend(hashes.into_iter().map(String::into_bytes));
    }
    for key in snapshot::walk(&src.state.config.data_root().secrets()).unwrap() {
        let bytes = std::fs::read(src.state.config.data_root().secrets().join(&key)).unwrap();
        needles.push(hex::encode(&bytes).into_bytes());
        needles.push(bytes);
    }
    assert!(needles.len() >= 6, "the seed made credentials to look for");
    for n in &needles {
        assert!(!contains(&zip_bytes, n), "a secret is in the bundle");
    }

    // --- Import into a fresh host. ----------------------------------------
    let dst_url = fresh_db("rt_dst").await;
    let dst_data = tmp.path().join("dst");
    let dst_config = config(&dst_url, &dst_data);
    let report = restore::restore(&dst_config, &types(), &out, &restore::Options::default())
        .await
        .unwrap();
    assert_ne!(
        Some(report.install_id),
        manifest.install_id,
        "a copy gets a new ID"
    );
    assert_eq!(report.releases, vec![seeded.commit.clone()]);
    let dst = app_on(&dst_url, &dst_data).await;
    assert_eq!(
        install::check(&dst.state.pool, &dst.state.config.data_root())
            .await
            .unwrap(),
        report.install_id
    );

    // Every table, row for row; excluded tables are empty.
    let want = table_sums(&src.state.pool).await;
    let got = table_sums(&dst.state.pool).await;
    for (table, sums) in &want {
        if snapshot::EXPORT_EXCLUDED.contains(&table.as_str()) {
            assert_eq!(got[table].0, 0, "{table} should be left out");
            assert!(sums.0 > 0 || table == "approvals", "{table} was seeded");
        } else {
            assert_eq!(&got[table], sums, "{table} differs");
        }
    }
    assert_eq!(want.len(), got.len());

    // Uploads byte for byte; the site repo's refs; the release artifact,
    // re-sealed for this host and loadable as the active release.
    let (sr, dr) = (src.state.config.data_root(), dst.state.config.data_root());
    assert_eq!(
        files(&sr.uploads().join("originals")),
        files(&dr.uploads().join("originals"))
    );
    assert!(!files(&dr.uploads().join("originals")).is_empty());
    assert_eq!(refs(&sr.site()), refs(&dr.site()));
    assert!(refs(&dr.site()).contains_key("refs/heads/drafts/admin"));
    let key = cms_core::secrets::release_key(&dr).unwrap();
    cms_release::verify(&dr.releases().join(&seeded.commit), &key).unwrap();
    releases::recover(&dst.state).await.unwrap();
    assert_eq!(dst.state.release().unwrap().id, seeded.active_release);

    // The same URLs answer the same way.
    for path in &seeded.paths {
        let a = src.get(path).await;
        let b = dst.get(path).await;
        assert_eq!(a.status, b.status, "{path}");
        assert_eq!(a.body, b.body, "{path}");
    }
    // Sessions and PATs didn't travel; passwords did.
    let res = dst
        .call(
            Method::GET,
            "/api/v1/auth/me",
            Some(&Session {
                cookie: seeded.session_cookie.clone(),
                csrf: String::new(),
            }),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    dst.login("admin@example.com").await;

    // Importing again, into the now populated root, is refused and changes nothing.
    let got = table_sums(&dst.state.pool).await;
    let err = restore::restore(&dst_config, &types(), &out, &restore::Options::default())
        .await
        .unwrap_err();
    assert!(
        format!("{err:#}").contains("refusing to restore"),
        "{err:#}"
    );
    assert_eq!(table_sums(&dst.state.pool).await, got);

    src.state.pool.close().await;
    dst.state.pool.close().await;
    drop_db("rt_src").await;
    drop_db("rt_dst").await;
}

#[tokio::test]
async fn a_tampered_or_hostile_bundle_is_refused_and_leaves_the_target_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let src_url = fresh_db("bad_src").await;
    let src = app_on(&src_url, &tmp.path().join("src")).await;
    let s = src.admin().await;
    ok(
        &src,
        &s,
        Method::POST,
        "/api/v1/objects/core.page",
        json!({"title": "Hi", "status": "published"}),
    )
    .await;
    let out = tmp.path().join("site.zip");
    bundle::export(&src.state.config, &src.state.pool, Some(&out))
        .await
        .unwrap();
    let dst_url = fresh_db("bad_dst").await;
    let dst_config = config(&dst_url, &tmp.path().join("dst"));
    let dst_pool = pool(&dst_url).await;

    let assert_empty = |what: &'static str| {
        let pool = dst_pool.clone();
        let root = dst_config.data_root();
        async move {
            let mut conn = pool.acquire().await.unwrap();
            assert!(
                pg::populated_tables(&mut conn).await.unwrap().is_empty(),
                "{what}: the database was left populated"
            );
            assert!(
                snapshot::walk(&root.uploads().join("originals"))
                    .unwrap()
                    .is_empty()
            );
            assert!(
                !root.site().join(".git").exists(),
                "{what}: a site repo was left"
            );
        }
    };

    // One flipped byte in the dump: the checksum catches it.
    let mut bytes = std::fs::read(&out).unwrap();
    let at = bytes.windows(2).position(|w| w == b"Hi").unwrap();
    bytes[at] ^= 0xff;
    let tampered = tmp.path().join("tampered.zip");
    std::fs::write(&tampered, &bytes).unwrap();
    let err = restore::restore(
        &dst_config,
        &types(),
        &tampered,
        &restore::Options::default(),
    )
    .await
    .unwrap_err();
    assert!(
        format!("{err:#}").contains("checksum") || format!("{err:#}").contains("CRC"),
        "{err:#}"
    );
    assert_empty("tampered").await;

    // Crafted snapshots, with checksums recomputed as an attacker would:
    // only our tables, our columns and validated type schemas get in.
    let base = tmp.path().join("base");
    bundle::extract(&out, &base).unwrap();
    let craft = |name: &str, edit: &dyn Fn(&Path, &mut snapshot::Manifest)| {
        let dir = tmp.path().join(name);
        for rel in snapshot::walk(&base).unwrap() {
            let to = dir.join(&rel);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(base.join(&rel), to).unwrap();
        }
        let mut m = snapshot::Manifest::read(&dir).unwrap();
        edit(&dir, &mut m);
        for (rel, entry) in m.files.iter_mut() {
            *entry = snapshot::hash_file(&dir.join(rel)).unwrap();
        }
        std::fs::write(dir.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
        dir
    };
    let unknown_table = craft("unknown_table", &|dir, m| {
        std::fs::write(dir.join("db/pwned.copy"), "1\n").unwrap();
        m.tables.insert(
            "pwned".into(),
            snapshot::TableData {
                columns: vec!["id".into()],
                rows: 1,
            },
        );
        m.files.insert(
            "db/pwned.copy".into(),
            snapshot::hash_file(&dir.join("db/pwned.copy")).unwrap(),
        );
    });
    let unknown_column = craft("unknown_column", &|_, m| {
        m.tables
            .get_mut("users")
            .unwrap()
            .columns
            .push("is_superuser".into());
    });
    let derived = craft("derived", &|dir, m| {
        std::fs::write(dir.join("db/core_migrations.copy"), "").unwrap();
        m.tables.insert(
            "core_migrations".into(),
            snapshot::TableData {
                columns: vec!["version".into()],
                rows: 0,
            },
        );
        m.files.insert(
            "db/core_migrations.copy".into(),
            snapshot::hash_file(&dir.join("db/core_migrations.copy")).unwrap(),
        );
    });
    let bad_type = craft("bad_type", &|_, m| {
        let mut t = m.types[0].clone();
        t["id"] = json!("site.evil");
        t["fields"]["x\"; DROP TABLE users; --"] = json!({"type": "text"});
        m.types.push(t);
    });
    let bad_sequence = craft("bad_sequence", &|_, m| {
        m.sequences.insert("not_ours".into(), Some(1));
    });
    let bad_row = craft("bad_row", &|dir, m| {
        // A row that isn't valid COPY data for the table: the load fails.
        let f = dir.join("db/users.copy");
        let mut rows = std::fs::read(&f).unwrap();
        rows.extend_from_slice(b"'); DROP SCHEMA public CASCADE; --\n");
        std::fs::write(&f, rows).unwrap();
        m.tables.get_mut("users").unwrap().rows += 1;
    });
    for (dir, why) in [
        (&unknown_table, "table this site doesn't have"),
        (&unknown_column, "column"),
        (&derived, "table this site doesn't have"),
        (&bad_type, "object types are invalid"),
        (&bad_sequence, "sequence"),
        (&bad_row, "loading users"),
    ] {
        let err = restore::restore(&dst_config, &types(), dir, &restore::Options::default())
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").contains(why),
            "{}: {err:#}",
            dir.display()
        );
        assert_empty("crafted").await;
    }

    // `backup verify` of a crafted snapshot fails the same way, in a scratch
    // database it drops again.
    let checks = backup::verify(&src.state.config, &unknown_column, None)
        .await
        .unwrap();
    let db = checks
        .iter()
        .find(|c| c.name == "database restore")
        .unwrap();
    assert!(!db.ok && db.detail.contains("column"), "{}", db.detail);

    // Finally the untouched bundle imports fine into the same target.
    restore::restore(&dst_config, &types(), &out, &restore::Options::default())
        .await
        .unwrap();

    src.state.pool.close().await;
    dst_pool.close().await;
    drop_db("bad_src").await;
    drop_db("bad_dst").await;
}

#[tokio::test]
async fn backups_verify_detect_corruption_prune_and_reset_undo() {
    let tmp = tempfile::tempdir().unwrap();
    let url = fresh_db("bk").await;
    let app = app_on(&url, &tmp.path().join("data")).await;
    let state = &app.state;
    let root = state.config.data_root();
    let s = app.admin().await;
    cms_core::settings::set(&state.pool, "site.title", &json!("Backup Site"))
        .await
        .unwrap();
    ok(
        &app,
        &s,
        Method::POST,
        "/api/v1/objects/core.page",
        json!({"title": "Kept", "status": "published"}),
    )
    .await;
    let first = upload(&app, &s, "a.jpg", &jpeg(40, 30)).await;

    // A backup verifies.
    let b1 = backup::create(&state.config, &state.pool, "nightly", None)
        .await
        .unwrap();
    let checks = backup::verify(&state.config, &b1.dir, None).await.unwrap();
    assert!(checks.iter().all(|c| c.ok), "{checks:?}");
    assert!(checks.iter().any(|c| c.name == "database restore"));

    // A corrupted blob in the store, or a corrupted dump, fails verification.
    let store = backup::store_dir(&root);
    let blob = b1.manifest.blobs.keys().next().unwrap().clone();
    let original = std::fs::read(store.join(&blob)).unwrap();
    std::fs::write(store.join(&blob), b"rot").unwrap();
    let checks = backup::verify(&state.config, &b1.dir, None).await.unwrap();
    assert!(
        checks.iter().any(|c| c.name == "checksums" && !c.ok),
        "{checks:?}"
    );
    std::fs::write(store.join(&blob), &original).unwrap();
    let dump = b1.dir.join("db/obj_core_page.copy");
    let good = std::fs::read(&dump).unwrap();
    std::fs::write(&dump, b"").unwrap();
    let checks = backup::verify(&state.config, &b1.dir, None).await.unwrap();
    assert!(checks.iter().any(|c| !c.ok), "{checks:?}");
    std::fs::write(&dump, &good).unwrap();

    // A dump that fails part-way (a table it reads is gone) aborts the
    // backup and leaves nothing behind (E09d-06).
    let before = backup::list(&root).unwrap().len();
    sqlx::query("ALTER TABLE core_migrations RENAME TO core_migrations_away")
        .execute(&state.pool)
        .await
        .unwrap();
    let err = backup::create(&state.config, &state.pool, "preflight", Some("upgrade")).await;
    sqlx::query("ALTER TABLE core_migrations_away RENAME TO core_migrations")
        .execute(&state.pool)
        .await
        .unwrap();
    assert!(format!("{:#}", err.unwrap_err()).contains("core_migrations"));
    assert_eq!(backup::list(&root).unwrap().len(), before);
    let leftovers: Vec<_> = std::fs::read_dir(root.backups())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("partial"))
        .collect();
    assert!(leftovers.is_empty());

    // Retention: three nightly backups on one day keep only the newest; a
    // blob only the pruned ones referenced leaves the store.
    let gone = root.root().join(first_path(&first, &b1.manifest));
    std::fs::remove_file(&gone).unwrap();
    let b2 = backup::create(&state.config, &state.pool, "nightly", None)
        .await
        .unwrap();
    let b3 = backup::create(&state.config, &state.pool, "nightly", None)
        .await
        .unwrap();
    let removed = backup::prune(&state.config, &state.pool).await.unwrap();
    assert_eq!(
        removed,
        vec![b1.manifest.id.clone(), b2.manifest.id.clone()]
    );
    assert!(b3.dir.exists());
    let only_in_b1: Vec<_> = b1
        .manifest
        .blobs
        .keys()
        .filter(|k| !b3.manifest.blobs.contains_key(*k))
        .collect();
    assert!(!only_in_b1.is_empty());
    for k in only_in_b1 {
        assert!(!store.join(k).exists(), "{k} should be collected");
    }

    // Reset: a wrong name changes nothing.
    let sums = table_sums(&state.pool).await;
    let err = reset::reset(&state.config, &state.pool, "Wrong Site")
        .await
        .unwrap_err();
    assert!(format!("{err:#}").contains("nothing was changed"));
    assert_eq!(table_sums(&state.pool).await, sums);
    let id = install::check(&state.pool, &root).await.unwrap();

    // The right name: a final backup first, then everything else goes.
    let report = reset::reset(&state.config, &state.pool, "Backup Site")
        .await
        .unwrap();
    let m = snapshot::Manifest::read(&report.backup).unwrap();
    assert_eq!(m.kind, "reset");
    let mut conn = state.pool.acquire().await.unwrap();
    assert!(pg::tables(&mut conn).await.unwrap().is_empty());
    drop(conn);
    assert!(
        snapshot::walk(&root.uploads().join("originals"))
            .unwrap()
            .is_empty()
    );

    // …and `cms backup restore` of it undoes the reset, same install.
    let r = restore::restore(
        &state.config,
        &types(),
        &report.backup,
        &restore::Options { same_site: true },
    )
    .await
    .unwrap();
    assert_eq!(r.install_id, id);
    assert_eq!(
        table_sums(&state.pool).await.get("users"),
        sums.get("users")
    );
    assert_eq!(install::check(&state.pool, &root).await.unwrap(), id);

    state.pool.close().await;
    drop_db("bk").await;
}

/// The path of an uploaded file (relative to the data root) from a manifest.
fn first_path(media: &Value, m: &snapshot::Manifest) -> String {
    let _ = media;
    m.blobs
        .keys()
        .find(|k| k.starts_with("uploads/originals/"))
        .unwrap()
        .clone()
}

#[tokio::test]
async fn the_nightly_backup_is_scheduled_once_runs_and_copies_off_host() {
    let tmp = tempfile::tempdir().unwrap();
    let url = fresh_db("nightly").await;
    let app = app_on(&url, &tmp.path().join("data")).await;
    let state = &app.state;
    assert_eq!(backup::schedule(&state.pool).await.unwrap(), 1);
    assert_eq!(
        backup::schedule(&state.pool).await.unwrap(),
        0,
        "deduplicated"
    );
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs WHERE name = $1")
        .bind(backup::JOB)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(queued, 1);

    backup::run_job(state).await.unwrap();
    let all = backup::list(&state.config.data_root()).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].1.kind, "nightly");

    // Off-host with restic (a stand-in that records its calls).
    let log = tmp.path().join("restic.log");
    let bin = tmp.path().join("restic");
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\necho \"$RESTIC_REPOSITORY $*\" >> {}\n[ \"$1\" = cat ] && exit 1\nexit 0\n",
            log.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let password = tmp.path().join("pw");
    std::fs::write(&password, "pw").unwrap();
    let restic = backup::Restic {
        repository: "s3:example/bucket".into(),
        password_file: password,
        bin,
    };
    let root = state.config.data_root();
    backup::offsite_with(&restic, &root, &all[0].0)
        .await
        .unwrap();
    let calls = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines[0], "s3:example/bucket cat config");
    assert_eq!(lines[1], "s3:example/bucket init");
    assert!(
        lines[2].contains("backup --tag wordrust --tag nightly") && lines[2].contains("store"),
        "{}",
        lines[2]
    );
    assert!(
        lines[3].contains(
            "forget --tag wordrust --prune --keep-daily 7 --keep-weekly 4 --keep-monthly 6"
        )
    );

    // A scrubbed backup replaces its off-host copies: the new one is uploaded
    // with the backup's own time, then only the snapshots holding the old one
    // are forgotten.
    let dir = all[0].0.display().to_string();
    let replace = tmp.path().join("restic-replace");
    std::fs::write(
        &replace,
        format!(
            "#!/bin/sh\necho \"$*\" >> {log}\nif [ \"$1\" = snapshots ]; then\n\
             echo '[{{\"id\":\"aaa\",\"paths\":[\"{dir}\",\"/store\"]}},{{\"id\":\"bbb\",\"paths\":[\"/other\"]}}]'\nfi\nexit 0\n",
            log = log.display(),
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&replace, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(&log, "").unwrap();
    let restic = backup::Restic {
        bin: replace,
        ..restic
    };
    backup::offsite_replace(&restic, &root, &all[0].0, &all[0].1)
        .await
        .unwrap();
    let calls = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines[0], "snapshots --json --tag wordrust");
    let time = all[0].1.created_at.format("%Y-%m-%d %H:%M:%S").to_string();
    assert!(
        lines[1].starts_with("backup --tag wordrust --tag nightly --time ")
            && lines[1].contains(&time)
            && lines[1].contains(&dir),
        "{}",
        lines[1]
    );
    assert_eq!(lines[2], "forget --prune aaa", "only the old copy");

    // Off by setting: nothing scheduled.
    cms_core::settings::set(&state.pool, backup::NIGHTLY_SETTING, &json!(false))
        .await
        .unwrap();
    sqlx::query("DELETE FROM jobs")
        .execute(&state.pool)
        .await
        .unwrap();
    assert_eq!(backup::schedule(&state.pool).await.unwrap(), 0);

    state.pool.close().await;
    drop_db("nightly").await;
}
