//! E13-09: the Postgres OAuth store passes the `oauth-as` storage conformance
//! harness (atomic takes and rotations under a real race, revocation barriers,
//! cascades, sweeping), and keeps no secret at rest.

mod common;

use cms_core::oauth::store::{MARK, PgStore, key};
use oauth_as::storage_conformance::StorageConformance;
use oauth_as::{
    AuthorizationCodeRecord, AuthorizationCodeState, ClientId, IssuedToken, RefreshTokenRecord,
    ScopeSet, Storage,
};
use std::time::{Duration, SystemTime};

async fn empty(pool: &sqlx::PgPool) -> PgStore {
    sqlx::query(
        "TRUNCATE oauth_clients, oauth_codes, oauth_access_tokens, oauth_refresh_tokens,
                  oauth_barriers",
    )
    .execute(pool)
    .await
    .unwrap();
    PgStore::new(pool.clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_postgres_store_passes_the_crates_conformance_harness() {
    let t = common::setup("oauth_store_conformance").await;
    let pool = t.state.pool.clone();
    let violations = StorageConformance::new(|| {
        let pool = pool.clone();
        async move { empty(&pool).await }
    })
    .with_spawn(|task| {
        tokio::spawn(task);
    })
    .run()
    .await;
    // A consumed code keeps references to what it minted, not the tokens
    // themselves, so its state reads back as those references (see the store
    // docs). Everything else must pass.
    let [only] = violations.as_slice() else {
        panic!("{violations:#?}");
    };
    assert_eq!(only.check, "round_trip/authorization_code");
    assert!(only.detail.starts_with("field state "), "{}", only.detail);
}

#[tokio::test]
async fn no_code_or_token_is_stored_in_plaintext() {
    let t = common::setup("oauth_store_plaintext").await;
    let store = empty(&t.state.pool).await;
    let at = "a1".repeat(32);
    let rt = "b2".repeat(32);
    let now = SystemTime::now();
    let mut token: IssuedToken = serde_json::from_value(serde_json::json!({
        "access_token": at, "client_id": "c", "subject": "u", "scope": "content:read",
        "resource": ["https://site.example/mcp"],
        "issued_at": now, "grant_established_at": now, "expires_at": now + Duration::from_secs(60),
        "family_id": "fam",
    }))
    .unwrap();
    assert!(store.put_token(token.clone()).await.unwrap().is_applied());
    let mut refresh = RefreshTokenRecord::new(
        rt.clone(),
        ClientId::new("c"),
        Some("u".into()),
        ScopeSet::parse("content:read").unwrap(),
        "fam",
    );
    refresh.grant_established_at = now;
    assert!(store.put_refresh_token(refresh).await.unwrap().is_applied());

    let dump: String = sqlx::query_scalar(
        "SELECT string_agg(x, ' ') FROM (
           SELECT token_hash || record::text AS x FROM oauth_access_tokens
           UNION ALL SELECT token_hash || record::text FROM oauth_refresh_tokens) d",
    )
    .fetch_one(&t.state.pool)
    .await
    .unwrap();
    assert!(!dump.contains(&at) && !dump.contains(&rt), "{dump}");
    assert!(dump.contains(&key(&at)));

    // Reads hand the secret back from the lookup, and a reference resolves.
    assert_eq!(
        store.get_token(&at).await.unwrap().unwrap().access_token,
        at
    );
    token.access_token = format!("{MARK}{}", key(&at));
    assert!(
        store
            .get_token(&token.access_token)
            .await
            .unwrap()
            .is_some()
    );
    store.delete_token(&token.access_token).await.unwrap();
    assert!(store.get_token(&at).await.unwrap().is_none());
    let reference = format!("{MARK}{}", key(&rt));
    let r = store.get_refresh_token(&reference).await.unwrap().unwrap();
    assert_eq!(r.family_id, "fam");

    // A consumed code remembers what it minted as references only.
    let code = "c3".repeat(32);
    let mut record: AuthorizationCodeRecord = serde_json::from_value(serde_json::json!({
        "code": code, "client_id": "c", "redirect_uri": "https://client.example/cb",
        "scope": "content:read", "subject": "u", "code_challenge": "x",
        "code_challenge_method": "S256", "resource": [], "issued_at": now,
        "expires_at": now + Duration::from_secs(60), "state": "Issued",
    }))
    .unwrap();
    store.put_authorization_code(record.clone()).await.unwrap();
    let issued = record.state.clone();
    record.state = AuthorizationCodeState::Consumed {
        access_token: Some(at.clone()),
        refresh_token: Some(rt.clone()),
    };
    assert!(
        store
            .compare_and_swap_authorization_code(&issued, record)
            .await
            .unwrap()
    );
    let stored: String = sqlx::query_scalar("SELECT code_hash || record::text FROM oauth_codes")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert!(
        !stored.contains(&code) && !stored.contains(&at) && !stored.contains(&rt),
        "{stored}"
    );
    let back = store.take_authorization_code(&code).await.unwrap().unwrap();
    assert_eq!(back.code, code);
    assert_eq!(
        back.state.minted(),
        Some((Some(&*format!("{MARK}{}", key(&at))), Some(&*reference)))
    );
}
