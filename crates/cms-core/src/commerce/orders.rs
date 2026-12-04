//! Orders: placed from a cart ([`place`]), then moved through their
//! statuses by payment, fulfilment, cancellation and refunds. An order's
//! amounts are fixed when it's placed; what happens afterwards is a status
//! and an event (`commerce_order_events`), never an edit.
//!
//! Statuses only move forward ([`can_move`]):
//!
//! ```text
//! awaiting_payment ─┬─> paid ─┬─> fulfilled ─┬─> partially_refunded ─> refunded
//!   (failed ⇄)      │         └──────────────┴─> refunded
//!                   └─> cancelled
//! ```
//!
//! Placing an order reprices the cart inside the transaction and refuses
//! (`price_changed`) when the total isn't the one the shopper confirmed,
//! then reserves stock; both roll back together. Payment ([`mark_paid`])
//! is idempotent: a second notice of the same payment changes nothing, and
//! a payment that doesn't match the order (amount, currency) or arrives
//! after it was cancelled is refused, for a person to look at.

use chrono::{DateTime, Duration, Utc};
use cms_commerce::money::Money;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::types::Json;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use super::cart::{self, Address};
use super::inventory::{self, Op};
use crate::email;
use crate::error::{ApiError, ApiResult};
use crate::extension::events;
use crate::state::AppState;

pub const STATUSES: &[&str] = &[
    "pending",
    "awaiting_payment",
    "paid",
    "fulfilled",
    "partially_refunded",
    "refunded",
    "cancelled",
    "failed",
];

/// Unpaid orders are cancelled (and their stock released) this long after
/// they were placed ([`lapse`], run by [`super::SWEEP_JOB`]).
pub const UNPAID_HOURS: i64 = 2;
/// How long an unpaid order waits when its payment can't be checked.
pub const UNCHECKED_HOURS: i64 = 24;

/// Whether an order may go from `from` to `to`.
pub fn can_move(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        (
            "pending" | "awaiting_payment" | "failed",
            "paid" | "cancelled"
        ) | ("pending" | "awaiting_payment", "failed")
            | ("failed", "awaiting_payment")
            | ("paid", "fulfilled")
            | (
                "paid" | "fulfilled" | "partially_refunded",
                "partially_refunded" | "refunded"
            )
    )
}

/// What the shopper sends to place an order.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Checkout {
    pub email: String,
    /// Where it goes (and, without `billing`, who pays).
    pub address: Address,
    pub billing: Option<Address>,
    /// The chosen shipping rate.
    pub shipping: Option<String>,
    /// The total the shopper saw and confirmed, in minor units.
    pub expected_total: Option<i64>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Placed {
    pub id: Uuid,
    pub number: i64,
    pub status: String,
    pub total: Money,
    pub currency: String,
    /// The secret in the customer's link to the order ([`access_key`]).
    pub key: String,
    /// False when this cart's order already existed (a repeated submit).
    pub created: bool,
}

/// The key in an order's customer link: an HMAC of its id, so it can be
/// handed out again without being stored.
pub fn access_key(state: &AppState, order: Uuid) -> ApiResult<String> {
    let key = crate::secrets::key(&state.config.data_root().secrets().join("commerce.key"))
        .map_err(ApiError::internal)?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).expect("any key length works");
    mac.update(format!("order:{order}").as_bytes());
    Ok(hex::encode(&mac.finalize().into_bytes()[..16]))
}

