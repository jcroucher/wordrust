//! Commerce (M9, E16d; `docs/migration/commerce.md`): the first-party store.
//!
//! - Products and variants are object types (`schemas/commerce`): editors
//!   publish them like pages. A published variant of a published product
//!   can be bought.
//! - Everything else is a business record in its own table (migration 0062):
//!   the store's settings, tax rates, shipping zones, coupons, customers,
//!   stock ([`inventory`]), carts ([`cart`]), orders ([`orders`]) and payment
//!   webhooks ([`payments`]).
//! - Prices are worked out by `cms_commerce::pricing`, the same pipeline
//!   held to WooCommerce's totals, over the configuration read here
//!   ([`store_for`]). An order keeps the result; its amounts never change.
//!
//! The storefront ([`http`]) is plain forms and redirects: no script is
//! needed to buy something. Payment is hosted by the provider (Stripe
//! Checkout); card details never reach the site.

pub mod cart;
pub mod http;
pub mod inventory;
pub mod orders;
pub mod payments;
pub mod woo;

use std::collections::BTreeMap;

use cms_commerce::money::Money;
use cms_commerce::store::{Coupon, CouponKind, Method, Product, Store, TaxRate, Zone};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

/// Every ten minutes: cancels orders left unpaid ([`orders::lapse`]) and
/// removes expired carts.
pub const SWEEP_JOB: &str = "commerce.sweep";

pub async fn sweep(
    state: &crate::state::AppState,
    now: chrono::DateTime<chrono::Utc>,
) -> crate::error::ApiResult<()> {
    let mut conn = state.pool.acquire().await?;
    if !settings(&mut conn).await?.enabled {
        return Ok(());
    }
    cart::purge(&mut conn, now).await?;
    drop(conn);
    orders::lapse(state, now).await?;
    Ok(())
}

/// The store's settings (one row of `commerce_settings`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Off: the storefront answers 404 and nothing can be bought.
    pub enabled: bool,
    /// ISO 4217, upper case.
    pub currency: String,
    /// The currency's minor unit digits (2 for AUD, 0 for JPY).
    pub decimals: u32,
    pub prices_include_tax: bool,
    pub round_at_subtotal: bool,
    /// Who hears about new orders, besides the customer.
    pub notify_email: Option<String>,
}

pub async fn settings(conn: &mut PgConnection) -> sqlx::Result<Settings> {
    let r = sqlx::query(
        "SELECT enabled, currency, decimals, prices_include_tax, round_at_subtotal, notify_email
           FROM commerce_settings",
    )
    .fetch_one(conn)
    .await?;
    Ok(Settings {
        enabled: r.get("enabled"),
        currency: r.get("currency"),
        decimals: u32::try_from(r.get::<i32, _>("decimals")).unwrap_or(2),
        prices_include_tax: r.get("prices_include_tax"),
        round_at_subtotal: r.get("round_at_subtotal"),
        notify_email: r.get("notify_email"),
    })
}

pub async fn save_settings(conn: &mut PgConnection, s: &Settings) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE commerce_settings SET enabled = $1, currency = $2, decimals = $3,
                prices_include_tax = $4, round_at_subtotal = $5, notify_email = $6, updated_at = now()",
    )
    .bind(s.enabled)
    .bind(&s.currency)
    .bind(i32::try_from(s.decimals).unwrap_or(2))
    .bind(s.prices_include_tax)
    .bind(s.round_at_subtotal)
    .bind(&s.notify_email)
    .execute(conn)
    .await?;
    Ok(())
}

/// A variant that can be bought, with what pricing and the order need of its
/// product.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    pub variant: Uuid,
    pub product: Uuid,
    pub sku: String,
    /// The product's title, then the variant's when it says more.
    pub title: String,
    pub product_slug: String,
    pub price: Money,
    pub sale_price: Option<Money>,
    pub requires_shipping: bool,
    pub taxable: bool,
    pub tax_class: String,
}

impl Item {
    fn product(&self) -> Product {
        Product {
            sku: self.sku.clone(),
            name: self.title.clone(),
            regular_price: self.price,
            sale_price: self.sale_price.filter(|s| *s < self.price),
            tax_class: self.tax_class.clone(),
            taxable: self.taxable,
            needs_shipping: self.requires_shipping,
        }
    }

    /// What it sells for now.
    pub fn unit_price(&self) -> Money {
        self.product().price()
    }
}

