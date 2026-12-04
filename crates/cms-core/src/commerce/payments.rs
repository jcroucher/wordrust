//! Payments: `commerce.payment-provider@1` (docs/migration/commerce.md §4.2),
//! hosted providers only. The first is Stripe Checkout ([`Stripe`]): the
//! shopper pays on Stripe's page, and card details never reach the site.
//!
//! - **Session**: an order gets a hosted session for its exact total
//!   ([`start`]), created with an idempotency key, so a retry gets the same
//!   one.
//! - **Webhooks** (`POST /commerce/webhooks/stripe`, [`receive`]): the
//!   signature is the authentication; a verified event is stored once by its
//!   id (a replay is answered 200 and does nothing more), with a job to
//!   process it in the same transaction ([`PROCESS_JOB`], [`process`]).
//!   Processing moves the order through [`super::orders`]'s status machine,
//!   which ignores repeats and refuses payments that don't match.
//! - **Reconciliation** ([`reconcile`]): the return page and the lapse job
//!   ask Stripe about the session, so a lost webhook doesn't leave a paid
//!   order unpaid.
//! - **Refunds** ([`refund`]) go through Stripe, with an idempotency key,
//!   and are recorded on the order.
//!
//! The secret key and the webhook signing secret are sealed settings
//! ([`SECRET_KEY`], [`WEBHOOK_SECRET`]); only an admin who has just stepped
//! up can set them, and nothing ever reads them back out.

use std::time::Duration;

use chrono::Utc;
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use super::orders::{self, Paid};
use crate::error::{ApiError, ApiResult};
use crate::jobs::{self, NewJob};
use crate::state::AppState;
use crate::{audit, secrets, settings};

pub const STRIPE_API: &str = "https://api.stripe.com";
/// Where Stripe's hosted Checkout pages are.
pub const STRIPE_CHECKOUT: &str = "https://checkout.stripe.com";

/// The origin the shopper is sent to to pay: Stripe Checkout's, or, with
/// the API pointed elsewhere (a test stand-in), that origin.
pub fn checkout_origin(config: &crate::config::Config) -> String {
    if config.stripe_api == STRIPE_API {
        return STRIPE_CHECKOUT.into();
    }
    url::Url::parse(&config.stripe_api)
        .ok()
        .map(|u| u.origin().ascii_serialization())
        .filter(|o| o != "null")
        .unwrap_or_else(|| STRIPE_CHECKOUT.into())
}
pub const PROVIDER: &str = "stripe";
pub const SECRET_KEY: &str = "commerce.stripe.secret_key";
pub const WEBHOOK_SECRET: &str = "commerce.stripe.webhook_secret";
pub const PROCESS_JOB: &str = "commerce.webhook.process";
/// How old a signed webhook may be.
pub const TOLERANCE_SECS: i64 = 300;
/// Webhook bodies are small.
pub const MAX_WEBHOOK_BYTES: usize = 256 * 1024;

/// A provider's event, verified and normalised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A session was paid in full.
    Paid {
        session: String,
        order: Option<Uuid>,
        amount: i64,
        currency: String,
        payment: Option<String>,
    },
    /// A delayed payment failed.
    Failed { session: String },
    /// The session ran out without being paid.
    Expired { session: String },
    /// `refunded` is the payment's refunded total so far.
    Refunded { payment: String, refunded: i64 },
    /// Anything else: stored, then ignored.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub id: String,
    pub kind: String,
    pub event: Event,
    pub payload: Value,
}

/// Stores a provider secret, sealed. `None` removes it.
pub async fn set_secret(state: &AppState, name: &str, value: Option<&str>) -> ApiResult<()> {
    match value {
        Some(v) => {
            let master =
                secrets::master_key(&state.config.data_root()).map_err(ApiError::internal)?;
            settings::set(
                &state.pool,
                name,
                &json!({ "sealed": secrets::seal(&master, name, v.as_bytes()) }),
            )
            .await?;
        }
        None => settings::delete(&state.pool, name).await?,
    }
    Ok(())
}

async fn secret(state: &AppState, name: &str) -> ApiResult<Option<String>> {
    let Some(v) = settings::get(&state.pool, name).await? else {
        return Ok(None);
    };
    let sealed = v["sealed"]
        .as_str()
        .ok_or_else(|| ApiError::internal("a payment secret isn't sealed"))?;
    let master = secrets::master_key(&state.config.data_root()).map_err(ApiError::internal)?;
    let plain = secrets::open(&master, name, sealed).map_err(ApiError::internal)?;
    String::from_utf8(plain)
        .map(Some)
        .map_err(ApiError::internal)
}

