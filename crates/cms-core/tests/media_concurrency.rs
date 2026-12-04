//! Concurrent first requests for one variant generate it once (E05-03).
//! Its own test binary, so the process-wide generation counter is only ours.
mod common;

use std::io::Cursor;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::media::variants;
use common::setup;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_generate_one_variant() {
    let app = setup("media_concurrency").await;
    let s = app.admin().await;
    let img = RgbImage::from_fn(1200, 800, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 7]));
    let mut jpeg = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut jpeg), ImageFormat::Jpeg)
        .unwrap();
    let boundary = "B0UNDARY";
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.jpg\"\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(&jpeg);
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
    let m = app.send(req).await.json();
    let sha = m["sha256"].as_str().unwrap().to_string();

    let before = variants::generated();
    let app = std::sync::Arc::new(app);
    let mut tasks = Vec::new();
    for _ in 0..12 {
        let app = app.clone();
        let path = format!("/media/{sha}/v/960.webp");
        tasks.push(tokio::spawn(async move {
            app.call(Method::GET, &path, None, None).await
        }));
    }
    let mut bodies = Vec::new();
    for t in tasks {
        let res = t.await.unwrap();
        assert_eq!(res.status, StatusCode::OK);
        bodies.push(res.body);
    }
    assert!(bodies.windows(2).all(|w| w[0] == w[1]));
    assert_eq!(
        variants::generated() - before,
        1,
        "generated more than once"
    );
    // No temp files left behind.
    let incoming = app.state.config.uploads_dir().join(".incoming");
    assert_eq!(std::fs::read_dir(incoming).unwrap().count(), 0);
}
