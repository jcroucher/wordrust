//! `/commerce/*` (E16d): the store's admin API.
//!
//! - Editors and admins: orders (list, show, cancel, mark sent), stock,
//!   coupons, customers.
//! - Admins: the store's settings, tax rates and shipping zones.
//! - Admins who've just re-entered their password (step-up): payment
//!   credentials and refunds, which move money.
//!
//! Products and variants are content (`/objects/commerce.product`, …).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use cms_commerce::money::Money;
use cms_commerce::store::{CouponKind, Method, MethodKind};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

use super::JsonBody;
use crate::audit;
use crate::auth::step_up::require_step_up;
use crate::auth::{AuthUser, Role};
use crate::commerce::{self, Settings, inventory, orders, payments};
use crate::error::{ApiError, ApiResult, pg_code};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/commerce/settings",
            get(show_settings).put(update_settings),
        )
        .route(
            "/commerce/payments",
            get(show_payments).put(update_payments),
        )
        .route("/commerce/tax-rates", get(list_rates).post(create_rate))
        .route(
            "/commerce/tax-rates/{id}",
            put(update_rate).delete(delete_rate),
        )
        .route(
            "/commerce/shipping-zones",
            get(list_zones).post(create_zone),
        )
        .route(
            "/commerce/shipping-zones/{id}",
            put(update_zone).delete(delete_zone),
        )
        .route("/commerce/coupons", get(list_coupons).post(create_coupon))
        .route(
            "/commerce/coupons/{code}",
            put(update_coupon).delete(delete_coupon),
        )
        .route(
            "/commerce/inventory/{variant}",
            get(show_stock).put(set_stock),
        )
        .route("/commerce/orders", get(list_orders))
        .route("/commerce/orders/{id}", get(show_order))
        .route("/commerce/orders/{id}/cancel", post(cancel_order))
        .route("/commerce/orders/{id}/fulfil", post(fulfil_order))
        .route("/commerce/orders/{id}/refund", post(refund_order))
        .route("/commerce/customers", get(list_customers))
        .route(
            "/commerce/import/woocommerce",
            post(import_woocommerce).layer(axum::extract::DefaultBodyLimit::max(IMPORT_LIMIT)),
        )
}

/// The largest dump the WooCommerce import takes in one request.
const IMPORT_LIMIT: usize = 256 * 1024 * 1024;

fn editor(user: &AuthUser) -> ApiResult<()> {
    if user.role.can_manage_terms() {
        Ok(())
    } else {
        Err(ApiError::forbidden("You can't manage the store."))
    }
}

fn admin(user: &AuthUser) -> ApiResult<()> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "Only admins can change the store's settings.",
        ))
    }
}

fn parse<T: serde::de::DeserializeOwned>(
    body: serde_json::Map<String, Value>,
    what: &str,
) -> ApiResult<T> {
    serde_json::from_value(Value::Object(body))
        .map_err(|e| ApiError::bad_request(format!("Invalid {what}: {e}")))
}

/// A decimal amount in the store's currency (`"19.95"`) → minor units.
fn money(settings: &Settings, field: &str, v: &str) -> ApiResult<Money> {
    Money::parse(v, settings.decimals)
        .filter(|m| m.0 >= 0)
        .ok_or_else(|| ApiError::field(field, "Enter an amount, like 19.95."))
}

// ---- Settings -------------------------------------------------------------

async fn show_settings(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    editor(&user)?;
    let mut conn = state.pool.acquire().await?;
    Ok(Json(json!(commerce::settings(&mut conn).await?)))
}

async fn update_settings(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    let s: Settings = parse(body, "settings")?;
    if s.currency.len() != 3 || !s.currency.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(ApiError::field(
            "currency",
            "Use a three-letter currency code, like AUD.",
        ));
    }
    if s.decimals > 4 {
        return Err(ApiError::field("decimals", "Use 0 to 4 decimals."));
    }
    if s.notify_email
        .as_deref()
        .is_some_and(|e| !e.is_empty() && !crate::email::valid_address(e))
    {
        return Err(ApiError::field("notify_email", "Enter an email address."));
    }
    let mut tx = state.pool.begin().await?;
    let before = commerce::settings(&mut tx).await?;
    let open: i64 = sqlx::query_scalar("SELECT count(*) FROM commerce_orders")
        .fetch_one(&mut *tx)
        .await?;
    if open > 0 && (before.currency != s.currency || before.decimals != s.decimals) {
        return Err(ApiError::field(
            "currency",
            "The currency can't change once there are orders.",
        ));
    }
    let s = Settings {
        notify_email: s.notify_email.filter(|e| !e.is_empty()),
        ..s
    };
    commerce::save_settings(&mut tx, &s).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "commerce.settings_updated",
        None,
        json!(s),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!(s)))
}

