//! `GET /api/v1/agent/status` (the final demo's step 14): what the admin's AI
//! panel shows, from what the builder records. No builder, a builder without
//! a provider, and a provider that stopped answering are each offline, with
//! the reason; a successful call puts it back online.

mod common;

use axum::http::{Method, StatusCode};
use cms_core::agent::status;
use cms_core::auth::Role;
use common::setup;

#[tokio::test]
async fn the_status_follows_what_the_builder_records() {
    let app = setup("agent_status").await;
    let admin = app.admin().await;
    let get = || async {
        let res = app
            .call(Method::GET, "/api/v1/agent/status", Some(&admin), None)
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        res.json()
    };

    let s = get().await;
    assert_eq!(
        (s["online"].as_bool(), s["reason"].as_str()),
        (Some(false), Some("no_builder"))
    );

    status::started(&app.state.pool, None).await.unwrap();
    assert_eq!(get().await["reason"], "no_provider");

    status::started(&app.state.pool, Some(("anthropic", "claude-opus-5-5")))
        .await
        .unwrap();
    let s = get().await;
    assert_eq!(s["online"], true);
    assert_eq!(s["provider"], "anthropic");

    status::failed(&app.state.pool, "transport: connection refused")
        .await
        .unwrap();
    let s = get().await;
    assert_eq!(s["reason"], "provider_failed");
    assert_eq!(s["error"], "transport: connection refused");
    // A heartbeat doesn't clear it; only an answer does.
    status::heartbeat(&app.state.pool).await.unwrap();
    assert_eq!(get().await["reason"], "provider_failed");
    status::reached(&app.state.pool).await.unwrap();
    assert_eq!(get().await["online"], true);

    // A restart with a new configuration forgets the old failure.
    status::failed(&app.state.pool, "HTTP 401: invalid key")
        .await
        .unwrap();
    status::started(&app.state.pool, Some(("anthropic", "claude-opus-5-5")))
        .await
        .unwrap();
    assert_eq!(get().await["online"], true);

    // Editors see it (they see change requests); others don't.
    app.user("ed@example.com", Role::Editor).await;
    let ed = app.login("ed@example.com").await;
    let res = app
        .call(Method::GET, "/api/v1/agent/status", Some(&ed), None)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let res = app
        .call(Method::GET, "/api/v1/agent/status", None, None)
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
}