/// Whether `key` opens `order` (constant-time).
pub fn key_ok(state: &AppState, order: Uuid, key: &str) -> bool {
    let Ok(expected) = access_key(state, order) else {
        return false;
    };
    let a = Sha256::digest(expected.as_bytes());
    let b = Sha256::digest(key.as_bytes());
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

fn idempotency_key(token: &str) -> String {
    format!("cart:{}", hex::encode(Sha256::digest(token.as_bytes())))
}

/// Places an order from the cart with `token`. A repeated submit of the same
/// cart answers with the order the first made.
pub async fn place(state: &AppState, token: &str, c: Checkout) -> ApiResult<Placed> {
    let mut tx = state.pool.begin().await?;
    let key = idempotency_key(token);
    if let Some(p) = existing(state, &mut tx, &key).await? {
        return Ok(p);
    }
    let settings = super::settings(&mut tx).await?;
    if !settings.enabled {
        return Err(ApiError::not_found());
    }
    let Some(mut cart) = cart::load(&mut tx, token, true).await? else {
        // A submit racing this one may have just placed it (and removed the
        // cart, after this one looked).
        return existing(state, &mut tx, &key)
            .await?
            .ok_or_else(|| ApiError::conflict("cart_empty", "Your cart is empty."));
    };
    let email_addr = c.email.trim().to_lowercase();
    if !email::valid_address(&email_addr) || email_addr.len() > 254 {
        return Err(ApiError::field("email", "Enter your email address."));
    }
    let address = c.address.clean()?;
    let billing = c.billing.map(Address::clean).transpose()?;
    if address.country.is_empty() {
        return Err(ApiError::field("country", "Choose a country."));
    }
    cart.address = Some(address.clone());
    cart.email = Some(email_addr.clone());
    if c.shipping.is_some() {
        cart.shipping = c.shipping;
    }
    let priced = cart::price(&mut tx, &settings, &mut cart).await?;
    let t = &priced.totals;
    if cart.is_empty() {
        return Err(ApiError::conflict("cart_empty", "Your cart is empty."));
    }
    t.ready()
        .map_err(|e| ApiError::field("shipping", e.to_string()))?;
    if t.ships && (address.name.is_empty() || address.line1.is_empty() || address.city.is_empty()) {
        return Err(ApiError::field(
            "address",
            "Enter the address to send it to.",
        ));
    }
    if let Some(expected) = c.expected_total
        && expected != t.total.0
    {
        return Err(ApiError::conflict(
            "price_changed",
            format!(
                "The total is now {} {}. Check your order and confirm again.",
                super::format(&settings, t.total),
                settings.currency
            ),
        ));
    }
    let customer = customer_for(&mut tx, &email_addr, &address.name).await?;
    let lines: Vec<Value> = cart
        .lines
        .iter()
        .zip(&t.lines)
        .map(|(l, r)| {
            let item = &priced.items[&l.variant];
            json!({
                "variant": l.variant, "product": item.product, "sku": item.sku, "title": item.title,
                "qty": l.qty, "unit_price": r.unit_price.0, "subtotal": r.subtotal.0,
                "subtotal_tax": r.subtotal_tax.0, "total": r.total.0, "tax": r.tax.0, "taxes": r.taxes,
            })
        })
        .collect();
    let shipping_lines: Vec<Value> = t
        .shipping
        .iter()
        .map(|id| {
            let title = t.shipping_rates.iter().find(|r| &r.id == id).map(|r| r.title.clone());
            json!({ "method": id, "title": title, "cost": t.shipping_total.0, "tax": t.shipping_tax.0 })
        })
        .collect();
    let names: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM commerce_tax_rates")
        .fetch_all(&mut *tx)
        .await?;
    let tax_lines: Vec<Value> = t
        .taxes
        .iter()
        .map(|(id, amount)| {
            let label = names
                .iter()
                .find(|(i, _)| u64::try_from(*i).ok() == Some(*id))
                .map(|(_, n)| n.clone());
            json!({ "rate_id": id, "label": label, "amount": amount.0 })
        })
        .collect();
    let id = Uuid::now_v7();
    let number: i64 = sqlx::query_scalar(
        "INSERT INTO commerce_orders (id, status, currency, customer_id, email, billing_address,
            shipping_address, lines, shipping_lines, tax_lines, discount_lines, subtotal, discount_total,
            shipping_total, tax_total, total, prices_include_tax, source, pipeline_version, idempotency_key, note)
         VALUES ($1, 'awaiting_payment', $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16,
                 'checkout', $17, $18, $19)
         RETURNING number",
    )
    .bind(id)
    .bind(&settings.currency)
    .bind(customer)
    .bind(&email_addr)
    .bind(Json(billing.as_ref().unwrap_or(&address)))
    .bind(t.ships.then_some(Json(&address)))
    .bind(Json(&lines))
    .bind(Json(&shipping_lines))
    .bind(Json(&tax_lines))
    .bind(Json(t.coupons.iter().map(|c| json!({ "code": c })).collect::<Vec<_>>()))
    .bind(t.subtotal.0)
    .bind(t.discount_total.0)
    .bind(t.shipping_total.0)
    .bind(t.total_tax.0)
    .bind(t.total.0)
    .bind(settings.prices_include_tax)
    .bind(&t.pipeline_version)
    .bind(&key)
    .bind(c.note.as_deref().map(|n| n.chars().take(2000).collect::<String>()).filter(|n| !n.trim().is_empty()))
    .fetch_one(&mut *tx)
    .await?;
    let reserve: Vec<(Uuid, u32)> = cart.lines.iter().map(|l| (l.variant, l.qty)).collect();
    inventory::apply(&mut tx, id, Op::Reserve, &reserve).await?;
    for code in &t.coupons {
        sqlx::query(
            "INSERT INTO commerce_coupon_redemptions (order_id, code, amount) VALUES ($1, $2, 0)",
        )
        .bind(id)
        .bind(code)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE commerce_coupons SET usage_count = usage_count + 1 WHERE code = $1")
            .bind(code)
            .execute(&mut *tx)
            .await?;
    }
    event(&mut tx, id, "created", json!({ "total": t.total.0 }), None).await?;
    events::emit(
        &mut *tx,
        "commerce.order.created@1",
        &json!({ "order": id, "number": number, "total": t.total.0, "currency": settings.currency }),
    )
    .await?;
    cart::delete(&mut tx, cart.id).await?;
    tx.commit().await?;
    Ok(Placed {
        id,
        number,
        status: "awaiting_payment".into(),
        total: t.total,
        currency: settings.currency,
        key: access_key(state, id)?,
        created: true,
    })
}