/// The buyable variants among `ids`: published, of a published product.
pub async fn items(conn: &mut PgConnection, ids: &[Uuid]) -> sqlx::Result<BTreeMap<Uuid, Item>> {
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let rows = sqlx::query(
        "SELECT v.id, v.product_id, v.sku, v.title AS vtitle, v.price, v.sale_price,
                v.requires_shipping, p.title AS ptitle, p.slug, p.kind, p.tax_status, p.tax_class
           FROM obj_commerce_variant v
           JOIN obj_commerce_product p ON p.id = v.product_id
          WHERE v.id = ANY($1) AND v.status = 'published' AND p.status = 'published'",
    )
    .bind(ids)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let ptitle: String = r.get("ptitle");
            let vtitle: String = r.get("vtitle");
            let kind: Option<String> = r.get("kind");
            let title = if kind.as_deref() == Some("variable") && vtitle != ptitle {
                format!("{ptitle} – {vtitle}")
            } else {
                ptitle
            };
            let item = Item {
                variant: r.get("id"),
                product: r.get("product_id"),
                sku: r.get("sku"),
                title,
                product_slug: r.get::<Option<String>, _>("slug").unwrap_or_default(),
                price: Money(i64::from(r.get::<i32, _>("price"))),
                sale_price: r
                    .get::<Option<i32>, _>("sale_price")
                    .map(|p| Money(i64::from(p))),
                requires_shipping: r.get("requires_shipping"),
                taxable: r.get::<Option<String>, _>("tax_status").as_deref() != Some("none"),
                tax_class: r.get::<Option<String>, _>("tax_class").unwrap_or_default(),
            };
            (item.variant, item)
        })
        .collect())
}

/// The pricing configuration for a cart of `items` with `codes` entered:
/// the store's rates and zones, those coupons, those products.
pub async fn store_for(
    conn: &mut PgConnection,
    settings: &Settings,
    items: &BTreeMap<Uuid, Item>,
    codes: &[String],
) -> sqlx::Result<Store> {
    let tax_rates = sqlx::query(
        "SELECT id, country, state, rate_ppm, name, priority, compound, shipping, class
           FROM commerce_tax_rates ORDER BY position, id",
    )
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|r| TaxRate {
        id: u64::try_from(r.get::<i64, _>("id")).unwrap_or(0),
        country: r.get("country"),
        state: r.get("state"),
        rate_ppm: r.get("rate_ppm"),
        name: r.get("name"),
        priority: u32::try_from(r.get::<i32, _>("priority")).unwrap_or(1),
        compound: r.get("compound"),
        shipping: r.get("shipping"),
        class: r.get("class"),
    })
    .collect();
    let zones = zones(&mut *conn).await?;
    let lowered: Vec<String> = codes.iter().map(|c| c.trim().to_lowercase()).collect();
    let coupons = coupons(&mut *conn, Some(&lowered))
        .await?
        .into_iter()
        .filter(|(_, enabled)| *enabled)
        .map(|(c, _)| (c.code.clone(), c))
        .collect();
    Ok(Store {
        currency: settings.currency.clone(),
        decimals: settings.decimals,
        prices_include_tax: settings.prices_include_tax,
        round_at_subtotal: settings.round_at_subtotal,
        tax_rates,
        zones,
        products: items
            .values()
            .map(|i| (i.sku.clone(), i.product()))
            .collect(),
        coupons,
    })
}

pub async fn zones(conn: &mut PgConnection) -> sqlx::Result<Vec<Zone>> {
    let rows = sqlx::query(
        "SELECT id, name, locations, methods FROM commerce_shipping_zones ORDER BY position, id",
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Zone {
            id: u64::try_from(r.get::<i64, _>("id")).unwrap_or(0),
            name: r.get("name"),
            locations: serde_json::from_value(r.get("locations")).unwrap_or_default(),
            methods: serde_json::from_value::<Vec<Method>>(r.get("methods")).unwrap_or_default(),
        })
        .collect())
}

/// Coupons with whether each is enabled; `codes` narrows to those.
pub async fn coupons(
    conn: &mut PgConnection,
    codes: Option<&[String]>,
) -> sqlx::Result<Vec<(Coupon, bool)>> {
    let rows = sqlx::query(
        "SELECT code, discount, free_shipping, exclude_sale_items, individual_use, enabled
           FROM commerce_coupons WHERE $1::text[] IS NULL OR code = ANY($1) ORDER BY code",
    )
    .bind(codes)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let kind: CouponKind = serde_json::from_value(r.get::<Value, _>("discount")).ok()?;
            Some((
                Coupon {
                    code: r.get("code"),
                    kind,
                    free_shipping: r.get("free_shipping"),
                    exclude_sale_items: r.get("exclude_sale_items"),
                    individual_use: r.get("individual_use"),
                },
                r.get("enabled"),
            ))
        })
        .collect())
}

/// `1995` in a 2-decimal currency → `"19.95"`.
pub fn format(settings: &Settings, m: Money) -> String {
    m.format(settings.decimals)
}

/// [`format`] from the raw parts (for the theme).
pub fn format_minor(minor: i64, decimals: u32) -> String {
    Money(minor).format(decimals)
}
