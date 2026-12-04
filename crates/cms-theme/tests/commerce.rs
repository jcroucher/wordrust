//! The storefront in both shipped themes (E16d): a product page's buy box,
//! then the cart, checkout and order pages, all with plain forms (no
//! script), and a cached product page that follows stock and prices.
#[path = "../../cms-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use cms_core::cache::Caches;
use cms_theme::ThemeRenderer;
use common::{Res, Session, TestApp, setup_with_renderer};
use serde_json::{Value, json};

async fn app(name: &str, theme: &str) -> TestApp {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../themes")
        .join(theme);
    let app = setup_with_renderer(name, Some(Arc::new(ThemeRenderer::load(&dir).unwrap()))).await;
    Caches::enable(&app.state);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.state.cache.active() {
        assert!(Instant::now() < deadline, "the cache listener didn't start");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    app
}

async fn ok(res: Res) -> Value {
    assert!(res.status.is_success(), "{} {}", res.status, res.text());
    res.json()
}

/// A tee in S and M (M on sale), GST, flat shipping in Australia. Payments
/// aren't set up, so a placed order waits on its page.
async fn store(t: &TestApp) -> (Session, Value, Value, Value) {
    let s = t.admin().await;
    let call = |m: Method, p: &'static str, b: Value| t.call(m, p, Some(&s), Some(b));
    ok(call(Method::PUT, "/api/v1/commerce/settings", json!({
        "enabled": true, "currency": "AUD", "decimals": 2, "prices_include_tax": false, "round_at_subtotal": false,
    })).await).await;
    ok(call(
        Method::POST,
        "/api/v1/commerce/tax-rates",
        json!({ "country": "AU", "rate": "10", "name": "GST" }),
    )
    .await)
    .await;
    ok(call(Method::POST, "/api/v1/commerce/shipping-zones", json!({
        "name": "Australia", "locations": [{ "code": "AU", "type": "country" }],
        "methods": [{ "id": "flat_rate:1", "title": "Flat rate", "kind": "flat", "cost": "10.00" }],
    })).await).await;
    let tee = ok(call(
        Method::POST,
        "/api/v1/objects/commerce.product",
        json!({
            "title": "Harbour tee", "kind": "variable", "status": "published", "body": null,
        }),
    )
    .await)
    .await;
    let v = |title: &str, sku: &str, price: i64, sale: Option<i64>| json!({ "title": title, "product": tee["id"], "sku": sku, "price": price, "sale_price": sale, "status": "published" });
    let small = ok(call(
        Method::POST,
        "/api/v1/objects/commerce.variant",
        v("S", "TEE-S", 2500, None),
    )
    .await)
    .await;
    let medium = ok(call(
        Method::POST,
        "/api/v1/objects/commerce.variant",
        v("M", "TEE-M", 2500, Some(2200)),
    )
    .await)
    .await;
    (s, tee, small, medium)
}

async fn post_form(t: &TestApp, path: &str, cookie: Option<&str>, form: &[(&str, &str)]) -> Res {
    let body: String = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(form)
        .finish();
    let mut req = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if let Some(c) = cookie {
        req = req.header(header::COOKIE, c);
    }
    t.send(req.body(Body::from(body)).unwrap()).await
}

async fn get(t: &TestApp, path: &str, cookie: Option<&str>) -> Res {
    let mut req = Request::builder().uri(path);
    if let Some(c) = cookie {
        req = req.header(header::COOKIE, c);
    }
    t.send(req.body(Body::empty()).unwrap()).await
}

fn value_of<'a>(html: &'a str, name: &str) -> &'a str {
    let at = html
        .find(&format!("name=\"{name}\" value=\""))
        .unwrap_or_else(|| panic!("no {name} in {html}"));
    let rest = &html[at + name.len() + 15..];
    &rest[..rest.find('"').unwrap()]
}

/// Every `for` names an element on the page, and no id repeats.
fn labels_are_wired(html: &str) {
    let ids: Vec<&str> = html
        .split(" id=\"")
        .skip(1)
        .map(|s| &s[..s.find('"').unwrap()])
        .collect();
    let mut seen = std::collections::BTreeSet::new();
    for id in &ids {
        assert!(seen.insert(*id), "the id {id} repeats");
    }
    for f in html
        .split(" for=\"")
        .skip(1)
        .map(|s| &s[..s.find('"').unwrap()])
    {
        assert!(ids.contains(&f), "a label points at {f}, which isn't there");
    }
}

