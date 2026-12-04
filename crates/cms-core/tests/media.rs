//! Media (E05) and upload integrity (E09d-05) against Postgres.
mod common;

use std::io::Cursor;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::auth::Role;
use cms_core::jobs::worker::{Worker, WorkerConfig};
use cms_core::jobs::{self, NewJob};
use cms_core::media::{self, integrity, variants};
use common::{Res, Session, TestApp, setup};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage};
use serde_json::{Value, json};

fn multipart(name: &str, bytes: &[u8], extra: &[(&str, &str)]) -> (String, Vec<u8>) {
    let boundary = "XBOUNDARYX";
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    for (k, v) in extra {
        body.extend_from_slice(
            format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}")
                .as_bytes(),
        );
    }
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn upload_with(
    app: &TestApp,
    s: &Session,
    name: &str,
    bytes: &[u8],
    extra: &[(&str, &str)],
) -> Res {
    let (ct, body) = multipart(name, bytes, extra);
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/media")
        .header(header::COOKIE, &s.cookie)
        .header("x-csrf-token", &s.csrf)
        .header(header::CONTENT_TYPE, ct)
        .body(Body::from(body))
        .unwrap();
    app.send(req).await
}

async fn upload(app: &TestApp, s: &Session, name: &str, bytes: &[u8]) -> Res {
    upload_with(app, s, name, bytes, &[]).await
}

/// A `w`×`h` JPEG with a colour gradient.
fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let img = RgbImage::from_fn(w, h, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 128]));
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Jpeg)
        .unwrap();
    out
}

/// `jpeg(64, 32)` with an EXIF APP1 segment carrying GPS data, Orientation 6.
fn camera_jpeg() -> Vec<u8> {
    let mut t = b"II*\0".to_vec();
    t.extend_from_slice(&8u32.to_le_bytes());
    t.extend_from_slice(&2u16.to_le_bytes());
    for (tag, ty, count, value) in [(0x0112u16, 3u16, 1u32, 6u32), (0x8825, 4, 1, 38)] {
        t.extend_from_slice(&tag.to_le_bytes());
        t.extend_from_slice(&ty.to_le_bytes());
        t.extend_from_slice(&count.to_le_bytes());
        t.extend_from_slice(&value.to_le_bytes());
    }
    t.extend_from_slice(&0u32.to_le_bytes());
    t.extend_from_slice(&1u16.to_le_bytes());
    t.extend_from_slice(&0x0001u16.to_le_bytes());
    t.extend_from_slice(&2u16.to_le_bytes());
    t.extend_from_slice(&2u32.to_le_bytes());
    t.extend_from_slice(b"N\0\0\0");
    t.extend_from_slice(&0u32.to_le_bytes());
    let mut seg = b"Exif\0\0".to_vec();
    seg.extend_from_slice(&t);
    let plain = jpeg(64, 32);
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&seg);
    out.extend_from_slice(&plain[2..]);
    out
}

fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn originals_on_disk(app: &TestApp) -> usize {
    let dir = app.state.config.uploads_dir().join("originals");
    std::fs::read_dir(&dir)
        .map(|shards| {
            shards
                .flatten()
                .map(|s| std::fs::read_dir(s.path()).map_or(0, |f| f.count()))
                .sum()
        })
        .unwrap_or(0)
}

#[tokio::test]
async fn limits_sniffing_and_polyglots() {
    let app = setup("media_limits").await;
    let s = app.admin().await;

    // Over the limit: 413, not a generic 400.
    let big = vec![0u8; media::MAX_BYTES + 128 * 1024];
    let res = upload(&app, &s, "big.jpg", &big).await;
    assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", res.text());
    assert_eq!(res.json()["error"]["code"], "too_large");

    // A PHP file renamed .jpg.
    let res = upload(&app, &s, "shell.jpg", b"<?php system($_GET['c']); ?>").await;
    assert_eq!(res.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    // HTML is not SVG.
    let res = upload(&app, &s, "x.svg", b"<html><script>alert(1)</script></html>").await;
    assert_eq!(res.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    // A JPEG header followed by garbage.
    let mut fake = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16];
    fake.extend_from_slice(b"JFIF\0<?php echo 1; ?>");
    let res = upload(&app, &s, "fake.jpg", &fake).await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );

    // A real JPEG with PHP appended (polyglot): stored without the payload,
    // named for what it is.
    let mut poly = jpeg(40, 30);
    poly.extend_from_slice(b"<?php system($_GET['c']); ?>");
    let res = upload(&app, &s, "avatar.php.png", &poly).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let m = res.json();
    assert_eq!(m["mime"], "image/jpeg");
    assert_eq!(m["filename"], "avatar.php.jpg");
    let served = app.get(m["path"].as_str().unwrap()).await;
    assert_eq!(served.status, StatusCode::OK);
    assert!(!has(&served.body, b"<?php"));
    assert_eq!(served.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");

    // The same file twice: one row, one original.
    let again = upload(&app, &s, "copy.jpg", &poly).await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.json()["id"], m["id"]);
    assert_eq!(originals_on_disk(&app), 1);
}