async fn show_payments(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    admin(&user)?;
    let (key, hook) = payments::configured(&state).await?;
    let base = state.config.base_url.trim_end_matches('/');
    Ok(Json(json!({
        "provider": payments::PROVIDER,
        "secret_key_set": key,
        "webhook_secret_set": hook,
        "webhook_url": format!("{base}/commerce/webhooks/stripe"),
        "events": ["checkout.session.completed", "checkout.session.async_payment_succeeded",
                   "checkout.session.async_payment_failed", "checkout.session.expired", "charge.refunded"],
    })))
}

/// Body: `{secret_key?, webhook_secret?}`; a value sets it, `null` removes it.
async fn update_payments(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    require_step_up(&user)?;
    for (field, name, prefixes) in [
        ("secret_key", payments::SECRET_KEY, &["sk_", "rk_"][..]),
        ("webhook_secret", payments::WEBHOOK_SECRET, &["whsec_"][..]),
    ] {
        match body.get(field) {
            None => {}
            Some(Value::Null) => payments::set_secret(&state, name, None).await?,
            Some(Value::String(v)) => {
                let v = v.trim();
                if !prefixes.iter().any(|p| v.starts_with(p))
                    || v.len() > 255
                    || v.chars().any(char::is_whitespace)
                {
                    return Err(ApiError::field(
                        field,
                        format!(
                            "That doesn't look like a Stripe {}.",
                            field.replace('_', " ")
                        ),
                    ));
                }
                payments::set_secret(&state, name, Some(v)).await?;
            }
            Some(_) => return Err(ApiError::field(field, "Enter it as text.")),
        }
    }
    // Named, never the values.
    let keys: Vec<&String> = body.keys().collect();
    audit::record(
        &state.pool,
        Some(user.id),
        "commerce.payments_updated",
        None,
        json!({ "keys": keys }),
    )
    .await?;
    show_payments(user, State(state)).await
}

// ---- Tax rates ------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct RateInput {
    #[serde(default)]
    country: String,
    #[serde(default)]
    state: String,
    /// A percentage, `"10.0000"`.
    rate: String,
    name: String,
    #[serde(default = "one")]
    priority: i32,
    #[serde(default)]
    compound: bool,
    #[serde(default = "yes")]
    shipping: bool,
    #[serde(default)]
    class: String,
    #[serde(default)]
    position: i32,
}

fn one() -> i32 {
    1
}

fn yes() -> bool {
    true
}

fn rate_values(r: &RateInput) -> ApiResult<i64> {
    let ppm = cms_commerce::store::rate_ppm(&r.rate)
        .filter(|p| (0..=1_000_000).contains(p))
        .ok_or_else(|| ApiError::field("rate", "Enter a percentage from 0 to 100, like 10."))?;
    if !(r.country.is_empty()
        || (r.country.len() == 2 && r.country.bytes().all(|b| b.is_ascii_uppercase())))
    {
        return Err(ApiError::field(
            "country",
            "Use a two-letter country code, or leave it empty for any.",
        ));
    }
    if r.name.trim().is_empty() || r.name.len() > 100 {
        return Err(ApiError::field(
            "name",
            "Name the rate (up to 100 characters).",
        ));
    }
    if r.priority < 1 {
        return Err(ApiError::field("priority", "Priorities start at 1."));
    }
    Ok(ppm)
}

fn rate_json(r: &sqlx::postgres::PgRow) -> Value {
    let ppm: i64 = r.get("rate_ppm");
    json!({
        "id": r.get::<i64, _>("id"), "country": r.get::<String, _>("country"), "state": r.get::<String, _>("state"),
        "rate": Money(ppm).format(4), "name": r.get::<String, _>("name"), "priority": r.get::<i32, _>("priority"),
        "compound": r.get::<bool, _>("compound"), "shipping": r.get::<bool, _>("shipping"),
        "class": r.get::<String, _>("class"), "position": r.get::<i32, _>("position"),
    })
}

