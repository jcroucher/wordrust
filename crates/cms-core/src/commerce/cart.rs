//! Carts: what a shopper has chosen, by a cookie token ([`COOKIE`]). The
//! token is random and stored hashed. A cart lives [`LIFETIME_DAYS`] from its
//! last change, then [`purge`] removes it.
//!
//! A cart is priced fresh every time it's shown ([`price`]); nothing priced
//! is stored on it. A line whose variant can no longer be bought is dropped,
//! and a chosen shipping rate that's no longer on offer is forgotten.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use cms_commerce::money::Money;
use cms_commerce::pricing::{self, PricingError, Totals};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::types::Json;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use super::{Item, Settings};
use crate::error::ApiError;

pub const COOKIE: &str = "cms_cart";
pub const LIFETIME_DAYS: i64 = 30;
/// Distinct lines in a cart.
pub const MAX_LINES: usize = 100;
/// Coupons on a cart.
pub const MAX_COUPONS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub variant: Uuid,
    pub qty: u32,
}

/// A postal address. Pricing reads the country, state and postcode.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Address {
    pub name: String,
    pub line1: String,
    pub line2: String,
    pub city: String,
    pub state: String,
    pub postcode: String,
    /// ISO 3166-1 alpha-2, upper case.
    pub country: String,
    pub phone: String,
}