#[tokio::test]
async fn exif_is_stripped_on_upload() {
    let app = setup("media_exif").await;
    let s = app.admin().await;
    let input = camera_jpeg();
    assert!(has(&input, b"Exif"));
    let res = upload(&app, &s, "IMG_0001.JPG", &input).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let m = res.json();
    // Orientation 6 applied: 64×32 becomes 32×64.
    assert_eq!(
        (m["width"].as_i64(), m["height"].as_i64()),
        (Some(32), Some(64))
    );
    let served = app.get(m["path"].as_str().unwrap()).await.body;
    assert!(!has(&served, b"Exif"));
    let mut d = ImageReader::with_format(Cursor::new(&served), ImageFormat::Jpeg)
        .into_decoder()
        .unwrap();
    assert_eq!(d.exif_metadata().unwrap(), None);
    assert_eq!(d.dimensions(), (32, 64));
    // Uploading the camera file again finds the stored derivative by the
    // source hash.
    let again = upload(&app, &s, "IMG_0001.JPG", &input).await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.json()["id"], m["id"]);
}

#[tokio::test]
async fn keep_unmodified_setting_stores_the_source_privately() {
    let app = setup("media_keep").await;
    let s = app.admin().await;
    cms_core::settings::set(
        &app.state.pool,
        media::KEEP_UNMODIFIED_SETTING,
        &json!(true),
    )
    .await
    .unwrap();
    let input = camera_jpeg();
    let res = upload(&app, &s, "IMG.JPG", &input).await;
    assert_eq!(res.status, StatusCode::CREATED);
    let sha = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&input));
    let kept = media::source_path(&app.state.config.uploads_dir(), &sha, "image/jpeg");
    assert_eq!(std::fs::read(&kept).unwrap(), input);
    // The integrity check knows the kept source belongs to the row.
    let report = integrity::run(&app.state).await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

