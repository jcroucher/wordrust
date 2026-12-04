//! The WooCommerce importer (E16d-05, M9 DoD 9.3) on the fixture store in
//! both order storages: HPOS and legacy posts. Every order matches what
//! WooCommerce recorded (`fixtures/woo-store/orders-<mode>.json`), nothing
//! is repriced, the catalogue can be bought from, and a second run changes
//! nothing.

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_commerce::money::Money;
use common::{Res, Session, TestApp, setup};
use serde_json::{Value, json};

fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../fixtures/woo-store/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

async fn import(t: &TestApp, s: &Session, dump: &[u8], query: &str) -> Res {
    t.send(
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/commerce/import/woocommerce{query}"))
            .header(header::COOKIE, &s.cookie)
            .header("x-csrf-token", &s.csrf)
            .header(header::CONTENT_TYPE, "application/sql")
            .body(Body::from(dump.to_vec()))
            .unwrap(),
    )
    .await
}

/// status, subtotal, discount, shipping, tax, total, refunded, lines, tax
/// lines, discount lines, email, customer.
type OrderRow = (
    String,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    Value,
    Value,
    Value,
    String,
    Option<uuid::Uuid>,
);

fn cents(v: &Value) -> i64 {
    Money::parse(v.as_str().unwrap(), 2).unwrap().0
}