async fn list_rates(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    editor(&user)?;
    let rows = sqlx::query("SELECT * FROM commerce_tax_rates ORDER BY position, id")
        .fetch_all(&state.pool)
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(rate_json).collect::<Vec<_>>() }),
    ))
}

async fn write_rate(
    state: &AppState,
    user: &AuthUser,
    id: Option<i64>,
    body: serde_json::Map<String, Value>,
) -> ApiResult<Value> {
    admin(user)?;
    let r: RateInput = parse(body, "tax rate")?;
    let ppm = rate_values(&r)?;
    let row = sqlx::query(
        "INSERT INTO commerce_tax_rates (id, country, state, rate_ppm, name, priority, compound, shipping, class, position)
         VALUES (COALESCE($1, nextval('commerce_tax_rates_id_seq')), $2, $3, $4, $5, $6, $7, $8, $9, $10)
         ON CONFLICT (id) DO UPDATE SET country = $2, state = $3, rate_ppm = $4, name = $5, priority = $6,
           compound = $7, shipping = $8, class = $9, position = $10
         RETURNING *",
    )
    .bind(id)
    .bind(&r.country)
    .bind(r.state.trim().to_ascii_uppercase())
    .bind(ppm)
    .bind(r.name.trim())
    .bind(r.priority)
    .bind(r.compound)
    .bind(r.shipping)
    .bind(r.class.trim())
    .bind(r.position)
    .fetch_one(&state.pool)
    .await?;
    audit::record(
        &state.pool,
        Some(user.id),
        "commerce.tax_rate_saved",
        Some(&row.get::<i64, _>("id").to_string()),
        json!({}),
    )
    .await?;
    Ok(rate_json(&row))
}

async fn create_rate(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    Ok((
        StatusCode::CREATED,
        Json(write_rate(&state, &user, None, body).await?),
    ))
}

async fn update_rate(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM commerce_tax_rates WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?;
    exists.ok_or_else(ApiError::not_found)?;
    Ok(Json(write_rate(&state, &user, Some(id), body).await?))
}

async fn delete_rate(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    admin(&user)?;
    let n = sqlx::query("DELETE FROM commerce_tax_rates WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    audit::record(
        &state.pool,
        Some(user.id),
        "commerce.tax_rate_deleted",
        Some(&id.to_string()),
        json!({}),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Shipping zones ----------------------------------------------------------

#[derive(Debug, Deserialize)]
struct ZoneInput {
    name: String,
    #[serde(default)]
    position: i32,
    /// `[{code, type}]`: country (`AU`), state (`US:CA`) or postcode (`40*`, `4000...4099`).
    #[serde(default)]
    locations: Vec<LocationInput>,
    #[serde(default)]
    methods: Vec<MethodInput>,
}

#[derive(Debug, Deserialize)]
struct LocationInput {
    code: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Debug, Deserialize)]
struct MethodInput {
    #[serde(default)]
    id: Option<String>,
    title: String,
    /// `flat` or `free`.
    kind: String,
    #[serde(default)]
    cost: Option<String>,
    #[serde(default = "yes")]
    taxable: bool,
    /// For free shipping: `nothing`, `min_amount`, `coupon`, `either`, `both`.
    #[serde(default)]
    requires: Option<String>,
    #[serde(default)]
    min_amount: Option<String>,
    #[serde(default)]
    ignore_discounts: bool,
}

fn zone_values(settings: &Settings, z: ZoneInput) -> ApiResult<(String, Value, Value)> {
    if z.name.trim().is_empty() || z.name.len() > 100 {
        return Err(ApiError::field("name", "Name the zone."));
    }
    let mut locations = Vec::new();
    for l in z.locations {
        let code = l.code.trim().to_ascii_uppercase();
        let ok = match l.kind.as_str() {
            "country" => code.len() == 2 && code.bytes().all(|b| b.is_ascii_uppercase()),
            "state" => code
                .split_once(':')
                .is_some_and(|(c, s)| c.len() == 2 && !s.is_empty()),
            "postcode" => !code.is_empty() && code.len() <= 40,
            _ => false,
        };
        if !ok {
            return Err(ApiError::field(
                "locations",
                format!("{} isn't a {} location.", l.code, l.kind),
            ));
        }
        locations.push(json!([code, l.kind]));
    }
    let mut methods = Vec::new();
    for (i, m) in z.methods.into_iter().enumerate() {
        let kind = match m.kind.as_str() {
            "flat" => MethodKind::Flat {
                cost: money(settings, "cost", m.cost.as_deref().unwrap_or("0"))?,
                taxable: m.taxable,
            },
            "free" => MethodKind::Free {
                requires: serde_json::from_value(json!(m.requires.as_deref().unwrap_or("nothing")))
                    .map_err(|_| ApiError::field("requires", "Choose what free shipping needs."))?,
                min_amount: money(
                    settings,
                    "min_amount",
                    m.min_amount.as_deref().unwrap_or("0"),
                )?,
                ignore_discounts: m.ignore_discounts,
            },
            _ => return Err(ApiError::field("methods", "A method is flat or free.")),
        };
        if m.title.trim().is_empty() || m.title.len() > 100 {
            return Err(ApiError::field("methods", "Name each method."));
        }
        let id =
            m.id.filter(|id| !id.is_empty() && id.len() <= 100)
                .unwrap_or_else(|| format!("{}:{}", m.kind, i + 1));
        methods.push(Method {
            id,
            title: m.title.trim().to_string(),
            kind,
        });
    }
    Ok((z.name.trim().to_string(), json!(locations), json!(methods)))
}

fn zone_json(r: &sqlx::postgres::PgRow) -> Value {
    json!({
        "id": r.get::<i64, _>("id"), "name": r.get::<String, _>("name"), "position": r.get::<i32, _>("position"),
        "locations": r.get::<Value, _>("locations"), "methods": r.get::<Value, _>("methods"),
    })
}

async fn list_zones(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    editor(&user)?;
    let rows = sqlx::query("SELECT * FROM commerce_shipping_zones ORDER BY position, id")
        .fetch_all(&state.pool)
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(zone_json).collect::<Vec<_>>() }),
    ))
}