pub async fn configured(state: &AppState) -> ApiResult<(bool, bool)> {
    Ok((
        settings::get(&state.pool, SECRET_KEY).await?.is_some(),
        settings::get(&state.pool, WEBHOOK_SECRET).await?.is_some(),
    ))
}

/// Stripe, through its HTTP API.
pub struct Stripe {
    api: String,
    key: String,
    client: reqwest::Client,
}

impl Stripe {
    pub async fn from_state(state: &AppState) -> ApiResult<Stripe> {
        let key = secret(state, SECRET_KEY).await?.ok_or_else(|| {
            ApiError::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "payments_unconfigured",
                "Payments aren't set up yet.",
            )
        })?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(ApiError::internal)?;
        Ok(Stripe {
            api: state.config.stripe_api.clone(),
            key,
            client,
        })
    }

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        form: &[(String, String)],
        idempotency: Option<&str>,
    ) -> ApiResult<Value> {
        let mut req = self
            .client
            .request(method, format!("{}{path}", self.api))
            .bearer_auth(&self.key);
        if !form.is_empty() {
            let body: String = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(form)
                .finish();
            req = req
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(body);
        }
        if let Some(k) = idempotency {
            req = req.header("Idempotency-Key", k);
        }
        let res = req
            .send()
            .await
            .map_err(|e| provider_error(format!("Stripe didn't answer: {e}")))?;
        let status = res.status();
        let bytes = res
            .bytes()
            .await
            .map_err(|e| provider_error(format!("Stripe's answer was cut off: {e}")))?;
        let body: Value = serde_json::from_slice(&bytes)
            .map_err(|e| provider_error(format!("Stripe's answer wasn't JSON: {e}")))?;
        if !status.is_success() {
            let msg = body["error"]["message"].as_str().unwrap_or("unknown error");
            return Err(provider_error(format!("Stripe refused ({status}): {msg}")));
        }
        Ok(body)
    }

    /// A Checkout session for the order's exact total.
    pub async fn create_session(
        &self,
        o: &orders::Order,
        success: &str,
        cancel: &str,
        attempt: u32,
    ) -> ApiResult<(String, String)> {
        let pairs: Vec<(String, String)> = [
            ("mode", "payment".to_string()),
            ("success_url", success.to_string()),
            ("cancel_url", cancel.to_string()),
            ("client_reference_id", o.id.to_string()),
            ("customer_email", o.email.clone()),
            ("metadata[order]", o.id.to_string()),
            ("payment_intent_data[metadata][order]", o.id.to_string()),
            ("line_items[0][quantity]", "1".into()),
            (
                "line_items[0][price_data][currency]",
                o.currency.to_lowercase(),
            ),
            (
                "line_items[0][price_data][unit_amount]",
                o.total.to_string(),
            ),
            (
                "line_items[0][price_data][product_data][name]",
                format!("Order {}", o.number),
            ),
            ("expires_at", (Utc::now().timestamp() + 3600).to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let s = self
            .call(
                reqwest::Method::POST,
                "/v1/checkout/sessions",
                &pairs,
                Some(&format!("order:{}:session:{attempt}", o.id)),
            )
            .await?;
        match (s["id"].as_str(), s["url"].as_str()) {
            (Some(id), Some(url)) => Ok((id.to_string(), url.to_string())),
            _ => Err(provider_error(
                "Stripe's session had no id or address".into(),
            )),
        }
    }

    pub async fn session(&self, id: &str) -> ApiResult<Value> {
        if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(ApiError::bad_request("bad session id"));
        }
        self.call(
            reqwest::Method::GET,
            &format!("/v1/checkout/sessions/{id}"),
            &[],
            None,
        )
        .await
    }

    pub async fn refund(&self, payment: &str, amount: i64, key: &str) -> ApiResult<Value> {
        let form = vec![
            ("payment_intent".to_string(), payment.to_string()),
            ("amount".to_string(), amount.to_string()),
        ];
        self.call(reqwest::Method::POST, "/v1/refunds", &form, Some(key))
            .await
    }
}

fn provider_error(message: String) -> ApiError {
    ApiError::with_code(
        axum::http::StatusCode::BAD_GATEWAY,
        "payment_provider".into(),
        message,
    )
}