/// The order a cart already made, by its idempotency key.
async fn existing(
    state: &AppState,
    conn: &mut PgConnection,
    key: &str,
) -> ApiResult<Option<Placed>> {
    let Some(r) = sqlx::query("SELECT id, number, status, total, currency FROM commerce_orders WHERE idempotency_key = $1")
        .bind(key)
        .fetch_optional(conn)
        .await?
    else {
        return Ok(None);
    };
    let id: Uuid = r.get("id");
    Ok(Some(Placed {
        id,
        number: r.get("number"),
        status: r.get("status"),
        total: Money(r.get("total")),
        currency: r.get("currency"),
        key: access_key(state, id)?,
        created: false,
    }))
}

/// The customer with `email`, made if new.
async fn customer_for(conn: &mut PgConnection, email: &str, name: &str) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO commerce_customers (id, email, name) VALUES ($1, $2, $3)
         ON CONFLICT (email) DO UPDATE SET name = CASE WHEN commerce_customers.name = '' THEN EXCLUDED.name
                                                       ELSE commerce_customers.name END
         RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(email)
    .bind(name)
    .fetch_one(conn)
    .await
}

pub async fn event(
    conn: &mut PgConnection,
    order: Uuid,
    kind: &str,
    data: Value,
    actor: Option<Uuid>,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO commerce_order_events (id, order_id, kind, data, actor) VALUES ($1, $2, $3, $4, $5)")
        .bind(Uuid::now_v7())
        .bind(order)
        .bind(kind)
        .bind(data)
        .bind(actor)
        .execute(conn)
        .await?;
    Ok(())
}

/// An order, as the admin, the customer's page and emails see it.
#[derive(Debug, Clone, Serialize)]
pub struct Order {
    pub id: Uuid,
    pub number: i64,
    pub status: String,
    pub currency: String,
    pub email: String,
    pub customer_id: Option<Uuid>,
    pub billing_address: Option<Value>,
    pub shipping_address: Option<Value>,
    pub lines: Value,
    pub shipping_lines: Value,
    pub tax_lines: Value,
    pub discount_lines: Value,
    pub subtotal: i64,
    pub discount_total: i64,
    pub shipping_total: i64,
    pub tax_total: i64,
    pub total: i64,
    pub refunded_total: i64,
    pub payment_provider: Option<String>,
    pub payment_ref: Option<String>,
    pub source: String,
    pub origin: Option<String>,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
    pub paid_at: Option<DateTime<Utc>>,
}

const COLUMNS: &str = "id, number, status, currency, email, customer_id, billing_address, shipping_address,
    lines, shipping_lines, tax_lines, discount_lines, subtotal, discount_total, shipping_total, tax_total,
    total, refunded_total, payment_provider, payment_ref, source, origin, note, created_at, paid_at";