async fn write_zone(
    state: &AppState,
    user: &AuthUser,
    id: Option<i64>,
    body: serde_json::Map<String, Value>,
) -> ApiResult<Value> {
    admin(user)?;
    let z: ZoneInput = parse(body, "shipping zone")?;
    let position = z.position;
    let mut conn = state.pool.acquire().await?;
    let settings = commerce::settings(&mut conn).await?;
    let (name, locations, methods) = zone_values(&settings, z)?;
    let row = sqlx::query(
        "INSERT INTO commerce_shipping_zones (id, name, position, locations, methods)
         VALUES (COALESCE($1, nextval('commerce_shipping_zones_id_seq')), $2, $3, $4, $5)
         ON CONFLICT (id) DO UPDATE SET name = $2, position = $3, locations = $4, methods = $5
         RETURNING *",
    )
    .bind(id)
    .bind(&name)
    .bind(position)
    .bind(&locations)
    .bind(&methods)
    .fetch_one(&mut *conn)
    .await?;
    audit::record(
        &mut *conn,
        Some(user.id),
        "commerce.shipping_zone_saved",
        Some(&row.get::<i64, _>("id").to_string()),
        json!({}),
    )
    .await?;
    Ok(zone_json(&row))
}

async fn create_zone(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    Ok((
        StatusCode::CREATED,
        Json(write_zone(&state, &user, None, body).await?),
    ))
}

async fn update_zone(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT id FROM commerce_shipping_zones WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
    exists.ok_or_else(ApiError::not_found)?;
    Ok(Json(write_zone(&state, &user, Some(id), body).await?))
}