/// Verifies a Stripe webhook: `Stripe-Signature: t=<unix>,v1=<hex>`, the
/// HMAC-SHA256 of `<t>.<body>` with the endpoint's signing secret, no older
/// than [`TOLERANCE_SECS`].
pub fn verify(secret: &str, header: &str, body: &[u8], now: i64) -> Result<Verified, &'static str> {
    let mut t = None;
    let mut sigs = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", v)) => t = v.parse::<i64>().ok(),
            Some(("v1", v)) => sigs.extend(hex::decode(v).ok()),
            _ => {}
        }
    }
    let t = t.ok_or("no timestamp")?;
    if (now - t).abs() > TOLERANCE_SECS {
        return Err("too old");
    }
    let ok = sigs.iter().any(|sig| {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length works");
        mac.update(format!("{t}.").as_bytes());
        mac.update(body);
        mac.verify_slice(sig).is_ok()
    });
    if !ok {
        return Err("bad signature");
    }
    parse(&serde_json::from_slice(body).map_err(|_| "not JSON")?)
}

/// Reads a (verified) event.
pub fn parse(payload: &Value) -> Result<Verified, &'static str> {
    let payload = payload.clone();
    let id = payload["id"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 255)
        .ok_or("no event id")?
        .to_string();
    let kind = payload["type"].as_str().unwrap_or_default().to_string();
    let obj = &payload["data"]["object"];
    let session = || obj["id"].as_str().unwrap_or_default().to_string();
    let event = match kind.as_str() {
        "checkout.session.completed" | "checkout.session.async_payment_succeeded"
            if obj["payment_status"].as_str() == Some("paid") =>
        {
            Event::Paid {
                session: session(),
                order: obj["metadata"]["order"]
                    .as_str()
                    .and_then(|s| s.parse().ok()),
                amount: obj["amount_total"].as_i64().unwrap_or(-1),
                currency: obj["currency"].as_str().unwrap_or_default().to_string(),
                payment: obj["payment_intent"].as_str().map(str::to_string),
            }
        }
        "checkout.session.async_payment_failed" => Event::Failed { session: session() },
        "checkout.session.expired" => Event::Expired { session: session() },
        "charge.refunded" => match obj["payment_intent"].as_str() {
            Some(pi) => Event::Refunded {
                payment: pi.to_string(),
                refunded: obj["amount_refunded"].as_i64().unwrap_or(0),
            },
            None => Event::Other,
        },
        _ => Event::Other,
    };
    Ok(Verified {
        id,
        kind,
        event,
        payload,
    })
}