impl Address {
    /// Trims, upper-cases the codes, and caps each part.
    pub fn clean(mut self) -> Result<Address, ApiError> {
        for (name, v, max) in [
            ("name", &mut self.name, 200),
            ("line1", &mut self.line1, 200),
            ("line2", &mut self.line2, 200),
            ("city", &mut self.city, 100),
            ("state", &mut self.state, 50),
            ("postcode", &mut self.postcode, 20),
            ("country", &mut self.country, 2),
            ("phone", &mut self.phone, 40),
        ] {
            *v = v.trim().to_string();
            if v.chars().count() > max || v.chars().any(char::is_control) {
                return Err(ApiError::field(
                    name,
                    "That's too long, or has characters we can't take.",
                ));
            }
        }
        self.country = self.country.to_ascii_uppercase();
        self.state = self.state.to_ascii_uppercase();
        if !self.country.is_empty() && !self.country.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(ApiError::field("country", "Choose a country."));
        }
        if self.country.len() == 1 {
            return Err(ApiError::field("country", "Choose a country."));
        }
        Ok(self)
    }

    fn pricing(&self) -> pricing::Address {
        pricing::Address {
            country: self.country.clone(),
            state: self.state.clone(),
            postcode: self.postcode.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cart {
    pub id: Uuid,
    pub lines: Vec<Line>,
    pub coupons: Vec<String>,
    pub email: Option<String>,
    pub address: Option<Address>,
    pub shipping: Option<String>,
}

impl Cart {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Adds `qty` of `variant` (to the line already there, if any).
    pub fn add(&mut self, variant: Uuid, qty: u32) -> Result<(), ApiError> {
        if qty == 0 {
            return Ok(());
        }
        let full = self.lines.len() >= MAX_LINES;
        match self.lines.iter_mut().find(|l| l.variant == variant) {
            Some(l) => l.qty = l.qty.saturating_add(qty),
            None if full => return Err(ApiError::bad_request("Your cart is full.")),
            None => self.lines.push(Line { variant, qty }),
        }
        self.check_qty()
    }

    /// Sets a line's quantity; 0 removes it.
    pub fn set(&mut self, variant: Uuid, qty: u32) -> Result<(), ApiError> {
        if qty == 0 {
            self.lines.retain(|l| l.variant != variant);
            return Ok(());
        }
        match self.lines.iter_mut().find(|l| l.variant == variant) {
            Some(l) => l.qty = qty,
            None => return self.add(variant, qty),
        }
        self.check_qty()
    }

    fn check_qty(&self) -> Result<(), ApiError> {
        if self.lines.iter().any(|l| l.qty > pricing::MAX_QTY) {
            return Err(ApiError::field(
                "qty",
                format!("You can buy up to {} at once.", pricing::MAX_QTY),
            ));
        }
        Ok(())
    }

    pub fn add_coupon(&mut self, code: &str) -> Result<(), ApiError> {
        let code = code.trim().to_lowercase();
        if code.is_empty() || code.chars().count() > 64 || code.chars().any(char::is_whitespace) {
            return Err(ApiError::field("code", "Enter a coupon code."));
        }
        if !self.coupons.contains(&code) {
            if self.coupons.len() >= MAX_COUPONS {
                return Err(ApiError::field(
                    "code",
                    "That's as many coupons as a cart takes.",
                ));
            }
            self.coupons.push(code);
        }
        Ok(())
    }

    pub fn remove_coupon(&mut self, code: &str) {
        let code = code.trim().to_lowercase();
        self.coupons.retain(|c| *c != code);
    }
}

fn hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// A new token: 32 random bytes, hex.
fn new_token() -> String {
    let b: [u8; 32] = rand::random();
    hex::encode(b)
}

fn from_row(r: &sqlx::postgres::PgRow) -> Cart {
    Cart {
        id: r.get("id"),
        lines: r.get::<Json<Vec<Line>>, _>("lines").0,
        coupons: r.get::<Json<Vec<String>>, _>("coupons").0,
        email: r.get("email"),
        address: r.get::<Option<Json<Address>>, _>("address").map(|a| a.0),
        shipping: r.get("shipping"),
    }
}

/// The unexpired cart with this token. `lock` takes it `FOR UPDATE`.
pub async fn load(conn: &mut PgConnection, token: &str, lock: bool) -> sqlx::Result<Option<Cart>> {
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let sql = if lock {
        "SELECT * FROM commerce_carts WHERE token_hash = $1 AND expires_at > now() FOR UPDATE"
    } else {
        "SELECT * FROM commerce_carts WHERE token_hash = $1 AND expires_at > now()"
    };
    Ok(sqlx::query(sql)
        .bind(hash(token))
        .fetch_optional(conn)
        .await?
        .as_ref()
        .map(from_row))
}

/// A new, empty cart and its token. Nothing is stored until [`save`].
pub fn new_cart() -> (Cart, String) {
    (
        Cart {
            id: Uuid::now_v7(),
            lines: Vec::new(),
            coupons: Vec::new(),
            email: None,
            address: None,
            shipping: None,
        },
        new_token(),
    )
}

/// Stores the cart (`token` names it for a new one) and extends its life.
pub async fn save(conn: &mut PgConnection, cart: &Cart, token: &str) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO commerce_carts (id, token_hash, lines, coupons, email, address, shipping, updated_at, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, now(), $8)
         ON CONFLICT (id) DO UPDATE SET lines = EXCLUDED.lines, coupons = EXCLUDED.coupons,
           email = EXCLUDED.email, address = EXCLUDED.address, shipping = EXCLUDED.shipping,
           updated_at = now(), expires_at = EXCLUDED.expires_at",
    )
    .bind(cart.id)
    .bind(hash(token))
    .bind(Json(&cart.lines))
    .bind(Json(&cart.coupons))
    .bind(&cart.email)
    .bind(cart.address.as_ref().map(Json))
    .bind(&cart.shipping)
    .bind(Utc::now() + Duration::days(LIFETIME_DAYS))
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn delete(conn: &mut PgConnection, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM commerce_carts WHERE id = $1")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Removes carts that expired before `now`.
pub async fn purge(conn: &mut PgConnection, now: DateTime<Utc>) -> sqlx::Result<u64> {
    Ok(
        sqlx::query("DELETE FROM commerce_carts WHERE expires_at <= $1")
            .bind(now)
            .execute(conn)
            .await?
            .rows_affected(),
    )
}

/// A cart with its prices.
#[derive(Debug, Clone)]
pub struct Priced {
    pub totals: Totals,
    /// The cart's variants that can be bought.
    pub items: BTreeMap<Uuid, Item>,
    /// Whether pricing changed the cart (dropped a line, forgot a rate).
    pub changed: bool,
    /// The total with each shipping rate on offer, so a page can show (and
    /// a shopper confirm) the total for the one they pick.
    pub rate_totals: BTreeMap<String, Money>,
}

/// Prices `cart`, first dropping lines that can't be bought and forgetting
/// a shipping rate that isn't on offer (both change `cart`; see
/// [`Priced::changed`]).
pub async fn price(
    conn: &mut PgConnection,
    settings: &Settings,
    cart: &mut Cart,
) -> Result<Priced, ApiError> {
    let ids: Vec<Uuid> = cart.lines.iter().map(|l| l.variant).collect();
    let items = super::items(&mut *conn, &ids).await?;
    let before = cart.lines.len();
    cart.lines.retain(|l| items.contains_key(&l.variant));
    let mut changed = cart.lines.len() != before;
    let store = super::store_for(&mut *conn, settings, &items, &cart.coupons).await?;
    let mut input = pricing::Cart {
        address: cart
            .address
            .as_ref()
            .map(Address::pricing)
            .unwrap_or(pricing::Address {
                country: String::new(),
                state: String::new(),
                postcode: String::new(),
            }),
        lines: cart
            .lines
            .iter()
            .map(|l| pricing::CartLine {
                sku: items[&l.variant].sku.clone(),
                qty: l.qty,
            })
            .collect(),
        coupons: cart.coupons.clone(),
        shipping: cart.shipping.clone(),
    };
    let mut result = pricing::price(&store, &input);
    if let Err(PricingError::ShippingNotOffered(_)) = result {
        cart.shipping = None;
        input.shipping = None;
        changed = true;
        result = pricing::price(&store, &input);
    }
    let mut totals = result.map_err(pricing_error)?;
    // Without an address there's nowhere to ship yet, so nothing on offer.
    if cart.address.as_ref().is_none_or(|a| a.country.is_empty()) {
        totals.shipping_rates.clear();
    }
    let mut rate_totals = BTreeMap::new();
    for r in &totals.shipping_rates {
        input.shipping = Some(r.id.clone());
        if let Ok(t) = pricing::price(&store, &input) {
            rate_totals.insert(r.id.clone(), t.total);
        }
    }
    Ok(Priced {
        totals,
        items,
        changed,
        rate_totals,
    })
}

pub fn pricing_error(e: PricingError) -> ApiError {
    match e {
        PricingError::Invariant(_) | PricingError::UnknownProduct(_) => ApiError::internal(e),
        PricingError::Unsupported(_) => ApiError::conflict("unsupported", e.to_string()),
        _ => ApiError::bad_request(e.to_string()),
    }
}

/// The cart as the storefront and the JSON API show it.
pub fn view(settings: &Settings, cart: &Cart, priced: &Priced) -> Value {
    let m = |x: Money| super::format(settings, x);
    let t = &priced.totals;
    let lines: Vec<Value> = cart
        .lines
        .iter()
        .zip(&t.lines)
        .map(|(l, r)| {
            let item = &priced.items[&l.variant];
            json!({
                "variant": l.variant,
                "product": item.product,
                "url": format!("/product/{}", item.product_slug),
                "sku": item.sku,
                "title": item.title,
                "qty": l.qty,
                "unit_price": m(r.unit_price),
                "on_sale": item.sale_price.is_some_and(|s| s < item.price),
                "regular_price": m(item.price),
                "subtotal": m(r.subtotal),
                "total": m(r.total),
                "tax": m(r.tax),
            })
        })
        .collect();
    json!({
        "currency": settings.currency,
        "lines": lines,
        "count": cart.lines.iter().map(|l| u64::from(l.qty)).sum::<u64>(),
        "coupons": t.coupons,
        "refused_coupons": t.refused,
        "email": cart.email,
        "address": cart.address,
        "ships": t.ships,
        "shipping_rates": t.shipping_rates.iter().map(|r| {
            let total = priced.rate_totals.get(&r.id).copied();
            json!({ "id": r.id, "title": r.title, "cost": m(r.cost), "total": total.map(m), "total_minor": total.map(|t| t.0) })
        }).collect::<Vec<_>>(),
        "shipping": t.shipping,
        "subtotal": m(t.subtotal),
        "discount": m(t.discount_total),
        "shipping_total": m(t.shipping_total),
        "tax": m(t.total_tax),
        "total": m(t.total),
        "total_minor": t.total.0,
        "ready": t.ready().is_ok() && !cart.is_empty(),
        "has_discount": t.discount_total.0 > 0,
        // Filled in by the page when there's something to say.
        "error": null,
        "fields": {},
        "entered": {},
    })
}