async fn delete_zone(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    admin(&user)?;
    let n = sqlx::query("DELETE FROM commerce_shipping_zones WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    audit::record(
        &state.pool,
        Some(user.id),
        "commerce.shipping_zone_deleted",
        Some(&id.to_string()),
        json!({}),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Coupons --------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CouponInput {
    #[serde(default)]
    code: Option<String>,
    /// `percent`, `fixed_cart` or `fixed_product`.
    kind: String,
    /// A percentage (`"10"`) or an amount (`"5.00"`).
    amount: String,
    #[serde(default)]
    free_shipping: bool,
    #[serde(default)]
    exclude_sale_items: bool,
    #[serde(default)]
    individual_use: bool,
    #[serde(default = "yes")]
    enabled: bool,
}

fn coupon_json(settings: &Settings, r: &sqlx::postgres::PgRow) -> Value {
    let kind: Option<CouponKind> = serde_json::from_value(r.get::<Value, _>("discount")).ok();
    let (kind, amount) = match kind {
        Some(CouponKind::Percent(ppm)) => ("percent", Money(ppm).format(4)),
        Some(CouponKind::FixedCart(m)) => ("fixed_cart", m.format(settings.decimals)),
        Some(CouponKind::FixedProduct(m)) => ("fixed_product", m.format(settings.decimals)),
        None => ("unknown", String::new()),
    };
    json!({
        "code": r.get::<String, _>("code"), "kind": kind, "amount": amount,
        "free_shipping": r.get::<bool, _>("free_shipping"), "exclude_sale_items": r.get::<bool, _>("exclude_sale_items"),
        "individual_use": r.get::<bool, _>("individual_use"), "enabled": r.get::<bool, _>("enabled"),
        "usage_count": r.get::<i32, _>("usage_count"),
    })
}

async fn list_coupons(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    editor(&user)?;
    let mut conn = state.pool.acquire().await?;
    let settings = commerce::settings(&mut conn).await?;
    let rows = sqlx::query("SELECT * FROM commerce_coupons ORDER BY code")
        .fetch_all(&mut *conn)
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(|r| coupon_json(&settings, r)).collect::<Vec<_>>() }),
    ))
}

async fn write_coupon(
    state: &AppState,
    user: &AuthUser,
    code: String,
    c: CouponInput,
    create: bool,
) -> ApiResult<Value> {
    editor(user)?;
    let code = code.trim().to_lowercase();
    if code.is_empty() || code.chars().count() > 64 || code.chars().any(char::is_whitespace) {
        return Err(ApiError::field(
            "code",
            "A code is up to 64 characters, without spaces.",
        ));
    }
    let mut conn = state.pool.acquire().await?;
    let settings = commerce::settings(&mut conn).await?;
    let kind = match c.kind.as_str() {
        "percent" => CouponKind::Percent(
            cms_commerce::store::rate_ppm(&c.amount)
                .filter(|p| (0..=1_000_000).contains(p))
                .ok_or_else(|| ApiError::field("amount", "Enter a percentage from 0 to 100."))?,
        ),
        "fixed_cart" => CouponKind::FixedCart(money(&settings, "amount", &c.amount)?),
        "fixed_product" => CouponKind::FixedProduct(money(&settings, "amount", &c.amount)?),
        _ => {
            return Err(ApiError::field(
                "kind",
                "Choose percent, fixed_cart or fixed_product.",
            ));
        }
    };
    let sql = if create {
        "INSERT INTO commerce_coupons (code, discount, free_shipping, exclude_sale_items, individual_use, enabled)
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING *"
    } else {
        "UPDATE commerce_coupons SET discount = $2, free_shipping = $3, exclude_sale_items = $4,
                individual_use = $5, enabled = $6 WHERE code = $1 RETURNING *"
    };
    let row = sqlx::query(sql)
        .bind(&code)
        .bind(json!(kind))
        .bind(c.free_shipping)
        .bind(c.exclude_sale_items)
        .bind(c.individual_use)
        .bind(c.enabled)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|e| match pg_code(&e).as_deref() {
            Some("23505") => ApiError::field("code", "There's already a coupon with that code."),
            _ => e.into(),
        })?
        .ok_or_else(ApiError::not_found)?;
    audit::record(
        &mut *conn,
        Some(user.id),
        "commerce.coupon_saved",
        Some(&code),
        json!({}),
    )
    .await?;
    Ok(coupon_json(&settings, &row))
}

async fn create_coupon(
    user: AuthUser,
    State(state): State<AppState>,
    JsonBody(body): JsonBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let c: CouponInput = parse(body, "coupon")?;
    let code = c.code.clone().unwrap_or_default();
    Ok((
        StatusCode::CREATED,
        Json(write_coupon(&state, &user, code, c, true).await?),
    ))
}

async fn update_coupon(
    user: AuthUser,
    State(state): State<AppState>,
    Path(code): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let c: CouponInput = parse(body, "coupon")?;
    Ok(Json(write_coupon(&state, &user, code, c, false).await?))
}

