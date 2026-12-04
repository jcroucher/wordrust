//! Module HTTP egress (E11-10) through the real host: the `hostile` fixture's
//! `fetch` command against a local server. `egress.test` stands in for an
//! allowed host: it resolves to 127.0.0.1 (`resolve`) and, where a test says
//! so, may (`private_hosts`), as development configures it.

mod common;

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use cms_core::extension::Outcome;
use cms_host::LoadedModule;
use common::*;
use serde_json::{Value, json};

async fn server() -> u16 {
    let app = Router::new()
        .route(
            "/ok",
            get(|headers: HeaderMap| async move {
                let h = |k: &str| {
                    headers
                        .get(k)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("-")
                        .to_string()
                };
                format!(
                    "host={} probe={} auth={}",
                    h("host"),
                    h("x-probe"),
                    h("authorization")
                )
            }),
        )
        .route(
            "/redirect",
            get(|| async {
                (
                    StatusCode::FOUND,
                    [("location", "http://169.254.169.254/latest/meta-data")],
                )
                    .into_response()
            }),
        )
        .route("/big", get(|| async { "x".repeat(2 * 1024 * 1024) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

/// The hostile fixture, allowed to reach `egress.test:<port>` only.
fn runtime_for(port: u16) -> cms_host::WasmRuntime {
    let text =
        manifest_text("hostile").replace("http:egress.test", &format!("http:egress.test:{port}"));
    let manifest = cms_core::extension::Manifest::parse(&text).unwrap();
    let mut rt = cms_host::WasmRuntime::new(&Default::default(), "test-release").unwrap();
    rt.add(LoadedModule::load(rt.engine(), manifest, &wasm("hostile"), None).unwrap())
        .unwrap();
    rt
}

fn loopback(c: &mut cms_core::Config) {
    c.egress.resolve = [("egress.test".to_string(), "127.0.0.1".parse().unwrap())].into();
}

async fn fetch(
    rt: &cms_host::WasmRuntime,
    site: &Site,
    input: Value,
) -> Result<Value, (String, String)> {
    match command(rt, &site.state, "hostile", "hostile.fetch@1", input, None).await {
        Outcome::Ok(bytes) => Ok(decode(&bytes)),
        Outcome::GuestError { code, message } => Err((code, message)),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_module_reaches_only_its_declared_hosts() {
    let port = server().await;
    let site = site_with("egress", |c| {
        loopback(c);
        c.egress.private_hosts = vec!["egress.test".into()];
    })
    .await;
    let rt = runtime_for(port);
    let base = format!("http://egress.test:{port}");

    // Allowed: the request arrives with the real host header, not the module's.
    let out = fetch(&rt, &site, json!({ "url": format!("{base}/ok") }))
        .await
        .unwrap();
    assert_eq!(out["status"], 200);
    assert_eq!(
        out["body"],
        format!("host=egress.test:{port} probe=1 auth=-")
    );

    // A secret the module declares is added for it; it never sees the value.
    let master = cms_core::secrets::master_key(&site.state.config.data_root()).unwrap();
    let key = "module.hostile.api_token";
    cms_core::settings::set(
        &site.state.pool,
        key,
        &json!({ "sealed": cms_core::secrets::seal(&master, key, b"tok-123") }),
    )
    .await
    .unwrap();
    let out = fetch(
        &rt,
        &site,
        json!({ "url": format!("{base}/ok"), "secret": "api_token" }),
    )
    .await
    .unwrap();
    assert!(
        out["body"]
            .as_str()
            .unwrap()
            .ends_with("auth=Bearer tok-123"),
        "{out}"
    );
    let (code, _) = fetch(
        &rt,
        &site,
        json!({ "url": format!("{base}/ok"), "secret": "other" }),
    )
    .await
    .unwrap_err();
    assert_eq!(code, "forbidden");

    // Another port, another host, an address: none declared.
    for url in [
        "http://egress.test:1/ok".to_string(),
        format!("http://127.0.0.1:{port}/ok"),
        "https://example.com/".to_string(),
        "http://169.254.169.254/latest/meta-data".to_string(),
    ] {
        let (code, message) = fetch(&rt, &site, json!({ "url": url })).await.unwrap_err();
        assert_eq!(code, "egress_denied", "{url}");
        assert!(
            message.contains("isn't in this module's http capabilities"),
            "{url}: {message}"
        );
    }

    // A redirect isn't followed: the module sees it.
    let out = fetch(&rt, &site, json!({ "url": format!("{base}/redirect") }))
        .await
        .unwrap();
    assert_eq!(out["status"], 302);
    assert_eq!(out["location"], "http://169.254.169.254/latest/meta-data");

    // Responses are capped.
    let (code, _) = fetch(&rt, &site, json!({ "url": format!("{base}/big") }))
        .await
        .unwrap_err();
    assert_eq!(code, "response_too_large");
}

#[tokio::test]
async fn private_addresses_need_the_development_exemption() {
    let port = server().await;
    // `egress.test` resolves to loopback here, but isn't exempted.
    let site = site_with("egress_private", loopback).await;
    let rt = runtime_for(port);
    let (code, message) = fetch(
        &rt,
        &site,
        json!({ "url": format!("http://egress.test:{port}/ok") }),
    )
    .await
    .unwrap_err();
    assert_eq!(code, "egress_denied");
    assert!(message.contains("only https"), "{message}");
    let (code, message) = fetch(
        &rt,
        &site,
        json!({ "url": format!("https://egress.test:{port}/ok") }),
    )
    .await
    .unwrap_err();
    assert_eq!(code, "egress_denied");
    assert!(message.contains("isn't a public address"), "{message}");
}