fn from_row(r: &sqlx::postgres::PgRow) -> Order {
    Order {
        id: r.get("id"),
        number: r.get("number"),
        status: r.get("status"),
        currency: r.get("currency"),
        email: r.get("email"),
        customer_id: r.get("customer_id"),
        billing_address: r.get("billing_address"),
        shipping_address: r.get("shipping_address"),
        lines: r.get("lines"),
        shipping_lines: r.get("shipping_lines"),
        tax_lines: r.get("tax_lines"),
        discount_lines: r.get("discount_lines"),
        subtotal: r.get("subtotal"),
        discount_total: r.get("discount_total"),
        shipping_total: r.get("shipping_total"),
        tax_total: r.get("tax_total"),
        total: r.get("total"),
        refunded_total: r.get("refunded_total"),
        payment_provider: r.get("payment_provider"),
        payment_ref: r.get("payment_ref"),
        source: r.get("source"),
        origin: r.get("origin"),
        note: r.get("note"),
        created_at: r.get("created_at"),
        paid_at: r.get("paid_at"),
    }
}

pub async fn find(conn: &mut PgConnection, id: Uuid, lock: bool) -> sqlx::Result<Option<Order>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM commerce_orders WHERE id = $1{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    Ok(sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(conn)
        .await?
        .as_ref()
        .map(from_row))
}

pub async fn by_payment_ref(
    conn: &mut PgConnection,
    provider: &str,
    reference: &str,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(
        "SELECT id FROM commerce_orders WHERE payment_provider = $1 AND payment_ref = $2",
    )
    .bind(provider)
    .bind(reference)
    .fetch_optional(conn)
    .await
}

/// Newest first; `before` is the last `(created_at, id)` of the previous page.
pub async fn list(
    conn: &mut PgConnection,
    status: Option<&str>,
    before: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> sqlx::Result<Vec<Order>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM commerce_orders
          WHERE ($1::text IS NULL OR status = $1)
            AND ($2::timestamptz IS NULL OR (created_at, id) < ($2, $3))
          ORDER BY created_at DESC, id DESC LIMIT $4"
    );
    Ok(sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(status)
        .bind(before.map(|b| b.0))
        .bind(before.map(|b| b.1))
        .bind(limit)
        .fetch_all(conn)
        .await?
        .iter()
        .map(from_row)
        .collect())
}

pub async fn order_events(conn: &mut PgConnection, id: Uuid) -> sqlx::Result<Vec<Value>> {
    let rows = sqlx::query(
        "SELECT kind, data, actor, created_at FROM commerce_order_events WHERE order_id = $1 ORDER BY created_at, id",
    )
    .bind(id)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            json!({
                "kind": r.get::<String, _>("kind"), "data": r.get::<Value, _>("data"),
                "actor": r.get::<Option<Uuid>, _>("actor"), "at": r.get::<DateTime<Utc>, _>("created_at"),
            })
        })
        .collect())
}

fn order_lines(o: &Order) -> Vec<(Uuid, u32)> {
    o.lines
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            Some((
                l["variant"].as_str()?.parse().ok()?,
                u32::try_from(l["qty"].as_u64()?).ok()?,
            ))
        })
        .collect()
}

async fn set_status(conn: &mut PgConnection, o: &Order, to: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE commerce_orders SET status = $2, updated_at = now(),
                paid_at = CASE WHEN $2 = 'paid' THEN now() ELSE paid_at END
          WHERE id = $1",
    )
    .bind(o.id)
    .bind(to)
    .execute(conn)
    .await?;
    Ok(())
}

/// What a payment notice did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Paid {
    /// The order is now paid.
    Paid,
    /// It already was (a repeat).
    Already,
    /// The payment doesn't fit the order: why. Nothing changed.
    Refused(String),
}