async fn buy_without_script(theme: &str) {
    let t = app(&format!("shop_{theme}"), theme).await;
    let (admin, tee, small, medium) = store(&t).await;
    let page = get(&t, "/product/harbour-tee", None).await;
    assert_eq!(page.status, StatusCode::OK);
    let html = page.text();
    assert!(html.contains("<h1>Harbour tee</h1>"), "{html}");
    assert!(html.contains("S – 25.00 AUD"));
    assert!(html.contains("M – 22.00 AUD"), "the sale price");
    assert!(html.contains("<s><span class=\"visually-hidden\">was</span> 25.00</s>"));
    assert!(html.contains("action=\"/cart/add\""));
    labels_are_wired(&html);

    // Add to cart: a redirect to the cart, with the cart's cookie.
    let res = post_form(
        &t,
        "/cart/add",
        None,
        &[("variant", medium["id"].as_str().unwrap()), ("qty", "2")],
    )
    .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), "/cart");
    let set = res.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(
        set.contains("HttpOnly") && set.contains("SameSite=Lax"),
        "{set}"
    );
    let cookie = set.split(';').next().unwrap().to_string();
    let cart = get(&t, "/cart", Some(&cookie)).await;
    assert_eq!(cart.headers[header::CACHE_CONTROL], "no-store");
    let html = cart.text();
    assert!(html.contains("Harbour tee – M"), "{html}");
    assert!(html.contains("name=\"qty.") && html.contains(">Remove<"));
    assert!(
        html.contains("<dt>Total</dt><dd>44.00 AUD</dd>"),
        "no address yet, so no tax or shipping: {html}"
    );
    labels_are_wired(&html);

    // Only the pages that go on to pay may post there.
    let csp = |r: &Res| {
        r.headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .to_string()
    };
    assert!(csp(&cart).contains("form-action 'self';"), "{}", csp(&cart));
    let checkout = get(&t, "/checkout", Some(&cookie)).await;
    assert!(
        csp(&checkout).contains("form-action 'self' https://checkout.stripe.com;"),
        "{}",
        csp(&checkout)
    );
    // The checkout: the first try has no shipping chosen, so it comes back
    // with the address kept and the options for it.
    let html = checkout.text();
    assert!(html.contains("Enter your address and continue"), "{html}");
    labels_are_wired(&html);
    let address = [
        ("email", "ada@example.org"),
        ("name", "Ada"),
        ("line1", "1 Harbour St"),
        ("city", "Brisbane"),
        ("state", "QLD"),
        ("postcode", "4000"),
        ("country", "AU"),
    ];
    let mut form = address.to_vec();
    let expected = value_of(&html, "expected_total").to_string();
    form.push(("expected_total", &expected));
    let res = post_form(&t, "/checkout", Some(&cookie), &form).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let html = res.text();
    assert!(html.contains("role=\"alert\""), "{html}");
    assert!(
        html.contains("Flat rate – 10.00 AUD <span class=\"shop-note\">(total 59.40 AUD)</span>"),
        "{html}"
    );
    assert!(
        html.contains("value=\"1 Harbour St\""),
        "what was entered stays"
    );
    // Again, with shipping: what's confirmed is the total shown for it.
    let expected = value_of(&html, "expected_total.flat_rate:1").to_string();
    assert_eq!(expected, "5940");
    let page_total = value_of(&html, "expected_total").to_string();
    let mut form = address.to_vec();
    form.extend([
        ("shipping", "flat_rate:1"),
        ("expected_total", &page_total),
        ("expected_total.flat_rate:1", &expected),
    ]);
    let res = post_form(&t, "/checkout", Some(&cookie), &form).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.text());
    let order = res.location().to_string();
    assert!(
        order.starts_with("/order/") && order.ends_with("&payment_error=1"),
        "payments aren't set up: {order}"
    );
    let html = get(&t, &order, None).await.text();
    assert!(html.contains("Order 1001"), "{html}");
    assert!(html.contains("We couldn't start the payment"));
    assert!(html.contains("Pay 59.40 AUD"));
    labels_are_wired(&html);

    // The cached product page follows stock: the last S sells out.
    let small_id = small["id"].as_str().unwrap();
    assert!(
        !get(&t, "/product/harbour-tee", None)
            .await
            .text()
            .contains("(sold out)")
    );
    ok(t.call(
        Method::PUT,
        &format!("/api/v1/commerce/inventory/{small_id}"),
        Some(&admin),
        Some(json!({ "on_hand": 0 })),
    )
    .await)
    .await;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let html = get(&t, "/product/harbour-tee", None).await.text();
        if html.contains("S – 25.00 AUD (sold out)")
            || html.contains("S – 25.00 AUD <span class=\"shop-out\">(sold out)</span>")
        {
            assert!(
                html.contains(&format!("value=\"{small_id}\" required disabled")),
                "{html}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the cached page never noticed: {html}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = tee;
}

#[tokio::test]
async fn default_theme_sells_without_script() {
    buy_without_script("default").await;
}

#[tokio::test]
async fn ledger_theme_sells_without_script() {
    buy_without_script("ledger").await;
}

/// The checkout scenario's seed (scripts/perf/run.sh checkout): its carts
/// price and render, the update works, and a second seed changes nothing.
/// Timings here are a debug build through the in-process router: printed
/// for information, not checked [I]; the reference box checks DoD 9.5.
#[tokio::test]
async fn the_checkout_scenario_seed_renders() {
    let t = app("shop_perf_seed", "default").await;
    let variant = cms_core::perf::seed_store(&t.state, 3).await.unwrap();
    assert_eq!(
        cms_core::perf::seed_store(&t.state, 3).await.unwrap(),
        variant
    );
    let carts: i64 = sqlx::query_scalar("SELECT count(*) FROM commerce_carts")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(carts, 3);
    let cookie = format!("cms_cart={}", cms_core::perf::cart_token(1));
    let page = get(&t, "/checkout", Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    let html = page.text();
    assert!(html.contains("name=\"expected_total\""), "{html}");
    assert!(html.contains("Flat rate – 10.00 AUD"));
    let mut times = Vec::new();
    for path in ["/cart", "/checkout"] {
        for _ in 0..100 {
            let at = Instant::now();
            assert_eq!(get(&t, path, Some(&cookie)).await.status, StatusCode::OK);
            times.push(at.elapsed());
        }
    }
    for _ in 0..100 {
        let at = Instant::now();
        let res = post_form(
            &t,
            "/cart/update",
            Some(&cookie),
            &[(&format!("qty.{variant}") as &str, "2")],
        )
        .await;
        assert_eq!(res.status, StatusCode::SEE_OTHER);
        times.push(at.elapsed());
    }
    times.sort();
    println!(
        "cart, checkout and update, debug build, in-process: p50 {:?}, p95 {:?}",
        times[times.len() / 2],
        times[times.len() * 95 / 100]
    );
}
