//! Commerce (E16d, M9): a variant bought through the cart and checkout,
//! paid on a stand-in Stripe, confirmed by a signed webhook that is
//! idempotent under replay; stock that two checkouts can't oversell;
//! repricing at placement; refunds, cancellation and unpaid orders lapsing;
//! and who may do what in the admin API.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use cms_core::auth::Role;
use cms_core::jobs::worker::{Worker, WorkerConfig};
use common::{Res, Session, TestApp, setup_with_config};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use uuid::Uuid;

const WHSEC: &str = "whsec_test_secret";

// ---- A stand-in for Stripe's API ----------------------------------------------

#[derive(Default)]
struct Fake {
    /// By id: the session.
    sessions: BTreeMap<String, Value>,
    /// Idempotency key → session id.
    keys: BTreeMap<String, String>,
    refunds: Vec<Value>,
    auth: Vec<String>,
}

type Shared = Arc<Mutex<Fake>>;

async fn create_session(State(f): State<Shared>, headers: HeaderMap, body: String) -> Json<Value> {
    let form: BTreeMap<String, String> = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    let mut f = f.lock().unwrap();
    f.auth
        .push(headers[header::AUTHORIZATION].to_str().unwrap().to_string());
    let key = headers["idempotency-key"].to_str().unwrap().to_string();
    if let Some(id) = f.keys.get(&key).cloned() {
        return Json(f.sessions[&id].clone());
    }
    let n = f.sessions.len() + 1;
    let id = format!("cs_test_{n}");
    let s = json!({
        "id": id, "url": format!("https://checkout.stripe.test/{id}"), "payment_status": "unpaid",
        "amount_total": form["line_items[0][price_data][unit_amount]"].parse::<i64>().unwrap(),
        "currency": form["line_items[0][price_data][currency]"], "payment_intent": format!("pi_test_{n}"),
        "metadata": { "order": form["metadata[order]"] }, "success_url": form["success_url"],
    });
    f.keys.insert(key, id.clone());
    f.sessions.insert(id, s.clone());
    Json(s)
}

async fn get_session(State(f): State<Shared>, Path(id): Path<String>) -> Json<Value> {
    Json(f.lock().unwrap().sessions[&id].clone())
}

async fn refund(State(f): State<Shared>, body: String) -> Json<Value> {
    let form: BTreeMap<String, String> = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    let mut f = f.lock().unwrap();
    let r = json!({ "id": format!("re_{}", f.refunds.len() + 1), "amount": form["amount"], "payment_intent": form["payment_intent"] });
    f.refunds.push(r.clone());
    Json(r)
}

async fn fake_stripe() -> (String, Shared) {
    let shared: Shared = Arc::default();
    let app = Router::new()
        .route("/v1/checkout/sessions", post(create_session))
        .route("/v1/checkout/sessions/{id}", get(get_session))
        .route("/v1/refunds", post(refund))
        .with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), shared)
}

// ---- The store ------------------------------------------------------------------

struct Store {
    t: TestApp,
    admin: Session,
    stripe: Shared,
    small: String,
    medium: String,
    mug: String,
}