/// Takes a webhook delivery: verified, stored once, queued. `Ok(true)` when
/// it's new, `Ok(false)` for a replay.
pub async fn receive(state: &AppState, signature: &str, body: &[u8]) -> ApiResult<bool> {
    let secret = secret(state, WEBHOOK_SECRET)
        .await?
        .ok_or_else(|| ApiError::bad_request("webhooks aren't set up"))?;
    let v = verify(&secret, signature, body, Utc::now().timestamp())
        .map_err(|why| ApiError::bad_request(format!("rejected: {why}")))?;
    let mut tx = state.pool.begin().await?;
    let new = sqlx::query(
        "INSERT INTO commerce_webhook_events (provider, event_id, type, payload, payload_hash)
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (provider, event_id) DO NOTHING",
    )
    .bind(PROVIDER)
    .bind(&v.id)
    .bind(&v.kind)
    .bind(&v.payload)
    .bind(Sha256::digest(body).to_vec())
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if new {
        jobs::enqueue(
            &mut *tx,
            NewJob {
                name: PROCESS_JOB.into(),
                module: None,
                payload: serde_json::to_vec(&json!({ "provider": PROVIDER, "event_id": v.id }))
                    .map_err(ApiError::internal)?,
                run_at: None,
                max_attempts: 8,
                dedupe_key: Some(format!("webhook:{PROVIDER}:{}", v.id)),
                release_id: None,
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(new)
}

/// The [`PROCESS_JOB`]: applies one stored event. An error retries the job
/// (an event ahead of its order's state, say a refund before the payment,
/// succeeds on a later try); a mismatch is recorded and audited, not retried.
pub async fn process(state: &AppState, payload: &[u8]) -> Result<(), String> {
    let p: Value = serde_json::from_slice(payload).map_err(|e| format!("bad payload: {e}"))?;
    let (provider, id) = (
        p["provider"].as_str().unwrap_or_default(),
        p["event_id"].as_str().unwrap_or_default(),
    );
    let row = sqlx::query(
        "SELECT payload, status FROM commerce_webhook_events WHERE provider = $1 AND event_id = $2",
    )
    .bind(provider)
    .bind(id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?
    .ok_or("no such event")?;
    if row.get::<String, _>("status") != "received" {
        return Ok(());
    }
    let payload: Value = row.get("payload");
    // Verified when it arrived.
    let event = parse(&payload).map(|v| v.event).unwrap_or(Event::Other);
    let outcome = apply(state, id, &event).await.map_err(|e| e.message)?;
    let (status, error) = match &outcome {
        Outcome::Done => ("processed", None),
        Outcome::Ignored => ("ignored", None),
        Outcome::Mismatch(why) => ("mismatch", Some(why.clone())),
    };
    let mut tx = state.pool.begin().await.map_err(|e| e.to_string())?;
    sqlx::query("UPDATE commerce_webhook_events SET status = $3, error = $4, processed_at = now() WHERE provider = $1 AND event_id = $2")
        .bind(provider)
        .bind(id)
        .bind(status)
        .bind(&error)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(why) = error {
        audit::record(
            &mut *tx,
            None,
            "commerce.payment_mismatch",
            Some(id),
            json!({ "provider": provider, "why": why }),
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    tx.commit().await.map_err(|e| e.to_string())
}

enum Outcome {
    Done,
    Ignored,
    Mismatch(String),
}

async fn order_for_session(
    state: &AppState,
    session: &str,
    hint: Option<Uuid>,
) -> ApiResult<Option<Uuid>> {
    let mut conn = state.pool.acquire().await?;
    if let Some(id) = orders::by_payment_ref(&mut conn, PROVIDER, session).await? {
        return Ok(Some(id));
    }
    // The session id is saved after Stripe answers; an event can beat that.
    Ok(hint)
}

async fn apply(state: &AppState, event_id: &str, event: &Event) -> ApiResult<Outcome> {
    match event {
        Event::Paid {
            session,
            order,
            amount,
            currency,
            payment,
        } => {
            let Some(id) = order_for_session(state, session, *order).await? else {
                return Ok(Outcome::Mismatch(format!(
                    "no order has the session {session}"
                )));
            };
            let mut tx = state.pool.begin().await?;
            let o = orders::find(&mut tx, id, true)
                .await?
                .ok_or_else(ApiError::not_found)?;
            if o.payment_ref.as_deref().is_some_and(|r| r != session) {
                return Ok(Outcome::Mismatch(format!(
                    "order {} was paid through another session",
                    o.number
                )));
            }
            let detail = json!({ "provider": PROVIDER, "session": session, "payment": payment, "event": event_id });
            let out = orders::mark_paid(state, &mut tx, id, *amount, currency, detail).await?;
            if let Some(pi) = payment {
                sqlx::query("UPDATE commerce_orders SET payment_provider = $2, payment_ref = COALESCE(payment_ref, $3), payment_intent = $4 WHERE id = $1")
                    .bind(id)
                    .bind(PROVIDER)
                    .bind(session)
                    .bind(pi)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            Ok(match out {
                Paid::Paid | Paid::Already => Outcome::Done,
                Paid::Refused(why) => Outcome::Mismatch(why),
            })
        }
        Event::Failed { session } | Event::Expired { session } => {
            let mut conn = state.pool.acquire().await?;
            let Some(id) = orders::by_payment_ref(&mut conn, PROVIDER, session).await? else {
                return Ok(Outcome::Ignored);
            };
            drop(conn);
            let mut tx = state.pool.begin().await?;
            let o = orders::find(&mut tx, id, true)
                .await?
                .ok_or_else(ApiError::not_found)?;
            let expired = matches!(event, Event::Expired { .. });
            if expired && orders::can_move(&o.status, "cancelled") {
                orders::cancel(&mut tx, id, None, "the payment session expired").await?;
            } else if !expired && orders::can_move(&o.status, "failed") {
                sqlx::query("UPDATE commerce_orders SET status = 'failed', updated_at = now() WHERE id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                orders::event(
                    &mut tx,
                    id,
                    "payment_failed",
                    json!({ "event": event_id }),
                    None,
                )
                .await?;
            }
            tx.commit().await?;
            Ok(Outcome::Done)
        }
        Event::Refunded { payment, refunded } => {
            let id: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM commerce_orders WHERE payment_intent = $1")
                    .bind(payment)
                    .fetch_optional(&state.pool)
                    .await?;
            let Some(id) = id else {
                return Ok(Outcome::Ignored);
            };
            let mut tx = state.pool.begin().await?;
            let o = orders::find(&mut tx, id, true)
                .await?
                .ok_or_else(ApiError::not_found)?;
            // Refunds made here are recorded already; this catches the rest
            // (made in Stripe's dashboard).
            let new = refunded - o.refunded_total;
            if new > 0 {
                orders::record_refund(
                    state,
                    &mut tx,
                    id,
                    new,
                    event_id,
                    None,
                    json!({ "provider": PROVIDER, "event": event_id }),
                )
                .await?;
            }
            tx.commit().await?;
            Ok(Outcome::Done)
        }
        Event::Other => Ok(Outcome::Ignored),
    }
}

/// Where to send the shopper to pay for `order`: a new or the same Stripe
/// session (by idempotency key), or, for nothing to pay, nowhere (it's paid
/// on the spot).
pub async fn start(state: &AppState, order: uuid::Uuid) -> ApiResult<Option<String>> {
    let mut conn = state.pool.acquire().await?;
    let o = orders::find(&mut conn, order, false)
        .await?
        .ok_or_else(ApiError::not_found)?;
    drop(conn);
    if !matches!(o.status.as_str(), "awaiting_payment" | "failed" | "pending") {
        return Ok(None);
    }
    if o.total == 0 {
        let mut tx = state.pool.begin().await?;
        orders::mark_paid(
            state,
            &mut tx,
            o.id,
            0,
            &o.currency,
            json!({ "provider": "none" }),
        )
        .await?;
        tx.commit().await?;
        return Ok(None);
    }
    let stripe = Stripe::from_state(state).await?;
    let base = state.config.base_url.trim_end_matches('/');
    let key = orders::access_key(state, o.id)?;
    let success = format!(
        "{base}/order/{}?key={key}&session={{CHECKOUT_SESSION_ID}}",
        o.id
    );
    let cancel = format!("{base}/order/{}?key={key}&cancelled=1", o.id);
    let attempts: i64 = sqlx::query_scalar("SELECT count(*) FROM commerce_order_events WHERE order_id = $1 AND kind = 'payment_started'")
        .bind(o.id)
        .fetch_one(&state.pool)
        .await?;
    // A failed payment starts a new session; otherwise the same one comes back.
    let attempt = if o.status == "failed" {
        attempts as u32
    } else {
        attempts.max(1) as u32 - 1
    };
    let (session, url) = stripe
        .create_session(&o, &success, &cancel, attempt)
        .await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query("UPDATE commerce_orders SET payment_provider = $2, payment_ref = $3, updated_at = now() WHERE id = $1")
        .bind(o.id)
        .bind(PROVIDER)
        .bind(&session)
        .execute(&mut *tx)
        .await?;
    if o.status == "failed" {
        sqlx::query("UPDATE commerce_orders SET status = 'awaiting_payment' WHERE id = $1")
            .bind(o.id)
            .execute(&mut *tx)
            .await?;
    }
    if o.payment_ref.as_deref() != Some(session.as_str()) {
        orders::event(
            &mut tx,
            o.id,
            "payment_started",
            json!({ "provider": PROVIDER, "session": session }),
            None,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Some(url))
}

/// Asks Stripe whether `order`'s session is paid, and records it if so.
/// `Ok(true)` when the order is (now) paid.
pub async fn reconcile(state: &AppState, order: Uuid) -> ApiResult<bool> {
    let mut conn = state.pool.acquire().await?;
    let o = orders::find(&mut conn, order, false)
        .await?
        .ok_or_else(ApiError::not_found)?;
    drop(conn);
    if !matches!(o.status.as_str(), "awaiting_payment" | "failed" | "pending") {
        return Ok(matches!(
            o.status.as_str(),
            "paid" | "fulfilled" | "partially_refunded" | "refunded"
        ));
    }
    let (Some(PROVIDER), Some(session)) = (o.payment_provider.as_deref(), o.payment_ref.as_deref())
    else {
        return Ok(false);
    };
    let s = Stripe::from_state(state).await?.session(session).await?;
    if s["payment_status"].as_str() != Some("paid") {
        return Ok(false);
    }
    let mut tx = state.pool.begin().await?;
    let detail = json!({ "provider": PROVIDER, "session": session, "payment": s["payment_intent"], "via": "reconcile" });
    let out = orders::mark_paid(
        state,
        &mut tx,
        o.id,
        s["amount_total"].as_i64().unwrap_or(-1),
        s["currency"].as_str().unwrap_or_default(),
        detail,
    )
    .await?;
    if let Some(pi) = s["payment_intent"].as_str() {
        sqlx::query("UPDATE commerce_orders SET payment_intent = $2 WHERE id = $1")
            .bind(o.id)
            .bind(pi)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(matches!(out, Paid::Paid | Paid::Already))
}

/// Refunds `amount` of a paid order through Stripe and records it.
pub async fn refund(
    state: &AppState,
    order: Uuid,
    amount: i64,
    actor: Uuid,
    reason: &str,
) -> ApiResult<orders::Order> {
    let pi: Option<String> =
        sqlx::query_scalar("SELECT payment_intent FROM commerce_orders WHERE id = $1")
            .bind(order)
            .fetch_optional(&state.pool)
            .await?
            .flatten();
    let pi =
        pi.ok_or_else(|| ApiError::conflict("not_paid", "This order has no payment to refund."))?;
    let mut conn = state.pool.acquire().await?;
    let o = orders::find(&mut conn, order, false)
        .await?
        .ok_or_else(ApiError::not_found)?;
    drop(conn);
    if amount <= 0 || o.refunded_total + amount > o.total {
        return Err(ApiError::field(
            "amount",
            "That's more than is left to refund.",
        ));
    }
    // The key covers this refund only: the same amount again later is a new one.
    let key = format!("order:{}:refund:{}:{amount}", o.id, o.refunded_total);
    let r = Stripe::from_state(state)
        .await?
        .refund(&pi, amount, &key)
        .await?;
    let mut tx = state.pool.begin().await?;
    let o = orders::record_refund(
        state,
        &mut tx,
        order,
        amount,
        &key,
        Some(actor),
        json!({ "provider": PROVIDER, "refund": r["id"], "reason": reason }),
    )
    .await?;
    audit::record(
        &mut *tx,
        Some(actor),
        "commerce.order_refunded",
        Some(&order.to_string()),
        json!({ "amount": amount }),
    )
    .await?;
    tx.commit().await?;
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign(secret: &str, t: i64, body: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(format!("{t}.{body}").as_bytes());
        format!("t={t},v1={}", hex::encode(mac.finalize().into_bytes()))
    }

    #[test]
    fn webhooks_are_verified_before_anything_is_read() {
        let body = r#"{"id":"evt_1","type":"checkout.session.completed","data":{"object":{"id":"cs_1","payment_status":"paid","amount_total":2195,"currency":"aud","metadata":{"order":"0190a0a0-0000-7000-8000-000000000001"},"payment_intent":"pi_1"}}}"#;
        let now = 1_800_000_000;
        let v = verify("whsec", &sign("whsec", now, body), body.as_bytes(), now).unwrap();
        assert_eq!(v.id, "evt_1");
        assert!(
            matches!(v.event, Event::Paid { amount: 2195, ref currency, .. } if currency == "aud")
        );
        assert_eq!(
            verify("other", &sign("whsec", now, body), body.as_bytes(), now).unwrap_err(),
            "bad signature"
        );
        assert_eq!(
            verify(
                "whsec",
                &sign("whsec", now - 301, body),
                body.as_bytes(),
                now
            )
            .unwrap_err(),
            "too old"
        );
        let tampered = body.replace("2195", "1");
        assert_eq!(
            verify("whsec", &sign("whsec", now, body), tampered.as_bytes(), now).unwrap_err(),
            "bad signature"
        );
        assert_eq!(
            verify("whsec", "v1=00", body.as_bytes(), now).unwrap_err(),
            "no timestamp"
        );
        // An unpaid completion (a delayed method) isn't a payment yet.
        let unpaid = body.replace(r#""payment_status":"paid""#, r#""payment_status":"unpaid""#);
        assert_eq!(
            verify(
                "whsec",
                &sign("whsec", now, &unpaid),
                unpaid.as_bytes(),
                now
            )
            .unwrap()
            .event,
            Event::Other
        );
    }
}