/// A coupon that was used is switched off rather than deleted, so its
/// orders still name it.
async fn delete_coupon(
    user: AuthUser,
    State(state): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<StatusCode> {
    editor(&user)?;
    let code = code.to_lowercase();
    let used: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM commerce_coupon_redemptions WHERE code = $1)",
    )
    .bind(&code)
    .fetch_one(&state.pool)
    .await?;
    let sql = if used {
        "UPDATE commerce_coupons SET enabled = false WHERE code = $1"
    } else {
        "DELETE FROM commerce_coupons WHERE code = $1"
    };
    if sqlx::query(sql)
        .bind(&code)
        .execute(&state.pool)
        .await?
        .rows_affected()
        == 0
    {
        return Err(ApiError::not_found());
    }
    audit::record(
        &state.pool,
        Some(user.id),
        "commerce.coupon_deleted",
        Some(&code),
        json!({ "disabled": used }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Stock ------------------------------------------------------------------------

async fn show_stock(
    user: AuthUser,
    State(state): State<AppState>,
    Path(variant): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    editor(&user)?;
    let mut conn = state.pool.acquire().await?;
    let stock = inventory::get(&mut conn, &[variant]).await?.pop();
    Ok(Json(
        json!({ "tracked": stock.is_some(), "stock": stock, "available": stock.as_ref().and_then(inventory::Stock::available) }),
    ))
}

/// Body: `{on_hand, policy?, low_stock?}`, or `{tracked: false}`.
async fn set_stock(
    user: AuthUser,
    State(state): State<AppState>,
    Path(variant): Path<Uuid>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    editor(&user)?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM obj_commerce_variant WHERE id = $1)")
            .bind(variant)
            .fetch_one(&state.pool)
            .await?;
    if !exists {
        return Err(ApiError::not_found());
    }
    let mut tx = state.pool.begin().await?;
    let stock = if body.get("tracked") == Some(&json!(false)) {
        None
    } else {
        let on_hand = body
            .get("on_hand")
            .and_then(Value::as_i64)
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| ApiError::field("on_hand", "Enter how many there are."))?;
        let policy = body.get("policy").and_then(Value::as_str).unwrap_or("deny");
        let low = body
            .get("low_stock")
            .and_then(Value::as_i64)
            .and_then(|n| i32::try_from(n).ok());
        Some((on_hand, policy, low))
    };
    let saved = inventory::set(&mut tx, variant, stock, Some(user.id)).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "commerce.stock_set",
        Some(&variant.to_string()),
        json!(saved),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "tracked": saved.is_some(), "stock": saved })))
}

// ---- Orders -----------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct OrderList {
    status: Option<String>,
    /// `<created_at>,<id>` of the last order on the previous page.
    before: Option<String>,
    limit: Option<i64>,
}

async fn list_orders(
    user: AuthUser,
    State(state): State<AppState>,
    Query(q): Query<OrderList>,
) -> ApiResult<Json<Value>> {
    editor(&user)?;
    if q.status
        .as_deref()
        .is_some_and(|s| !orders::STATUSES.contains(&s))
    {
        return Err(ApiError::bad_request("Unknown status."));
    }
    let before = match q.before.as_deref() {
        None => None,
        Some(b) => {
            let (at, id) = b
                .split_once(',')
                .ok_or_else(|| ApiError::bad_request("Bad cursor."))?;
            let at: DateTime<Utc> = at
                .parse()
                .map_err(|_| ApiError::bad_request("Bad cursor."))?;
            Some((
                at,
                id.parse()
                    .map_err(|_| ApiError::bad_request("Bad cursor."))?,
            ))
        }
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut conn = state.pool.acquire().await?;
    let items = orders::list(&mut conn, q.status.as_deref(), before, limit).await?;
    let next = (items.len() as i64 == limit)
        .then(|| {
            items
                .last()
                .map(|o| format!("{},{}", o.created_at.to_rfc3339(), o.id))
        })
        .flatten();
    Ok(Json(json!({ "items": items, "next": next })))
}

async fn show_order(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    editor(&user)?;
    let mut conn = state.pool.acquire().await?;
    let o = orders::find(&mut conn, id, false)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let events = orders::order_events(&mut conn, id).await?;
    let mut v = json!(o);
    v["events"] = json!(events);
    Ok(Json(v))
}

async fn cancel_order(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    editor(&user)?;
    let mut tx = state.pool.begin().await?;
    let o = orders::cancel(&mut tx, id, Some(user.id), "cancelled by staff").await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "commerce.order_cancelled",
        Some(&id.to_string()),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!(o)))
}