async fn object(t: &TestApp, s: &Session, type_id: &str, body: Value) -> Value {
    let res = t
        .call(
            Method::POST,
            &format!("/api/v1/objects/{type_id}"),
            Some(s),
            Some(body),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    res.json()
}

async fn api(t: &TestApp, s: &Session, method: Method, path: &str, body: Option<Value>) -> Res {
    t.call(method, &format!("/api/v1/commerce/{path}"), Some(s), body)
        .await
}

/// An Australian store: GST 10% (shipping too), flat 10.00 shipping and free
/// over 100.00; a tee in S and M (M on sale), a mug.
async fn store(name: &str) -> Store {
    let (url, stripe) = fake_stripe().await;
    let t = setup_with_config(name, |c| c.stripe_api = url).await;
    let admin = t.admin().await;
    let ok = |r: &Res| assert!(r.status.is_success(), "{} {}", r.status, r.text());
    ok(&api(
        &t,
        &admin,
        Method::PUT,
        "settings",
        Some(json!({
            "enabled": true, "currency": "AUD", "decimals": 2, "prices_include_tax": false,
            "round_at_subtotal": false, "notify_email": "shop@example.org",
        })),
    )
    .await);
    ok(&api(
        &t,
        &admin,
        Method::POST,
        "tax-rates",
        Some(json!({ "country": "AU", "rate": "10", "name": "GST" })),
    )
    .await);
    ok(&api(&t, &admin, Method::POST, "shipping-zones", Some(json!({
        "name": "Australia", "locations": [{ "code": "AU", "type": "country" }],
        "methods": [
            { "id": "flat_rate:1", "title": "Flat rate", "kind": "flat", "cost": "10.00" },
            { "id": "free_shipping:2", "title": "Free shipping", "kind": "free", "requires": "min_amount", "min_amount": "100.00" },
        ],
    }))).await);
    ok(&api(
        &t,
        &admin,
        Method::POST,
        "coupons",
        Some(json!({ "code": "TEN", "kind": "percent", "amount": "10" })),
    )
    .await);
    t.step_up(&admin).await;
    ok(&api(
        &t,
        &admin,
        Method::PUT,
        "payments",
        Some(json!({ "secret_key": "sk_test_abc", "webhook_secret": WHSEC })),
    )
    .await);

    let tee = object(
        &t,
        &admin,
        "commerce.product",
        json!({ "title": "Harbour tee", "kind": "variable", "status": "published" }),
    )
    .await;
    let variant = |title: &str, sku: &str, price: i64, sale: Option<i64>| json!({ "title": title, "product": tee["id"], "sku": sku, "price": price, "sale_price": sale, "status": "published" });
    let small = object(
        &t,
        &admin,
        "commerce.variant",
        variant("S", "TEE-S", 2500, None),
    )
    .await;
    let medium = object(
        &t,
        &admin,
        "commerce.variant",
        variant("M", "TEE-M", 2500, Some(2200)),
    )
    .await;
    let mug = object(
        &t,
        &admin,
        "commerce.product",
        json!({ "title": "Harbour mug", "status": "published" }),
    )
    .await;
    let mug = object(&t, &admin, "commerce.variant", json!({ "title": "Harbour mug", "product": mug["id"], "sku": "MUG", "price": 1995, "status": "published" })).await;
    let id = |v: &Value| v["id"].as_str().unwrap().to_string();
    Store {
        small: id(&small),
        medium: id(&medium),
        mug: id(&mug),
        t,
        admin,
        stripe,
    }
}

/// A shopper: their cart cookie, and JSON answers.
#[derive(Default, Clone)]
struct Shopper {
    cookie: Option<String>,
}

impl Shopper {
    async fn send(
        &mut self,
        t: &TestApp,
        method: Method,
        path: &str,
        form: &[(&str, &str)],
    ) -> Res {
        let body: String = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::ACCEPT, "application/json")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        if let Some(c) = &self.cookie {
            req = req.header(header::COOKIE, c);
        }
        let res = t.send(req.body(Body::from(body)).unwrap()).await;
        if let Some(v) = res.headers.get(header::SET_COOKIE) {
            let c = v.to_str().unwrap().split(';').next().unwrap().to_string();
            self.cookie = (!c.ends_with('=')).then_some(c);
        }
        res
    }

    async fn post(&mut self, t: &TestApp, path: &str, form: &[(&str, &str)]) -> Res {
        self.send(t, Method::POST, path, form).await
    }

    async fn cart(&mut self, t: &TestApp) -> Value {
        let res = self.send(t, Method::GET, "/cart", &[]).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        res.json()
    }
}

const ADDRESS: &[(&str, &str)] = &[
    ("email", "Ada@Example.org"),
    ("name", "Ada Lovelace"),
    ("line1", "1 Harbour St"),
    ("city", "Brisbane"),
    ("state", "QLD"),
    ("postcode", "4000"),
    ("country", "AU"),
];

fn signed(body: &str) -> String {
    let t = chrono::Utc::now().timestamp();
    let mut mac = Hmac::<Sha256>::new_from_slice(WHSEC.as_bytes()).unwrap();
    mac.update(format!("{t}.{body}").as_bytes());
    format!("t={t},v1={}", hex::encode(mac.finalize().into_bytes()))
}