#[tokio::test]
async fn svg_is_sanitised_and_served_sandboxed() {
    let app = setup("media_svg").await;
    let s = app.admin().await;
    let hostile = br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="10" height="10" onload="alert(1)"><script>alert(2)</script><foreignObject><div>x</div></foreignObject><rect width="10" height="10" fill="red" onclick="alert(3)"/></svg>"#;
    let res = upload(&app, &s, "logo.svg", hostile).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let m = res.json();
    assert_eq!(m["mime"], "image/svg+xml");
    assert_eq!(m["width"], 10);
    let served = app.get(m["path"].as_str().unwrap()).await;
    assert_eq!(served.status, StatusCode::OK);
    assert_eq!(served.headers[header::CONTENT_TYPE], "image/svg+xml");
    assert_eq!(
        served.headers[header::CONTENT_SECURITY_POLICY],
        media::SVG_CSP
    );
    assert_eq!(served.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    let body = served.text().to_ascii_lowercase();
    assert!(body.contains("<rect"), "{body}");
    for bad in ["<script", "onload", "onclick", "foreignobject", "alert"] {
        assert!(!body.contains(bad), "{bad} in {body}");
    }
    // An SVG with an external entity is refused.
    let xxe =
        br#"<!DOCTYPE svg [<!ENTITY x SYSTEM "file:///etc/passwd">]><svg><text>&x;</text></svg>"#;
    let res = upload(&app, &s, "x.svg", xxe).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn variants_generate_once_and_regenerate() {
    let app = setup("media_variants").await;
    let s = app.admin().await;
    let res = upload(&app, &s, "wide.jpg", &jpeg(1000, 500)).await;
    let m = res.json();
    let sha = m["sha256"].as_str().unwrap().to_string();
    let uploads = app.state.config.uploads_dir();

    let first = app.get(&format!("/media/{sha}/v/640.webp")).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text());
    assert_eq!(first.headers[header::CONTENT_TYPE], "image/webp");
    assert!(
        first.headers[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let disk = variants::path(&uploads, &sha, 640, variants::Format::Webp);
    assert!(disk.is_file());
    let img = image::load_from_memory(&first.body).unwrap();
    assert_eq!((img.width(), img.height()), (640, 320));

    // Served from disk afterwards (same bytes, file untouched).
    let modified = std::fs::metadata(&disk).unwrap().modified().unwrap();
    let second = app.get(&format!("/media/{sha}/v/640.webp")).await;
    assert_eq!(second.body, first.body);
    assert_eq!(
        std::fs::metadata(&disk).unwrap().modified().unwrap(),
        modified
    );

    // Other formats, and the full width in WebP (and AVIF, when built in).
    let mut wanted = vec![("320.jpg", "image/jpeg"), ("1000.webp", "image/webp")];
    if variants::AVIF {
        wanted.extend([("1000.avif", "image/avif"), ("480.avif", "image/avif")]);
    } else {
        let r = app.get(&format!("/media/{sha}/v/480.avif")).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "no AVIF in this build");
    }
    for (file, mime) in wanted {
        let r = app.get(&format!("/media/{sha}/v/{file}")).await;
        assert_eq!(r.status, StatusCode::OK, "{file}");
        assert_eq!(r.headers[header::CONTENT_TYPE], mime, "{file}");
    }

    // Not on the allow-list: no arbitrary resizing.
    for file in [
        "641.webp",
        "1280.webp",
        "1000.jpg",
        "640.png",
        "640.gif",
        "640.webp.php",
        "abc.webp",
    ] {
        let r = app.get(&format!("/media/{sha}/v/{file}")).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{file}");
    }
    assert_eq!(
        app.get(&format!("/media/{}/v/640.webp", "0".repeat(64)))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // Deleting variants/ loses nothing.
    std::fs::remove_dir_all(uploads.join("variants")).unwrap();
    let again = app.get(&format!("/media/{sha}/v/640.webp")).await;
    assert_eq!(again.status, StatusCode::OK);
    assert!(disk.is_file());
}

#[tokio::test]
async fn private_media_needs_a_session_or_a_signature() {
    let app = setup("media_private").await;
    let admin = app.admin().await;
    app.user("author@example.com", Role::Author).await;
    let author = app.login("author@example.com").await;

    let res = upload_with(
        &app,
        &admin,
        "secret.jpg",
        &jpeg(800, 400),
        &[("private", "true")],
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let m = res.json();
    assert_eq!(m["private"], true);
    let id = m["id"].as_str().unwrap();
    let sha = m["sha256"].as_str().unwrap();
    assert_eq!(m["path"], format!("/api/v1/media/{id}/file"));

    // The public paths don't serve it.
    let public = format!("/media/{sha}/{}", m["filename"].as_str().unwrap());
    assert_eq!(app.get(&public).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        app.get(&format!("/media/{sha}/v/640.webp")).await.status,
        StatusCode::NOT_FOUND
    );
    // Signed in: the uploader (admin) yes, never cached; anonymous no; another
    // author can't see it.
    let file = format!("/api/v1/media/{id}/file");
    let r = app.call(Method::GET, &file, Some(&admin), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(app.get(&file).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        app.call(Method::GET, &file, Some(&author), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let r = app
        .call(
            Method::POST,
            &format!("/api/v1/media/{id}/signed-url"),
            Some(&author),
            Some(json!({})),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // A signed URL works without a session until it expires.
    let r = app
        .call(
            Method::POST,
            &format!("/api/v1/media/{id}/signed-url"),
            Some(&admin),
            Some(json!({"ttl_seconds": 60})),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let signed = r.json()["path"].as_str().unwrap().to_string();
    let ok = app.get(&signed).await;
    assert_eq!(ok.status, StatusCode::OK);
    assert_eq!(ok.headers[header::CONTENT_TYPE], "image/jpeg");
    let tampered = signed.replace("sig=", "sig=00");
    assert_eq!(app.get(&tampered).await.status, StatusCode::FORBIDDEN);
    let other_id = signed.replace(id, &uuid::Uuid::now_v7().to_string());
    assert_eq!(app.get(&other_id).await.status, StatusCode::FORBIDDEN);
    assert_eq!(
        app.get(&format!("/media/private/{id}")).await.status,
        StatusCode::FORBIDDEN
    );
    let past = chrono::Utc::now().timestamp() - 1;
    let expired = media::signed_path(&app.state, id.parse().unwrap(), past).unwrap();
    assert_eq!(app.get(&expired).await.status, StatusCode::FORBIDDEN);
    let bad_ttl = app
        .call(
            Method::POST,
            &format!("/api/v1/media/{id}/signed-url"),
            Some(&admin),
            Some(json!({"ttl_seconds": 999999})),
        )
        .await;
    assert_eq!(bad_ttl.status, StatusCode::UNPROCESSABLE_ENTITY);

    // Public → variant generated → private again: its variants are gone.
    let r = app
        .call(
            Method::PATCH,
            &format!("/api/v1/media/{id}"),
            Some(&admin),
            Some(json!({"private": false})),
        )
        .await;
    assert_eq!(r.json()["private"], false);
    assert_eq!(app.get(&public).await.status, StatusCode::OK);
    assert_eq!(
        app.get(&format!("/media/{sha}/v/640.webp")).await.status,
        StatusCode::OK
    );
    app.call(
        Method::PATCH,
        &format!("/api/v1/media/{id}"),
        Some(&admin),
        Some(json!({"private": true})),
    )
    .await;
    assert!(!variants::dir(&app.state.config.uploads_dir(), sha).exists());
    assert_eq!(
        app.get(&format!("/media/{sha}/v/640.webp")).await.status,
        StatusCode::NOT_FOUND
    );
    let audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action IN ('media.make_private', 'media.make_public')",
    )
    .fetch_one(&app.state.pool)
    .await
    .unwrap();
    assert_eq!(audit, 2);
}

/// E05-05: a private file used as a published article's featured image never
/// shows up in the sitemap or the feeds, while the article itself does.
#[tokio::test]
async fn private_media_is_left_out_of_the_sitemap_and_feeds() {
    let app = setup("media_private_sitemap").await;
    let admin = app.admin().await;
    let m = upload_with(
        &app,
        &admin,
        "secret.jpg",
        &jpeg(400, 200),
        &[("private", "true")],
    )
    .await
    .json();
    let (id, sha) = (m["id"].as_str().unwrap(), m["sha256"].as_str().unwrap());
    let article = app
        .call(
            Method::POST,
            "/api/v1/objects/core.article",
            Some(&admin),
            Some(json!({"title": "With a secret picture", "status": "published", "featured_image": id})),
        )
        .await;
    assert_eq!(article.status, StatusCode::CREATED, "{}", article.text());
    let path = article.json()["path"].as_str().unwrap().to_string();

    let mut docs = vec![app.get("/sitemap.xml").await.text()];
    let children: Vec<String> = docs[0]
        .split("<loc>")
        .skip(1)
        .filter_map(|s| s.split("</loc>").next())
        .map(|l| l.trim_start_matches("http://test.local").to_string())
        .collect();
    for child in children {
        docs.push(app.get(&child).await.text());
    }
    docs.push(app.get("/feed").await.text());
    docs.push(app.get("/feed/atom").await.text());
    assert!(
        docs.iter().any(|d| d.contains(&path)),
        "the article is listed"
    );
    for doc in &docs {
        assert!(
            !doc.contains(sha) && !doc.contains(id) && !doc.contains("/media/"),
            "{doc}"
        );
    }
}

/// Private rows are invisible (read, list, update) to an author who didn't
/// upload them; their uploader, editors and admins see them. The filter is in
/// SQL, so a page is still full.
#[tokio::test]
async fn private_media_is_hidden_from_other_authors_in_read_and_list() {
    let app = setup("media_private_list").await;
    let admin = app.admin().await;
    app.user("owner@example.com", Role::Author).await;
    app.user("other@example.com", Role::Author).await;
    app.user("editor@example.com", Role::Editor).await;
    let owner = app.login("owner@example.com").await;
    let other = app.login("other@example.com").await;
    let editor = app.login("editor@example.com").await;

    let secret = upload_with(
        &app,
        &owner,
        "secret.jpg",
        &jpeg(20, 10),
        &[("private", "true")],
    )
    .await
    .json();
    let id = secret["id"].as_str().unwrap().to_string();
    // Three public files after it, so the private row sits mid-list.
    for w in [21, 22, 23] {
        upload(&app, &admin, &format!("p{w}.jpg"), &jpeg(w, 10)).await;
    }
    let ids = |res: Res| -> Vec<String> {
        res.json()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_string())
            .collect()
    };

    // Another author: not in the list (and pages stay full), 404 on read and update.
    let listed = ids(app
        .call(Method::GET, "/api/v1/media?limit=3", Some(&other), None)
        .await);
    assert_eq!(listed.len(), 3);
    assert!(!listed.contains(&id));
    let page2 = app
        .call(Method::GET, "/api/v1/media?limit=3", Some(&other), None)
        .await;
    assert_eq!(
        page2.json()["next_cursor"],
        Value::Null,
        "only 3 visible rows"
    );
    let read = app
        .call(
            Method::GET,
            &format!("/api/v1/media/{id}"),
            Some(&other),
            None,
        )
        .await;
    assert_eq!(read.status, StatusCode::NOT_FOUND);
    let patch = app
        .call(
            Method::PATCH,
            &format!("/api/v1/media/{id}"),
            Some(&other),
            Some(json!({"alt": "x"})),
        )
        .await;
    assert_eq!(patch.status, StatusCode::NOT_FOUND);

    // The uploader, an editor and an admin see it in both.
    for s in [&owner, &editor, &admin] {
        let listed = ids(app.call(Method::GET, "/api/v1/media", Some(s), None).await);
        assert_eq!(listed.len(), 4);
        assert!(listed.contains(&id));
        let read = app
            .call(Method::GET, &format!("/api/v1/media/{id}"), Some(s), None)
            .await;
        assert_eq!(read.status, StatusCode::OK);
        assert_eq!(read.json()["private"], true);
    }
    // Keyset paging past the private row works for the editor too.
    let first = app
        .call(Method::GET, "/api/v1/media?limit=2", Some(&editor), None)
        .await;
    let cursor = first.json()["next_cursor"].as_str().unwrap().to_string();
    let rest = ids(app
        .call(
            Method::GET,
            &format!(
                "/api/v1/media?limit=2&cursor={}",
                cursor.replace('+', "%2B")
            ),
            Some(&editor),
            None,
        )
        .await);
    assert!(rest.contains(&id), "{rest:?}");
}

#[tokio::test]
async fn focal_point_and_alt_round_trip() {
    let app = setup("media_focal").await;
    let s = app.admin().await;
    let m = upload(&app, &s, "f.jpg", &jpeg(100, 50)).await.json();
    let url = format!("/api/v1/media/{}", m["id"].as_str().unwrap());
    assert_eq!(m["focal"], Value::Null);
    let r = app
        .call(
            Method::PATCH,
            &url,
            Some(&s),
            Some(json!({"focal": {"x": 0.25, "y": 0.75}, "alt": "A dog"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.json()["focal"], json!({"x": 0.25, "y": 0.75}));
    assert_eq!(r.json()["alt"], "A dog");
    // Leaving focal out keeps it; null clears it; outside the image is refused.
    let r = app
        .call(Method::PATCH, &url, Some(&s), Some(json!({"caption": "c"})))
        .await;
    assert_eq!(r.json()["focal"]["x"], 0.25);
    let r = app
        .call(
            Method::PATCH,
            &url,
            Some(&s),
            Some(json!({"focal": {"x": 1.5, "y": 0}})),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = app
        .call(
            Method::PATCH,
            &url,
            Some(&s),
            Some(json!({"focal": "middle"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = app
        .call(Method::PATCH, &url, Some(&s), Some(json!({"focal": null})))
        .await;
    assert_eq!(r.json()["focal"], Value::Null);
}

/// E09d-05: a crash between the file write and the row insert leaves an orphan
/// file, never a row pointing at nothing; the integrity job reports it.
#[tokio::test]
async fn integrity_job_reports_orphans_and_missing_files() {
    let app = setup("media_integrity").await;
    let s = app.admin().await;
    let pool = &app.state.pool;

    // Fault injection: the row insert fails after the file is written.
    sqlx::raw_sql(
        "CREATE FUNCTION fail_media() RETURNS trigger AS $$ BEGIN RAISE EXCEPTION 'injected fault'; END $$ LANGUAGE plpgsql;
         CREATE TRIGGER fail_media BEFORE INSERT ON media FOR EACH ROW EXECUTE FUNCTION fail_media();",
    )
    .execute(pool)
    .await
    .unwrap();
    let res = upload(&app, &s, "crash.jpg", &jpeg(30, 20)).await;
    assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM media")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(rows, 0, "no row may point at the file");
    assert_eq!(originals_on_disk(&app), 1, "the file was written first");

    // A temp file left by a crash mid-write, two days old.
    let incoming = app.state.config.uploads_dir().join(".incoming");
    std::fs::create_dir_all(&incoming).unwrap();
    let stale = incoming.join("stale-temp");
    std::fs::write(&stale, b"half a file").unwrap();
    let f = std::fs::File::options().write(true).open(&stale).unwrap();
    f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(48 * 3600))
        .unwrap();
    let fresh = incoming.join("in-flight");
    std::fs::write(&fresh, b"being written").unwrap();

    let report = integrity::run(&app.state).await.unwrap();
    assert_eq!(report.missing_count, 0);
    assert_eq!(report.orphan_count, 1);
    assert!(
        report.orphans[0]
            .as_str()
            .unwrap()
            .starts_with("originals/")
    );
    assert_eq!(report.incoming_removed, 1);
    assert!(!stale.exists() && fresh.exists());

    // Recovered: the same upload now succeeds and adopts the orphan.
    sqlx::raw_sql("DROP TRIGGER fail_media ON media")
        .execute(pool)
        .await
        .unwrap();
    let m = upload(&app, &s, "crash.jpg", &jpeg(30, 20)).await.json();
    let other = upload(&app, &s, "other.jpg", &jpeg(31, 20)).await.json();
    let report = integrity::run(&app.state).await.unwrap();
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(report.rows_checked, 2);

    // A deliberately deleted file is reported missing.
    let gone = media::original_path(
        &app.state.config.uploads_dir(),
        other["sha256"].as_str().unwrap(),
        "image/jpeg",
    );
    std::fs::remove_file(&gone).unwrap();
    let report = integrity::run(&app.state).await.unwrap();
    assert_eq!(report.missing_count, 1);
    assert_eq!(report.missing[0]["id"], other["id"]);
    assert_ne!(report.missing[0]["id"], m["id"]);

    // Admins read the latest report over the API; others can't.
    let r = app
        .call(Method::GET, "/api/v1/media/integrity", Some(&s), None)
        .await;
    assert_eq!(r.json()["report"]["missing_count"], 1);
    app.user("editor@example.com", Role::Editor).await;
    let editor = app.login("editor@example.com").await;
    let r = app
        .call(Method::POST, "/api/v1/media/integrity", Some(&editor), None)
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = app
        .call(Method::POST, "/api/v1/media/integrity", Some(&s), None)
        .await;
    assert_eq!(r.status, StatusCode::OK);
}

#[tokio::test]
async fn integrity_runs_as_a_nightly_job() {
    let app = setup("media_integrity_job").await;
    // Scheduling is idempotent per occurrence.
    assert_eq!(integrity::schedule(&app.state.pool).await.unwrap(), 1);
    assert_eq!(integrity::schedule(&app.state.pool).await.unwrap(), 0);
    let queued = jobs::list(&app.state.pool, Some(integrity::JOB), 10)
        .await
        .unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].status, "queued");

    // A run-now job goes through the worker and stores a report.
    jobs::enqueue(&app.state.pool, NewJob::new(integrity::JOB, Vec::new()))
        .await
        .unwrap();
    let worker = Worker::new(app.state.clone(), WorkerConfig::default());
    let tick = worker.tick().await.unwrap();
    assert_eq!((tick.ran, tick.failed), (1, 0));
    assert!(integrity::latest(&app.state.pool).await.unwrap().is_some());
}

/// A variant whose generation started while the file was public, and which
/// finishes after it was made private, is deleted, not served (review finding:
/// variant vs. privacy race). Deterministic: the test holds the privacy lock so
/// the generator is parked after its row check, makes the row private, then
/// lets it run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn variant_finished_after_making_private_is_discarded() {
    let app = setup("media_private_race").await;
    let s = app.admin().await;
    let m = upload(&app, &s, "race.jpg", &jpeg(800, 400)).await.json();
    let sha = m["sha256"].as_str().unwrap().to_string();
    let uploads = app.state.config.uploads_dir();
    let target = variants::path(&uploads, &sha, 640, variants::Format::Webp);

    let lock = variants::privacy_lock(&uploads, &sha);
    let exclusive = lock.write().await;
    let app = std::sync::Arc::new(app);
    let request = {
        let app = app.clone();
        let path = format!("/media/{sha}/v/640.webp");
        tokio::spawn(async move { app.get(&path).await })
    };
    // The generator has read the (public) row and is waiting for the lock.
    let parked = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while std::sync::Arc::strong_count(&lock) < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    })
    .await;
    assert!(parked.is_ok(), "the variant request never reached the lock");
    sqlx::query("UPDATE media SET private = true WHERE sha256 = $1")
        .bind(&sha)
        .execute(&app.state.pool)
        .await
        .unwrap();
    drop(exclusive);

    let res = request.await.unwrap();
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(
        !target.exists(),
        "a variant of a private file was left on disk"
    );
    assert_eq!(
        app.get(&format!("/media/{sha}/v/640.webp")).await.status,
        StatusCode::NOT_FOUND
    );
}

/// Identical uploads racing each other: exactly one creates the row (and owns
/// it); the others get it back as an existing file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_identical_uploads_create_one_row() {
    let app = setup("media_upload_race").await;
    let a = app.user("a@example.com", Role::Author).await;
    let b = app.user("b@example.com", Role::Author).await;
    let bytes = jpeg(300, 200);
    let mut tasks = Vec::new();
    for i in 0..8 {
        let (state, bytes) = (app.state.clone(), bytes.clone());
        let author = if i % 2 == 0 { a } else { b };
        tasks.push(tokio::spawn(async move {
            media::store_with(&state, &bytes, "same.jpg", Some(author), false)
                .await
                .unwrap()
        }));
    }
    let mut created = Vec::new();
    for t in tasks {
        let (m, new) = t.await.unwrap();
        if new {
            created.push(m.author_id);
        }
    }
    assert_eq!(created.len(), 1, "more than one upload claimed the file");
    let rows: Vec<Option<uuid::Uuid>> =
        sqlx::query_scalar("SELECT author_id FROM media WHERE filename = 'same.jpg'")
            .fetch_all(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(rows, created, "the creator is the row's author");
    let uploads: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'media.upload'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(uploads, 1);
}

/// A "private" upload of bytes already stored publicly stays public, and says so.
#[tokio::test]
async fn private_upload_of_a_public_file_is_flagged() {
    let app = setup("media_already_public").await;
    let s = app.admin().await;
    let bytes = jpeg(120, 80);
    let first = upload(&app, &s, "p.jpg", &bytes).await;
    assert_eq!(first.status, StatusCode::CREATED);
    assert_eq!(first.json().get("already_public"), None);
    let again = upload_with(&app, &s, "p.jpg", &bytes, &[("private", "true")]).await;
    assert_eq!(again.status, StatusCode::OK);
    let v = again.json();
    assert_eq!(v["private"], false);
    assert_eq!(v["already_public"], true);
    assert!(v["warning"].as_str().unwrap().contains("public"));
    // A plain public re-upload isn't flagged.
    let plain = upload(&app, &s, "p.jpg", &bytes).await.json();
    assert_eq!(plain.get("already_public"), None);
}
