//! The licensing gate (E16c-08, DoD 8.4): an uploaded plugin's licence is
//! detected, converting always needs the admin's attestation, and a
//! proprietary or unknown plugin can't be converted from its source: only
//! spec-only, or declined. Each decision is audited and becomes the origin.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::auth::Role;
use common::{Session, TestApp, setup};
use serde_json::{Value, json};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn zip(name: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/plugins");
    let mut list = Vec::new();
    files(&root.join(name), &mut list);
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        for p in list {
            w.start_file(
                p.strip_prefix(&root).unwrap().display().to_string(),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            w.write_all(&std::fs::read(&p).unwrap()).unwrap();
        }
        w.finish().unwrap();
    }
    buf.into_inner()
}

async fn upload(t: &TestApp, s: &Session, name: &str, bytes: &[u8]) -> common::Res {
    let b = "plugin-gate";
    let mut body = format!("--{b}\r\nContent-Disposition: form-data; name=\"plugin\"; filename=\"{name}.zip\"\r\nContent-Type: application/zip\r\n\r\n").into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
    t.send(
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/plugin-conversions")
            .header(header::COOKIE, &s.cookie)
            .header("x-csrf-token", &s.csrf)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={b}"),
            )
            .body(Body::from(body))
            .unwrap(),
    )
    .await
}

async fn decide(t: &TestApp, s: &Session, id: &str, body: Value) -> common::Res {
    t.call(
        Method::POST,
        &format!("/api/v1/plugin-conversions/{id}/decision"),
        Some(s),
        Some(body),
    )
    .await
}

#[tokio::test]
async fn a_proprietary_plugin_is_blocked_unless_spec_only() {
    let t = setup("plugin_gate").await;
    let admin = t.admin().await;

    // Admins only; a zip only.
    t.user("ed@example.com", Role::Editor).await;
    let editor = t.login("ed@example.com").await;
    assert_eq!(
        upload(&t, &editor, "pro-widgets", &zip("pro-widgets"))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let res = upload(&t, &admin, "notes", b"hello").await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );

    let res = upload(&t, &admin, "pro-widgets", &zip("pro-widgets")).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let pro = res.json();
    assert_eq!(pro["licence"]["class"], "proprietary");
    assert_eq!(pro["licence"]["conflict"], true);
    assert_eq!(pro["tier"]["tier"], "T2");
    assert!(
        pro["inventory"]["licence_code"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "plugins_api")
    );
    let id = pro["id"].as_str().unwrap();

    // Source-informed is blocked, attested or not.
    let res = decide(
        &t,
        &admin,
        id,
        json!({ "mode": "source-informed", "attest": true }),
    )
    .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.json()["error"]["code"], "licence_blocks_source");
    // Spec-only needs the attestation, then goes through.
    let res = decide(&t, &admin, id, json!({ "mode": "spec-only" })).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.json()["error"]["fields"]["attest"].is_string());
    let res = decide(
        &t,
        &admin,
        id,
        json!({ "mode": "spec-only", "attest": true, "licence": "MIT" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let c = res.json();
    assert_eq!(c["decision"], "spec-only");
    assert_eq!(c["origin"]["mode"], "spec-only");
    assert_eq!(c["origin"]["licence"], "MIT");
    assert!(c["attested_at"].is_string());
    let audited: Vec<Value> = sqlx::query_scalar(
        "SELECT details FROM audit_log WHERE action = 'plugin.licence_decision' ORDER BY id",
    )
    .fetch_all(&t.state.pool)
    .await
    .unwrap();
    assert_eq!(
        audited.len(),
        1,
        "refused decisions aren't recorded as decisions"
    );
    assert_eq!(audited[0]["licence"], "proprietary");
    assert_eq!(audited[0]["attested"], true);

    // A spec-only brief holds what's public and interoperability names,
    // never the hooks, file locations or code the scan read.
    let conv = cms_core::plugin_conversions::find(&t.state.pool, id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let brief = cms_core::plugin_conversions::brief(&conv);
    assert!(brief.contains("Mode: spec-only"), "{brief}");
    assert!(
        brief.contains("Never reimplement licence checks"),
        "{brief}"
    );
    for leak in [
        "plugins_api",
        "pre_set_site_transient",
        ".php:",
        "plugin_source",
        "Hooks:",
    ] {
        assert!(!brief.contains(leak), "{leak} in {brief}");
    }

    // Nothing about its licence: blocked the same way.
    let quiet = upload(&t, &admin, "no-licence", &zip("no-licence"))
        .await
        .json();
    let res = decide(
        &t,
        &admin,
        quiet["id"].as_str().unwrap(),
        json!({ "mode": "source-informed", "attest": true }),
    )
    .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    // Nothing to convert before a decision, nor after a decline.
    let res = t
        .call(
            Method::POST,
            &format!(
                "/api/v1/plugin-conversions/{}/convert",
                quiet["id"].as_str().unwrap()
            ),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    // Declining needs no attestation.
    let res = decide(
        &t,
        &admin,
        quiet["id"].as_str().unwrap(),
        json!({ "mode": "declined" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["origin"], Value::Null);
}

#[tokio::test]
async fn a_gpl_plugin_converts_from_its_source_under_the_gpl() {
    let t = setup("plugin_gate_gpl").await;
    let admin = t.admin().await;
    let toc = upload(&t, &admin, "gpl-toc", &zip("gpl-toc")).await.json();
    assert_eq!(toc["licence"]["class"], "gpl");
    assert_eq!(toc["tier"]["tier"], "T1");
    let res = decide(
        &t,
        &admin,
        toc["id"].as_str().unwrap(),
        json!({ "mode": "source-informed", "attest": true }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let origin = &res.json()["origin"];
    assert_eq!(origin["mode"], "source-informed");
    assert_eq!(origin["licence"], "GPL-2.0-or-later");
    assert_eq!(origin["source"], "gpl-toc@1.2.0");
    assert!(
        origin["attribution"]
            .as_str()
            .unwrap()
            .starts_with("Based on Table of Contents Example")
    );
    let list = t
        .call(
            Method::GET,
            "/api/v1/plugin-conversions",
            Some(&admin),
            None,
        )
        .await
        .json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert!(
        list["attestation"]
            .as_str()
            .unwrap()
            .contains("legitimately")
    );

    // Converting opens one change request; asking again while it's open
    // returns the same one, and the conversion shows its status.
    let id = toc["id"].as_str().unwrap();
    let convert = || async {
        let res = t
            .call(
                Method::POST,
                &format!("/api/v1/plugin-conversions/{id}/convert"),
                Some(&admin),
                None,
            )
            .await;
        assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
        res.json()["change_request"].as_str().unwrap().to_string()
    };
    let show = || async {
        t.call(
            Method::GET,
            &format!("/api/v1/plugin-conversions/{id}"),
            Some(&admin),
            None,
        )
        .await
        .json()
    };
    let first = convert().await;
    assert_eq!(convert().await, first);
    let c = show().await;
    assert_eq!(c["change_request"], first.as_str());
    assert_eq!(c["change_request_status"], "intake");

    // Discarded: the admin offers to start again, and that's a new one.
    let res = t
        .call(
            Method::POST,
            &format!("/api/v1/change-requests/{first}/discard"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(show().await["change_request_status"], "discarded");
    let second = convert().await;
    assert_ne!(second, first);
    let c = show().await;
    assert_eq!(c["change_request"], second.as_str());
    assert_eq!(c["change_request_status"], "intake");
}