async fn webhook(t: &TestApp, body: &str, signature: &str) -> Res {
    t.send(
        Request::builder()
            .method(Method::POST)
            .uri("/commerce/webhooks/stripe")
            .header("stripe-signature", signature)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
}

/// Stripe saying the session was paid (and the stand-in agreeing).
fn paid_event(st: &Store, event: &str, session: &str, amount: Option<i64>) -> String {
    let mut f = st.stripe.lock().unwrap();
    let s = f.sessions.get_mut(session).unwrap();
    s["payment_status"] = json!("paid");
    let mut obj = s.clone();
    if let Some(a) = amount {
        obj["amount_total"] = json!(a);
    }
    json!({ "id": event, "type": "checkout.session.completed", "data": { "object": obj } })
        .to_string()
}

async fn run_jobs(t: &TestApp) {
    let worker = Worker::new(
        t.state.clone(),
        WorkerConfig {
            retry_base: Duration::ZERO,
            poll_interval: Duration::from_millis(5),
            ..WorkerConfig::default()
        },
    );
    for _ in 0..6 {
        worker.tick().await.unwrap();
    }
}

async fn order_row(t: &TestApp, id: &str) -> (String, i64, Option<String>) {
    sqlx::query_as("SELECT status, total, payment_ref FROM commerce_orders WHERE id = $1::uuid")
        .bind(id)
        .fetch_one(&t.state.pool)
        .await
        .unwrap()
}

async fn count(t: &TestApp, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .fetch_one(&t.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_variant_is_bought_paid_for_and_confirmed_once() {
    let st = store("commerce_buy").await;
    let t = &st.t;
    let mut ada = Shopper::default();
    // Two of the tee in M (on sale at 22.00).
    let res = ada
        .post(t, "/cart/add", &[("variant", &st.medium), ("qty", "2")])
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert!(ada.cookie.is_some(), "the cart cookie is set");
    let c = res.json();
    assert_eq!(c["lines"][0]["title"], "Harbour tee – M");
    assert_eq!(c["lines"][0]["unit_price"], "22.00");
    assert_eq!(c["subtotal"], "44.00");
    assert_eq!(c["ready"], false, "nowhere to send it yet");
    // Where to: shipping and tax appear.
    let c = ada
        .post(
            t,
            "/cart/address",
            &[("country", "au"), ("state", "qld"), ("postcode", "4000")],
        )
        .await
        .json();
    assert_eq!(
        c["shipping_rates"],
        json!([{ "id": "flat_rate:1", "title": "Flat rate", "cost": "10.00", "total": "59.40", "total_minor": 5940 }])
    );
    let c = ada
        .post(t, "/cart/shipping", &[("rate", "flat_rate:1")])
        .await
        .json();
    // 44.00 + 10.00 shipping, 10% GST on both.
    assert_eq!(
        (c["tax"].as_str(), c["total"].as_str(), c["ready"].as_bool()),
        (Some("5.40"), Some("59.40"), Some(true))
    );

    // A stale total is refused, and nothing is placed.
    let mut form = ADDRESS.to_vec();
    form.extend([("shipping", "flat_rate:1"), ("expected_total", "5000")]);
    let res = ada.post(t, "/checkout", &form).await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
    assert!(res.json()["error"].as_str().unwrap().contains("59.40"));
    assert_eq!(count(t, "SELECT count(*) FROM commerce_orders").await, 0);

    // Placed: on to Stripe for the exact total.
    let mut form = ADDRESS.to_vec();
    form.extend([("shipping", "flat_rate:1"), ("expected_total", "5940")]);
    let res = ada.post(t, "/checkout", &form).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let placed = res.json();
    assert_eq!(placed["pay"], "https://checkout.stripe.test/cs_test_1");
    assert!(ada.cookie.is_none(), "the cart is done with");
    let order = placed["order"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        order_row(t, &order).await,
        ("awaiting_payment".into(), 5940, Some("cs_test_1".into()))
    );
    {
        let f = st.stripe.lock().unwrap();
        assert_eq!(f.sessions["cs_test_1"]["amount_total"], 5940);
        assert_eq!(f.sessions["cs_test_1"]["currency"], "aud");
        assert_eq!(f.auth[0], "Bearer sk_test_abc");
    }
    let customer: String = sqlx::query_scalar("SELECT email FROM commerce_customers")
        .fetch_one(&t.state.pool)
        .await
        .unwrap();
    assert_eq!(customer, "ada@example.org");

    // A forged notice is turned away.
    let body = paid_event(&st, "evt_1", "cs_test_1", None);
    assert_eq!(
        webhook(t, &body, "t=1,v1=00").await.status,
        StatusCode::BAD_REQUEST
    );
    // Stripe's, signed: stored, processed by the worker.
    let res = webhook(t, &body, &signed(&body)).await;
    assert_eq!(
        (res.status, res.json()["duplicate"].as_bool()),
        (StatusCode::OK, Some(false))
    );
    run_jobs(t).await;
    assert_eq!(order_row(t, &order).await.0, "paid");
    // Replayed, twice: answered, and nothing more happens.
    for _ in 0..2 {
        let res = webhook(t, &body, &signed(&body)).await;
        assert_eq!(
            (res.status, res.json()["duplicate"].as_bool()),
            (StatusCode::OK, Some(true))
        );
    }
    // The same payment under a new event id (Stripe's async success) changes nothing either.
    let again = body.replace("evt_1", "evt_2").replace(
        "checkout.session.completed",
        "checkout.session.async_payment_succeeded",
    );
    webhook(t, &again, &signed(&again)).await;
    run_jobs(t).await;
    assert_eq!(
        count(
            t,
            "SELECT count(*) FROM commerce_order_events WHERE kind = 'paid'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            t,
            "SELECT count(*) FROM event_outbox WHERE name = 'commerce.order.paid@1'"
        )
        .await,
        1
    );
    let mails: Vec<(String, String)> =
        sqlx::query_as("SELECT to_addr, subject FROM emails ORDER BY to_addr")
            .fetch_all(&t.state.pool)
            .await
            .unwrap();
    assert_eq!(
        mails,
        [
            (
                "ada@example.org".to_string(),
                "Your order 1001 from My Site".to_string()
            ),
            (
                "shop@example.org".to_string(),
                "New order 1001: 59.40 AUD".to_string()
            ),
        ],
        "one confirmation and one notice, however often Stripe says so"
    );

    // The customer's page needs the key from their link.
    let res = t.get(&format!("/order/{order}")).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let key = placed["order"]["key"].as_str().unwrap();
    let res = ada
        .send(t, Method::GET, &format!("/order/{order}?key={key}"), &[])
        .await;
    assert_eq!(
        (res.status, res.json()["status"].as_str()),
        (StatusCode::OK, Some("paid"))
    );
    let res = ada
        .send(
            t,
            Method::GET,
            &format!("/order/{order}?key={}", "0".repeat(32)),
            &[],
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_payment_that_does_not_match_the_order_is_held_for_a_person() {
    let st = store("commerce_mismatch").await;
    let t = &st.t;
    let mut ada = Shopper::default();
    ada.post(t, "/cart/add", &[("variant", &st.mug)]).await;
    let mut form = ADDRESS.to_vec();
    form.push(("shipping", "flat_rate:1"));
    let placed = ada.post(t, "/checkout", &form).await.json();
    let order = placed["order"]["id"].as_str().unwrap();
    let body = paid_event(&st, "evt_low", "cs_test_1", Some(100));
    assert_eq!(
        webhook(t, &body, &signed(&body)).await.status,
        StatusCode::OK
    );
    run_jobs(t).await;
    assert_eq!(order_row(t, order).await.0, "awaiting_payment");
    let status: String =
        sqlx::query_scalar("SELECT status FROM commerce_webhook_events WHERE event_id = 'evt_low'")
            .fetch_one(&t.state.pool)
            .await
            .unwrap();
    assert_eq!(status, "mismatch");
    assert_eq!(
        count(
            t,
            "SELECT count(*) FROM audit_log WHERE action = 'commerce.payment_mismatch'"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn two_checkouts_cannot_both_take_the_last_one() {
    let st = store("commerce_stock").await;
    let t = &st.t;
    let res = api(
        t,
        &st.admin,
        Method::PUT,
        &format!("inventory/{}", st.small),
        Some(json!({ "on_hand": 1 })),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let mut shoppers = Vec::new();
    for _ in 0..8 {
        let mut s = Shopper::default();
        s.post(t, "/cart/add", &[("variant", &st.small)]).await;
        shoppers.push(s);
    }
    let mut tasks = Vec::new();
    for mut s in shoppers {
        let t = TestApp {
            state: t.state.clone(),
            app: t.app.clone(),
        };
        tasks.push(tokio::spawn(async move {
            let mut form = ADDRESS.to_vec();
            form.push(("shipping", "flat_rate:1"));
            let res = s.post(&t, "/checkout", &form).await;
            (res.status, res.json()["error"].clone())
        }));
    }
    let mut placed = 0;
    for task in tasks {
        let (status, error) = task.await.unwrap();
        match status {
            StatusCode::OK => placed += 1,
            StatusCode::CONFLICT => assert!(
                error.as_str().unwrap().contains("Not enough left"),
                "{error}"
            ),
            other => panic!("{other}: {error}"),
        }
    }
    assert_eq!(placed, 1);
    let stock = api(
        t,
        &st.admin,
        Method::GET,
        &format!("inventory/{}", st.small),
        None,
    )
    .await
    .json();
    assert_eq!(
        (
            stock["stock"]["on_hand"].as_i64(),
            stock["stock"]["reserved"].as_i64(),
            stock["available"].as_i64()
        ),
        (Some(1), Some(1), Some(0))
    );
    assert_eq!(
        count(t, "SELECT count(*) FROM commerce_orders").await,
        1,
        "the others rolled back whole"
    );
    // And the product page says so.
    let mut late = Shopper::default();
    let c = late.post(t, "/cart/add", &[("variant", &st.small)]).await;
    assert_eq!(
        c.status,
        StatusCode::OK,
        "it can still go in a cart; checkout says no"
    );
}

#[tokio::test]
async fn an_unpaid_order_lapses_and_gives_its_stock_back() {
    let st = store("commerce_lapse").await;
    let t = &st.t;
    api(
        t,
        &st.admin,
        Method::PUT,
        &format!("inventory/{}", st.small),
        Some(json!({ "on_hand": 3 })),
    )
    .await;
    let mut ada = Shopper::default();
    ada.post(t, "/cart/add", &[("variant", &st.small), ("qty", "2")])
        .await;
    let mut form = ADDRESS.to_vec();
    form.push(("shipping", "flat_rate:1"));
    let placed = ada.post(t, "/checkout", &form).await.json();
    let order = placed["order"]["id"].as_str().unwrap();
    let stock = || async {
        api(
            t,
            &st.admin,
            Method::GET,
            &format!("inventory/{}", st.small),
            None,
        )
        .await
        .json()["stock"]["reserved"]
            .as_i64()
    };
    assert_eq!(stock().await, Some(2));
    // Not yet due.
    cms_core::commerce::sweep(&t.state, chrono::Utc::now())
        .await
        .unwrap();
    assert_eq!(order_row(t, order).await.0, "awaiting_payment");
    // Three hours on, Stripe still unpaid: cancelled, stock released.
    cms_core::commerce::sweep(&t.state, chrono::Utc::now() + chrono::Duration::hours(3))
        .await
        .unwrap();
    assert_eq!(order_row(t, order).await.0, "cancelled");
    assert_eq!(stock().await, Some(0));
    // A payment after that is refused, not taken.
    let body = paid_event(&st, "evt_late", "cs_test_1", None);
    webhook(t, &body, &signed(&body)).await;
    run_jobs(t).await;
    assert_eq!(order_row(t, order).await.0, "cancelled");
    let status: String = sqlx::query_scalar(
        "SELECT status FROM commerce_webhook_events WHERE event_id = 'evt_late'",
    )
    .fetch_one(&t.state.pool)
    .await
    .unwrap();
    assert_eq!(status, "mismatch");
}

#[tokio::test]
async fn returning_from_stripe_settles_the_order_without_the_webhook() {
    let st = store("commerce_return").await;
    let t = &st.t;
    let mut ada = Shopper::default();
    ada.post(t, "/cart/add", &[("variant", &st.mug), ("qty", "6")])
        .await;
    let c = ada
        .post(t, "/cart/address", &[("country", "AU")])
        .await
        .json();
    // 119.70 is over 100.00: free shipping is on offer too.
    assert_eq!(c["shipping_rates"].as_array().unwrap().len(), 2);
    let mut form = ADDRESS.to_vec();
    form.push(("shipping", "free_shipping:2"));
    let placed = ada.post(t, "/checkout", &form).await.json();
    let order = placed["order"]["id"].as_str().unwrap();
    assert_eq!(
        placed["order"]["total"], 13167,
        "119.70 + 10% GST, no shipping"
    );
    paid_event(&st, "unused", "cs_test_1", None);
    let key = placed["order"]["key"].as_str().unwrap();
    let res = ada
        .send(
            t,
            Method::GET,
            &format!("/order/{order}?key={key}&session=cs_test_1"),
            &[],
        )
        .await;
    assert_eq!(res.json()["status"], "paid");
    assert_eq!(
        count(
            t,
            "SELECT count(*) FROM emails WHERE template = 'commerce.order-confirmation'"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn refunds_need_a_stepped_up_admin_and_are_counted_once() {
    let st = store("commerce_refund").await;
    let t = &st.t;
    let mut ada = Shopper::default();
    ada.post(t, "/cart/add", &[("variant", &st.mug)]).await;
    let mut form = ADDRESS.to_vec();
    form.push(("shipping", "flat_rate:1"));
    let placed = ada.post(t, "/checkout", &form).await.json();
    let order = placed["order"]["id"].as_str().unwrap().to_string();
    let body = paid_event(&st, "evt_paid", "cs_test_1", None);
    webhook(t, &body, &signed(&body)).await;
    run_jobs(t).await;

    let editor_id = t.user("ed@example.com", Role::Editor).await;
    let _ = editor_id;
    let ed = t.login("ed@example.com").await;
    let path = format!("orders/{order}/refund");
    assert_eq!(
        api(
            t,
            &ed,
            Method::POST,
            &path,
            Some(json!({ "amount": "5.00" }))
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    // An admin whose step-up has lapsed must confirm their password again.
    let fresh = t.login("admin@example.com").await;
    let res = api(
        t,
        &fresh,
        Method::POST,
        &path,
        Some(json!({ "amount": "5.00" })),
    )
    .await;
    assert_eq!(res.json()["error"]["code"], "step_up_required");
    t.step_up(&fresh).await;
    let res = api(
        t,
        &fresh,
        Method::POST,
        &path,
        Some(json!({ "amount": "5.00", "reason": "scratched" })),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(
        (
            res.json()["status"].as_str(),
            res.json()["refunded_total"].as_i64()
        ),
        (Some("partially_refunded"), Some(500))
    );
    assert_eq!(
        st.stripe.lock().unwrap().refunds,
        [json!({ "id": "re_1", "amount": "500", "payment_intent": "pi_test_1" })]
    );
    // Stripe's own notice of that refund doesn't count it twice.
    let notice = json!({ "id": "evt_ref", "type": "charge.refunded", "data": { "object": { "payment_intent": "pi_test_1", "amount_refunded": 500 } } }).to_string();
    webhook(t, &notice, &signed(&notice)).await;
    run_jobs(t).await;
    assert_eq!(order_row(t, &order).await.0, "partially_refunded");
    // One made in Stripe's dashboard is recorded when it's notified.
    let total = order_row(t, &order).await.1;
    let notice = json!({ "id": "evt_ref2", "type": "charge.refunded", "data": { "object": { "payment_intent": "pi_test_1", "amount_refunded": total } } }).to_string();
    webhook(t, &notice, &signed(&notice)).await;
    run_jobs(t).await;
    assert_eq!(order_row(t, &order).await.0, "refunded");
    // More than was paid is refused.
    let res = api(
        t,
        &fresh,
        Method::POST,
        &path,
        Some(json!({ "amount": "1.00" })),
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );
    assert_eq!(
        count(
            t,
            "SELECT count(*) FROM emails WHERE template = 'commerce.order-refunded'"
        )
        .await,
        2
    );
}

#[tokio::test]
async fn the_cart_follows_the_catalogue() {
    let st = store("commerce_cart").await;
    let t = &st.t;
    let mut ada = Shopper::default();
    ada.post(t, "/cart/add", &[("variant", &st.small)]).await;
    ada.post(t, "/cart/add", &[("variant", &st.medium), ("qty", "2")])
        .await;
    // Something not for sale doesn't go in.
    let res = ada
        .post(t, "/cart/add", &[("variant", &Uuid::now_v7().to_string())])
        .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        res.text()
    );
    // Coupons: a good one applies; an unknown one says why.
    let c = ada
        .post(t, "/cart/coupon", &[("code", " ten ")])
        .await
        .json();
    assert_eq!(
        (c["coupons"].clone(), c["discount"].clone()),
        (json!(["ten"]), json!("6.90"))
    );
    let c = ada
        .post(t, "/cart/coupon", &[("code", "nope")])
        .await
        .json();
    assert_eq!(c["refused_coupons"]["nope"], "isn't valid for this cart");
    ada.post(t, "/cart/coupon", &[("code", "nope"), ("remove", "1")])
        .await;
    // Quantities change, and 0 removes.
    let c = ada
        .post(
            t,
            "/cart/update",
            &[
                (&format!("qty.{}", st.small) as &str, "0"),
                (&format!("qty.{}", st.medium), "3"),
            ],
        )
        .await
        .json();
    assert_eq!(c["lines"].as_array().unwrap().len(), 1);
    assert_eq!(c["count"], 3);
    // Unpublishing a variant takes it out of every cart.
    let path = format!("/api/v1/objects/commerce.variant/{}", st.medium);
    let version = t
        .call(Method::GET, &path, Some(&st.admin), None)
        .await
        .json()["version"]
        .clone();
    let res = t
        .call(
            Method::PATCH,
            &path,
            Some(&st.admin),
            Some(json!({ "status": "draft", "version": version })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let c = ada.cart(t).await;
    assert_eq!(c["lines"], json!([]));
    // A shopper with no cart sees an empty one, and gets no cookie for looking.
    let mut bob = Shopper::default();
    assert_eq!(bob.cart(t).await["count"], 0);
    assert!(bob.cookie.is_none());
}

#[tokio::test]
async fn a_closed_store_sells_nothing() {
    let st = store("commerce_closed").await;
    let t = &st.t;
    let res = api(t, &st.admin, Method::PUT, "settings", Some(json!({
        "enabled": false, "currency": "AUD", "decimals": 2, "prices_include_tax": false, "round_at_subtotal": false,
    }))).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let mut ada = Shopper::default();
    assert_eq!(
        ada.send(t, Method::GET, "/cart", &[]).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        ada.post(t, "/cart/add", &[("variant", &st.mug)])
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn the_store_admin_is_for_staff_and_payments_for_stepped_up_admins() {
    let st = store("commerce_admin").await;
    let t = &st.t;
    t.user("ed@example.com", Role::Editor).await;
    t.user("au@example.com", Role::Author).await;
    let ed = t.login("ed@example.com").await;
    let au = t.login("au@example.com").await;
    assert_eq!(
        api(t, &au, Method::GET, "orders", None).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        api(t, &ed, Method::GET, "orders", None).await.status,
        StatusCode::OK
    );
    assert_eq!(
        api(
            t,
            &ed,
            Method::POST,
            "tax-rates",
            Some(json!({ "rate": "5", "name": "X" }))
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        api(t, &ed, Method::GET, "payments", None).await.status,
        StatusCode::FORBIDDEN
    );
    let fresh = t.login("admin@example.com").await;
    let res = api(
        t,
        &fresh,
        Method::PUT,
        "payments",
        Some(json!({ "secret_key": "sk_live_other" })),
    )
    .await;
    assert_eq!(res.json()["error"]["code"], "step_up_required");
    // What's stored is never shown, only that it's set.
    let res = api(t, &fresh, Method::GET, "payments", None).await;
    assert_eq!(
        (
            res.json()["secret_key_set"].as_bool(),
            res.json()["webhook_secret_set"].as_bool()
        ),
        (Some(true), Some(true))
    );
    assert!(!res.text().contains("sk_test_abc"));
    assert!(
        !count(
            t,
            "SELECT count(*) FROM settings WHERE value::text LIKE '%sk_test_abc%'"
        )
        .await
        .is_positive()
    );
    let audit: Value = sqlx::query_scalar(
        "SELECT details FROM audit_log WHERE action = 'commerce.payments_updated'",
    )
    .fetch_one(&t.state.pool)
    .await
    .unwrap();
    assert_eq!(audit, json!({ "keys": ["secret_key", "webhook_secret"] }));
    // Bad input is refused field by field.
    let res = api(
        t,
        &st.admin,
        Method::POST,
        "tax-rates",
        Some(json!({ "rate": "150", "name": "X" })),
    )
    .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = api(
        t,
        &st.admin,
        Method::POST,
        "shipping-zones",
        Some(json!({ "name": "Moon", "locations": [{ "code": "EU", "type": "continent" }] })),
    )
    .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = api(
        t,
        &ed,
        Method::POST,
        "coupons",
        Some(json!({ "code": "ten", "kind": "percent", "amount": "5" })),
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "codes are unique, whatever the case"
    );
}

#[tokio::test]
async fn coupon_codes_cannot_be_guessed_at_speed() {
    let st = store("commerce_guess").await;
    let t = &st.t;
    let mut eve = Shopper::default();
    eve.post(t, "/cart/add", &[("variant", &st.mug)]).await;
    for i in 0..10 {
        let res = eve
            .post(t, "/cart/coupon", &[("code", &format!("guess{i}"))])
            .await;
        assert_eq!(res.status, StatusCode::OK, "{i}: {}", res.text());
        // Unknown and unusable codes get the same answer.
        assert_eq!(
            res.json()["refused_coupons"][format!("guess{i}")],
            "isn't valid for this cart"
        );
        eve.post(
            t,
            "/cart/coupon",
            &[("code", &format!("guess{i}")), ("remove", "1")],
        )
        .await;
    }
    let res = eve.post(t, "/cart/coupon", &[("code", "ten")]).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(res.headers.contains_key(header::RETRY_AFTER));
    // Without a cart, there's nothing to try a code on.
    let mut mallory = Shopper::default();
    assert_eq!(
        mallory
            .post(t, "/cart/coupon", &[("code", "ten")])
            .await
            .status,
        StatusCode::CONFLICT
    );
    // Taking one off is never limited.
    assert_eq!(
        eve.post(t, "/cart/coupon", &[("code", "guess1"), ("remove", "1")])
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn an_order_whose_payment_cannot_be_checked_is_not_cancelled() {
    let st = store("commerce_unsure").await;
    let t = &st.t;
    let mut ada = Shopper::default();
    ada.post(t, "/cart/add", &[("variant", &st.mug)]).await;
    let mut form = ADDRESS.to_vec();
    form.push(("shipping", "flat_rate:1"));
    let placed = ada.post(t, "/checkout", &form).await.json();
    let order = placed["order"]["id"].as_str().unwrap();
    // Stripe can't be asked (the key was removed): the sweep leaves it.
    cms_core::commerce::payments::set_secret(
        &t.state,
        cms_core::commerce::payments::SECRET_KEY,
        None,
    )
    .await
    .unwrap();
    cms_core::commerce::sweep(&t.state, chrono::Utc::now() + chrono::Duration::hours(3))
        .await
        .unwrap();
    assert_eq!(order_row(t, order).await.0, "awaiting_payment");
    // But not for ever: a day on, its session long expired, it's cancelled.
    cms_core::commerce::sweep(&t.state, chrono::Utc::now() + chrono::Duration::hours(25))
        .await
        .unwrap();
    assert_eq!(order_row(t, order).await.0, "cancelled");
}