async fn fulfil_order(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    editor(&user)?;
    let tracking = body
        .get("tracking")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.len() <= 200);
    let mut tx = state.pool.begin().await?;
    let o = orders::fulfil(&state, &mut tx, id, user.id, tracking).await?;
    audit::record(
        &mut *tx,
        Some(user.id),
        "commerce.order_fulfilled",
        Some(&id.to_string()),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!(o)))
}

/// Body: `{amount: "5.00", reason?}`. Admins, stepped up.
async fn refund_order(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    require_step_up(&user)?;
    let mut conn = state.pool.acquire().await?;
    let settings = commerce::settings(&mut conn).await?;
    drop(conn);
    let amount = money(
        &settings,
        "amount",
        body.get("amount").and_then(Value::as_str).unwrap_or(""),
    )?;
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(500)
        .collect::<String>();
    let o = payments::refund(&state, id, amount.0, user.id, &reason).await?;
    Ok(Json(json!(o)))
}

// ---- Customers --------------------------------------------------------------------

async fn list_customers(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    editor(&user)?;
    let rows = sqlx::query(
        "SELECT c.id, c.email, c.name, c.created_at, c.origin, count(o.id) AS orders, COALESCE(sum(o.total) FILTER
                (WHERE o.status IN ('paid', 'fulfilled', 'partially_refunded')), 0)::bigint AS spent
           FROM commerce_customers c LEFT JOIN commerce_orders o ON o.customer_id = c.id
          GROUP BY c.id ORDER BY c.created_at DESC LIMIT 500",
    )
    .fetch_all(&state.pool)
    .await?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<Uuid, _>("id"), "email": r.get::<String, _>("email"), "name": r.get::<String, _>("name"),
                "created_at": r.get::<DateTime<Utc>, _>("created_at"), "origin": r.get::<Option<String>, _>("origin"),
                "orders": r.get::<i64, _>("orders"), "spent": r.get::<i64, _>("spent"),
            })
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

// ---- WooCommerce import ---------------------------------------------------------

#[derive(Debug, Deserialize)]
struct ImportQuery {
    /// `1`: read the dump and say what would be imported, writing nothing.
    #[serde(default)]
    dry_run: Option<String>,
}

/// Body: the site's SQL dump (`mysqldump`), as is. Admins only. Reads the
/// store's settings, tax, shipping, coupons, customers, products and orders
/// (HPOS or legacy, whichever is authoritative); a second run of the same
/// dump changes nothing.
async fn import_woocommerce(
    user: AuthUser,
    State(state): State<AppState>,
    Query(q): Query<ImportQuery>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    admin(&user)?;
    let tables = commerce::woo::TABLES;
    let dump = tokio::task::spawn_blocking(move || {
        cms_wp::dump::read_dump(std::io::Cursor::new(body), tables)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(|e| ApiError::bad_request(format!("That isn't a WordPress SQL dump: {e}")))?;
    let woo = commerce::woo::read(&dump).map_err(ApiError::bad_request)?;
    if q.dry_run.as_deref() == Some("1") {
        return Ok(Json(json!({
            "dry_run": true, "storage": woo.storage, "products": woo.products.len(),
            "variants": woo.products.iter().map(|p| p.variants.len()).sum::<usize>(),
            "orders": woo.orders.len(), "customers": woo.customers.len(), "coupons": woo.coupons.len(),
            "tax_rates": woo.tax_rates.len(), "zones": woo.zones.len(), "items": woo.items,
            "order_list": woo.orders.iter().map(|o| json!({ "wp_id": o.wp_id, "status": o.status, "total": o.total, "currency": o.currency })).collect::<Vec<_>>(),
        })));
    }
    let actor = crate::objects::Actor {
        id: user.id,
        role: user.role,
    };
    let report = commerce::woo::apply(&state, &actor, &woo).await?;
    Ok(Json(json!(report)))
}