async fn imports_as_recorded(mode: &str) {
    let t = setup(&format!("woo_{mode}")).await;
    let s = t.admin().await;
    let dump = fixture(&format!("store-{mode}.sql"));
    let expected: Vec<Value> =
        serde_json::from_slice(&fixture(&format!("orders-{mode}.json"))).unwrap();

    // A dry run says what's there and writes nothing.
    let dry = import(&t, &s, &dump, "?dry_run=1").await;
    assert_eq!(dry.status, StatusCode::OK, "{}", dry.text());
    let dry = dry.json();
    assert_eq!(
        (dry["storage"].as_str(), dry["orders"].as_u64()),
        (Some(mode), Some(12))
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM commerce_orders")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);

    let res = import(&t, &s, &dump, "").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let r = res.json();
    assert_eq!(r["storage"], mode);
    assert_eq!(
        (
            r["products"].as_u64(),
            r["variants"].as_u64(),
            r["orders"].as_u64(),
            r["coupons"].as_u64(),
            r["tax_rates"].as_u64(),
            r["zones"].as_u64()
        ),
        (Some(6), Some(8), Some(12), Some(6), Some(5), Some(3)),
        "{r:#}"
    );
    // Ada and Grace are registered; Kiri ordered as a guest. A guest order
    // with a registered customer's email is theirs.
    assert_eq!(r["customers"], 3);
    let items = r["items"].as_array().unwrap();
    assert!(
        !items
            .iter()
            .any(|i| i["detail"].as_str().unwrap().contains("come to")),
        "every order adds up: {items:#?}"
    );
    // Legacy storage still has the HPOS mirror WooCommerce keeps: same count, no drift.
    assert!(
        !items.iter().any(|i| i["source"] == "order storage"),
        "{items:#?}"
    );

    for e in &expected {
        let origin = format!("woocommerce:{}", e["id"]);
        let o: OrderRow = sqlx::query_as(
            "SELECT status, subtotal, discount_total, shipping_total, tax_total, total, refunded_total, lines, tax_lines,
                    discount_lines, email, customer_id FROM commerce_orders WHERE origin = $1",
        )
        .bind(&origin)
        .fetch_one(&t.state.pool)
        .await
        .unwrap_or_else(|err| panic!("{origin}: {err}"));
        let status = match (
            e["status"].as_str().unwrap(),
            cents(&e["refunded"]),
            cents(&e["total"]),
        ) {
            ("refunded", _, _) => "refunded",
            ("completed", r, t) if r > 0 && r < t => "partially_refunded",
            ("completed", _, _) => "fulfilled",
            ("processing", _, _) => "paid",
            ("on-hold", _, _) => "awaiting_payment",
            (other, _, _) => other,
        };
        assert_eq!(o.0, status, "{origin}");
        assert_eq!(o.1, cents(&e["subtotal"]), "{origin} subtotal");
        assert_eq!(o.2, cents(&e["discount_total"]), "{origin} discount");
        assert_eq!(o.3, cents(&e["shipping_total"]), "{origin} shipping");
        assert_eq!(o.4, cents(&e["total_tax"]), "{origin} tax");
        assert_eq!(o.5, cents(&e["total"]), "{origin} total");
        assert_eq!(o.6, cents(&e["refunded"]), "{origin} refunded");
        let lines = o.7.as_array().unwrap();
        let want = e["lines"].as_array().unwrap();
        assert_eq!(lines.len(), want.len(), "{origin} lines");
        for (l, w) in lines.iter().zip(want) {
            assert_eq!(
                (l["sku"].clone(), l["qty"].as_i64()),
                (w["sku"].clone(), w["qty"].as_i64()),
                "{origin}"
            );
            assert_eq!(
                (l["total"].as_i64(), l["tax"].as_i64()),
                (Some(cents(&w["total"])), Some(cents(&w["tax"]))),
                "{origin}"
            );
            assert!(
                l["variant"].is_string(),
                "{origin}: the line points at its imported variant"
            );
        }
        let taxes: serde_json::Map<String, Value> =
            o.8.as_array()
                .unwrap()
                .iter()
                .map(|t| {
                    (
                        t["rate_id"].to_string(),
                        json!(Money(t["amount"].as_i64().unwrap()).format(2)),
                    )
                })
                .collect();
        let want_taxes = e["taxes"].as_object().cloned().unwrap_or_default();
        assert_eq!(taxes, want_taxes, "{origin} tax lines");
        let codes: Vec<&str> =
            o.9.as_array()
                .unwrap()
                .iter()
                .map(|d| d["code"].as_str().unwrap())
                .collect();
        let want_codes: Vec<&str> = e["coupons"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect();
        assert_eq!(codes, want_codes, "{origin} coupons");
        assert_eq!(o.10, e["email"].as_str().unwrap(), "{origin} email");
        assert!(o.11.is_some(), "{origin} has its customer");
    }

    // Refunds are events on their orders, as recorded.
    let refunds: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commerce_order_events WHERE kind = 'refunded'")
            .fetch_one(&t.state.pool)
            .await
            .unwrap();
    assert_eq!(refunds, 2);
    // Stock and coupons came over too; restricted coupons would be off.
    let on: Vec<String> =
        sqlx::query_scalar("SELECT code FROM commerce_coupons WHERE enabled ORDER BY code")
            .fetch_all(&t.state.pool)
            .await
            .unwrap();
    assert_eq!(
        on,
        [
            "cart5",
            "freeship",
            "line2",
            "pct10",
            "pct15nosale",
            "solo20"
        ]
    );

    // The imported catalogue sells, at WooCommerce's prices.
    let res = t.call(Method::PUT, "/api/v1/commerce/settings", Some(&s), Some(json!({
        "enabled": true, "currency": "AUD", "decimals": 2, "prices_include_tax": false, "round_at_subtotal": false,
    }))).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let tee_m: String =
        sqlx::query_scalar("SELECT id::text FROM obj_commerce_variant WHERE sku = 'TEE-M'")
            .fetch_one(&t.state.pool)
            .await
            .unwrap();
    let body: String = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([("variant", tee_m.as_str()), ("qty", "2")])
        .finish();
    let res = t
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/cart/add")
                .header(header::ACCEPT, "application/json")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap(),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(
        res.json()["lines"][0]["unit_price"],
        "22.00",
        "the sale price"
    );
    assert_eq!(res.json()["lines"][0]["title"], "Harbour tee – M");

    // Again: nothing new.
    let res = import(&t, &s, &dump, "").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let again = res.json();
    assert_eq!(
        (
            again["orders"].as_u64(),
            again["products"].as_u64(),
            again["variants"].as_u64()
        ),
        (Some(0), Some(0), Some(0)),
        "{again:#}"
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM commerce_orders")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(n, 12);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM obj_commerce_variant")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(n, 8);
}

#[tokio::test]
async fn hpos_orders_import_as_recorded() {
    imports_as_recorded("hpos").await;
}

#[tokio::test]
async fn legacy_orders_import_as_recorded() {
    imports_as_recorded("legacy").await;
}

#[tokio::test]
async fn only_admins_import_and_a_dump_without_a_store_is_refused() {
    let t = setup("woo_refused").await;
    t.user("ed@example.com", cms_core::auth::Role::Editor).await;
    let ed = t.login("ed@example.com").await;
    assert_eq!(
        import(&t, &ed, &fixture("store-hpos.sql"), "").await.status,
        StatusCode::FORBIDDEN
    );
    let admin = t.admin().await;
    let plain = std::fs::read(format!(
        "{}/../../fixtures/wp-plugins/site.sql",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let res = import(&t, &admin, &plain, "").await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.text());
    assert!(res.text().contains("no WooCommerce store"));
    let res = import(&t, &admin, b"not sql at all", "").await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
}