/// Records that `amount` in `currency` was paid for `order`, in the
/// caller's transaction: the status, the stock taken for good, the events
/// and the confirmation emails (each queued once, by key).
pub async fn mark_paid(
    state: &AppState,
    conn: &mut PgConnection,
    order: Uuid,
    amount: i64,
    currency: &str,
    payment: Value,
) -> ApiResult<Paid> {
    let o = find(&mut *conn, order, true)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if matches!(
        o.status.as_str(),
        "paid" | "fulfilled" | "partially_refunded" | "refunded"
    ) {
        return Ok(Paid::Already);
    }
    if amount != o.total || !currency.eq_ignore_ascii_case(&o.currency) {
        return Ok(Paid::Refused(format!(
            "paid {amount} {currency}, but the order is {} {}",
            o.total, o.currency
        )));
    }
    if !can_move(&o.status, "paid") {
        return Ok(Paid::Refused(format!("the order is {}", o.status)));
    }
    set_status(&mut *conn, &o, "paid").await?;
    inventory::apply(&mut *conn, o.id, Op::Commit, &order_lines(&o)).await?;
    event(&mut *conn, o.id, "paid", payment, None).await?;
    events::emit(
        &mut *conn,
        "commerce.order.paid@1",
        &json!({ "order": o.id, "number": o.number, "total": o.total, "currency": o.currency }),
    )
    .await?;
    let settings = super::settings(&mut *conn).await?;
    let data = email_data(state, &settings, &o)?;
    email::enqueue_with_key(
        &mut *conn,
        None,
        "commerce.order-confirmation",
        &o.email,
        &data,
        Some(&format!("order-paid:{}", o.id)),
    )
    .await
    .map_err(ApiError::internal)?;
    if let Some(to) = settings
        .notify_email
        .as_deref()
        .filter(|a| email::valid_address(a))
    {
        email::enqueue_with_key(
            &mut *conn,
            None,
            "commerce.order-notify",
            to,
            &data,
            Some(&format!("order-notify:{}", o.id)),
        )
        .await
        .map_err(ApiError::internal)?;
    }
    Ok(Paid::Paid)
}

/// What an order email gets: the order, with amounts formatted.
pub fn email_data(state: &AppState, settings: &super::Settings, o: &Order) -> ApiResult<Value> {
    let m = |v: i64| super::format(settings, Money(v));
    let lines: Vec<Value> = o
        .lines
        .as_array()
        .into_iter()
        .flatten()
        .map(|l| {
            json!({
                "title": l["title"], "sku": l["sku"], "qty": l["qty"],
                "total": m(l["total"].as_i64().unwrap_or(0)),
            })
        })
        .collect();
    let base = state.config.base_url.trim_end_matches('/');
    Ok(json!({
        "number": o.number,
        "currency": o.currency,
        "lines": lines,
        "subtotal": m(o.subtotal),
        "discount": m(o.discount_total),
        "has_discount": o.discount_total > 0,
        "shipping": m(o.shipping_total),
        "tax": m(o.tax_total),
        "total": m(o.total),
        "refunded": m(o.refunded_total),
        "shipping_address": o.shipping_address,
        "url": format!("{base}/order/{}?key={}", o.id, access_key(state, o.id)?),
    }))
}

/// Cancels an unpaid order and releases its stock.
pub async fn cancel(
    conn: &mut PgConnection,
    order: Uuid,
    actor: Option<Uuid>,
    reason: &str,
) -> ApiResult<Order> {
    let o = find(&mut *conn, order, true)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if o.status == "cancelled" {
        return Ok(o);
    }
    if !can_move(&o.status, "cancelled") {
        return Err(ApiError::conflict(
            "bad_status",
            format!("A {} order can't be cancelled.", o.status),
        ));
    }
    set_status(&mut *conn, &o, "cancelled").await?;
    inventory::apply(&mut *conn, o.id, Op::Release, &order_lines(&o)).await?;
    event(
        &mut *conn,
        o.id,
        "cancelled",
        json!({ "reason": reason }),
        actor,
    )
    .await?;
    find(conn, order, false)
        .await?
        .ok_or_else(ApiError::not_found)
}

/// Marks a paid order sent, and tells the customer.
pub async fn fulfil(
    state: &AppState,
    conn: &mut PgConnection,
    order: Uuid,
    actor: Uuid,
    tracking: Option<&str>,
) -> ApiResult<Order> {
    let o = find(&mut *conn, order, true)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if !can_move(&o.status, "fulfilled") {
        return Err(ApiError::conflict(
            "bad_status",
            format!("A {} order can't be marked sent.", o.status),
        ));
    }
    set_status(&mut *conn, &o, "fulfilled").await?;
    event(
        &mut *conn,
        o.id,
        "fulfilled",
        json!({ "tracking": tracking }),
        Some(actor),
    )
    .await?;
    let settings = super::settings(&mut *conn).await?;
    let mut data = email_data(state, &settings, &o)?;
    data["tracking"] = json!(tracking);
    email::enqueue_with_key(
        &mut *conn,
        None,
        "commerce.order-shipped",
        &o.email,
        &data,
        Some(&format!("order-shipped:{}", o.id)),
    )
    .await
    .map_err(ApiError::internal)?;
    find(conn, order, false)
        .await?
        .ok_or_else(ApiError::not_found)
}

/// Records a refund of `amount` (the provider has already returned it):
/// partially or wholly refunded, an event, and an email. `key` makes a
/// repeat a no-op.
pub async fn record_refund(
    state: &AppState,
    conn: &mut PgConnection,
    order: Uuid,
    amount: i64,
    key: &str,
    actor: Option<Uuid>,
    detail: Value,
) -> ApiResult<Order> {
    let o = find(&mut *conn, order, true)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let done: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM commerce_order_events WHERE order_id = $1 AND kind = 'refunded' AND data->>'key' = $2)",
    )
    .bind(o.id)
    .bind(key)
    .fetch_one(&mut *conn)
    .await?;
    if done {
        return Ok(o);
    }
    if amount <= 0 || o.refunded_total + amount > o.total {
        return Err(ApiError::field(
            "amount",
            "That's more than is left to refund.",
        ));
    }
    let refunded = o.refunded_total + amount;
    let to = if refunded == o.total {
        "refunded"
    } else {
        "partially_refunded"
    };
    if !can_move(&o.status, to) {
        return Err(ApiError::conflict(
            "bad_status",
            format!("A {} order can't be refunded.", o.status),
        ));
    }
    sqlx::query("UPDATE commerce_orders SET status = $2, refunded_total = $3, updated_at = now() WHERE id = $1")
        .bind(o.id)
        .bind(to)
        .bind(refunded)
        .execute(&mut *conn)
        .await?;
    let mut data = detail;
    data["key"] = json!(key);
    data["amount"] = json!(amount);
    event(&mut *conn, o.id, "refunded", data, actor).await?;
    events::emit(
        &mut *conn,
        "commerce.order.refunded@1",
        &json!({ "order": o.id, "number": o.number, "amount": amount, "currency": o.currency }),
    )
    .await?;
    let o = find(&mut *conn, order, false)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let settings = super::settings(&mut *conn).await?;
    let mut mail = email_data(state, &settings, &o)?;
    mail["amount"] = json!(super::format(&settings, Money(amount)));
    email::enqueue_with_key(
        &mut *conn,
        None,
        "commerce.order-refunded",
        &o.email,
        &mail,
        Some(&format!("order-refund:{}:{key}", o.id)),
    )
    .await
    .map_err(ApiError::internal)?;
    Ok(o)
}

/// Cancels orders left unpaid for [`UNPAID_HOURS`], releasing their stock.
/// The payment provider is asked first, so one paid at the last moment is
/// marked paid instead.
pub async fn lapse(state: &AppState, now: DateTime<Utc>) -> ApiResult<u64> {
    let due: Vec<(Uuid, DateTime<Utc>)> = sqlx::query_as(
        "SELECT id, created_at FROM commerce_orders WHERE status IN ('awaiting_payment', 'failed', 'pending')
            AND source = 'checkout' AND created_at < $1 ORDER BY created_at LIMIT 500",
    )
    .bind(now - Duration::hours(UNPAID_HOURS))
    .fetch_all(&state.pool)
    .await?;
    let mut n = 0;
    for (id, placed) in due {
        // A definite "not paid" cancels. If the provider can't be asked, the
        // order waits for the next sweep, but not past [`UNCHECKED_HOURS`]:
        // its session has long expired by then, and a payment that did go
        // through is held as a mismatch for a person when its notice comes.
        let reason = match super::payments::reconcile(state, id).await {
            Ok(false) => "unpaid",
            Ok(true) => continue,
            Err(e) if placed > now - Duration::hours(UNCHECKED_HOURS) => {
                tracing::warn!(order = %id, error = %e.message, "couldn't check an unpaid order's payment; leaving it");
                continue;
            }
            Err(e) => {
                tracing::warn!(order = %id, error = %e.message, "couldn't check an unpaid order's payment; cancelling it anyway");
                "unpaid (the payment provider couldn't be asked)"
            }
        };
        let mut tx = state.pool.begin().await?;
        cancel(&mut tx, id, None, reason).await?;
        tx.commit().await?;
        n += 1;
    }
    Ok(n)
}
