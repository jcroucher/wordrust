//! The WooCommerce importer (E16d-05; `docs/migration/commerce.md` §6): a
//! store's catalogue, settings, customers and order history, from the site's
//! SQL dump. WooCommerce is never run or converted (it's T3); its data is read.
//!
//! - [`read`] is pure: the dump in, a [`Woo`] out, with every source item
//!   accounted for as imported or reported (and why).
//! - [`apply`] writes it: settings, tax rates, zones, coupons, customers,
//!   products and variants (as content), stock, and orders. Each row keeps
//!   where it came from (`woocommerce:<id>`), so a second run changes
//!   nothing.
//!
//! **Orders** come from whichever storage is authoritative ([`Storage`]):
//! HPOS (`wc_orders` and its tables) or legacy (`shop_order` posts), by the
//! `woocommerce_custom_orders_table_enabled` option. The other store is
//! compared by count, and any drift is reported. Historical orders are
//! imported **as recorded, never repriced**: each is checked (its lines,
//! shipping, fees and tax add up to its total) and a discrepancy is reported,
//! not corrected.
//!
//! What has no equivalent here is reported, never approximated: coupon
//! restrictions (the coupon comes in switched off), tax rates limited to
//! postcodes or cities, shipping methods other than flat rate and free
//! shipping, and flat-rate cost formulas.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, NaiveDateTime, Utc};
use cms_commerce::money::Money;
use cms_commerce::store::{CouponKind, FreeRequires, Method, MethodKind};
use cms_wp::dump::{Dump, Row};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::types::Json;
use uuid::Uuid;

use super::Settings;
use crate::error::{ApiError, ApiResult};
use crate::import::plugins::{Item, php_json};
use crate::objects::{self, Actor, Writer};
use crate::state::AppState;

/// The dump tables the importer reads (without the prefix).
pub const TABLES: &[&str] = &[
    "options",
    "posts",
    "postmeta",
    "terms",
    "term_taxonomy",
    "term_relationships",
    "woocommerce_attribute_taxonomies",
    "woocommerce_tax_rates",
    "woocommerce_tax_rate_locations",
    "woocommerce_shipping_zones",
    "woocommerce_shipping_zone_locations",
    "woocommerce_shipping_zone_methods",
    "woocommerce_order_items",
    "woocommerce_order_itemmeta",
    "wc_orders",
    "wc_order_addresses",
    "wc_order_operational_data",
    "wc_orders_meta",
    "users",
    "usermeta",
];

const PLUGIN: &str = "woocommerce";

/// Where orders were read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Storage {
    Hpos,
    Legacy,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Woo {
    pub settings: Option<Settings>,
    pub tax_rates: Vec<Rate>,
    pub zones: Vec<Zone>,
    pub coupons: Vec<Coupon>,
    pub products: Vec<Product>,
    pub customers: Vec<Customer>,
    pub orders: Vec<Order>,
    pub storage: Option<Storage>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Rate {
    pub wp_id: i64,
    pub country: String,
    pub state: String,
    pub rate_ppm: i64,
    pub name: String,
    pub priority: i32,
    pub compound: bool,
    pub shipping: bool,
    pub class: String,
    pub position: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Zone {
    pub wp_id: i64,
    pub name: String,
    pub position: i32,
    pub locations: Vec<(String, String)>,
    pub methods: Vec<Method>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Coupon {
    pub wp_id: i64,
    pub code: String,
    pub kind: CouponKind,
    pub free_shipping: bool,
    pub exclude_sale_items: bool,
    pub individual_use: bool,
    /// Off when it had restrictions this store can't apply.
    pub enabled: bool,
    pub usage_count: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Product {
    pub wp_id: i64,
    pub title: String,
    pub slug: String,
    pub content: String,
    pub excerpt: String,
    /// `published` or `draft`.
    pub status: String,
    pub kind: String,
    pub taxable: bool,
    pub tax_class: String,
    /// `[{name, values}]`.
    pub options: Vec<Value>,
    pub variants: Vec<Variant>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Variant {
    /// The variation's post (or the product's, for a simple product).
    pub wp_id: i64,
    pub title: String,
    pub sku: String,
    pub option_values: BTreeMap<String, String>,
    pub price: Money,
    pub sale_price: Option<Money>,
    pub requires_shipping: bool,
    pub weight_g: Option<i64>,
    pub position: i32,
    /// `(on hand, deny | allow_backorder)` when stock is managed.
    pub stock: Option<(i32, String)>,
    pub published: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Customer {
    pub email: String,
    pub name: String,
    pub wp_user: Option<i64>,
    pub billing: Option<Value>,
    pub shipping: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Order {
    pub wp_id: i64,
    pub wc_status: String,
    pub status: String,
    pub currency: String,
    pub email: String,
    pub wp_user: Option<i64>,
    pub billing: Option<Value>,
    pub shipping: Option<Value>,
    pub lines: Vec<Value>,
    pub shipping_lines: Vec<Value>,
    pub fee_lines: Vec<Value>,
    pub tax_lines: Vec<Value>,
    pub discount_lines: Vec<Value>,
    pub subtotal: i64,
    pub discount_total: i64,
    pub shipping_total: i64,
    pub tax_total: i64,
    pub total: i64,
    pub refunded_total: i64,
    pub refunds: Vec<Value>,
    pub prices_include_tax: bool,
    pub payment_method: Option<String>,
    pub transaction_id: Option<String>,
    pub note: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub paid_at: Option<DateTime<Utc>>,
}

fn s(r: &Row, k: &str) -> String {
    r.get(k)
        .and_then(Option::as_deref)
        .unwrap_or_default()
        .to_string()
}

fn int(r: &Row, k: &str) -> i64 {
    r.get(k)
        .and_then(Option::as_deref)
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn yes(v: Option<&str>) -> bool {
    matches!(v, Some("yes" | "1" | "true"))
}

/// A WordPress GMT datetime (`2026-09-01 09:00:00`).
fn gmt(v: &str) -> Option<DateTime<Utc>> {
    if v.is_empty() || v.starts_with("0000") {
        return None;
    }
    NaiveDateTime::parse_from_str(v, "%Y-%m-%d %H:%M:%S")
        .ok()
        .map(|d| d.and_utc())
}

struct Meta(HashMap<i64, Vec<(String, String)>>);

impl Meta {
    fn get(&self, id: i64, key: &str) -> Option<&str> {
        self.0
            .get(&id)?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn all(&self, id: i64) -> &[(String, String)] {
        self.0.get(&id).map(Vec::as_slice).unwrap_or_default()
    }
}

fn meta_of(rows: &[Row], id_col: &str) -> Meta {
    let mut m: HashMap<i64, Vec<(String, String)>> = HashMap::new();
    for r in rows {
        m.entry(int(r, id_col))
            .or_default()
            .push((s(r, "meta_key"), s(r, "meta_value")));
    }
    Meta(m)
}

/// Whether the dump holds a WooCommerce store at all.
pub fn has_store(dump: &Dump) -> bool {
    dump.has("woocommerce_tax_rates") || dump.option("woocommerce_currency").is_some()
}

/// Reads a store from a dump. Errors only when the dump has no WooCommerce.
pub fn read(dump: &Dump) -> Result<Woo, String> {
    if !has_store(dump) {
        return Err("This dump has no WooCommerce store.".into());
    }
    let mut w = Woo::default();
    let decimals = dump
        .option("woocommerce_price_num_decimals")
        .and_then(|v| v.parse().ok())
        .unwrap_or(2u32);
    let currency = dump
        .option("woocommerce_currency")
        .unwrap_or("USD")
        .to_string();
    let m = |v: &str| Money::parse(v, decimals).unwrap_or(Money::ZERO);
    let calc_taxes = dump.option("woocommerce_calc_taxes") != Some("no");
    w.settings = Some(Settings {
        enabled: true,
        currency: currency.clone(),
        decimals,
        prices_include_tax: yes(dump.option("woocommerce_prices_include_tax")),
        round_at_subtotal: yes(dump.option("woocommerce_tax_round_at_subtotal")),
        notify_email: None,
    });
    if w.settings
        .as_ref()
        .is_some_and(|s| s.prices_include_tax || s.round_at_subtotal)
    {
        w.items.push(Item::reported(
            PLUGIN,
            "tax settings",
            "prices entered with tax, or tax rounded at the subtotal: imported, but the store can't sell until they're changed (the pricing pipeline doesn't do these yet)",
        ));
    }

    // Tax rates; a rate limited to postcodes or cities can't be applied as it was.
    let limited: BTreeSet<i64> = dump
        .rows("woocommerce_tax_rate_locations")
        .iter()
        .map(|r| int(r, "tax_rate_id"))
        .collect();
    for r in dump.rows("woocommerce_tax_rates") {
        let id = int(r, "tax_rate_id");
        let name = s(r, "tax_rate_name");
        let source = format!("tax rate {name} ({id})");
        if !calc_taxes {
            w.items.push(Item::reported(
                PLUGIN,
                source,
                "the store doesn't calculate tax",
            ));
            continue;
        }
        if limited.contains(&id) {
            w.items.push(Item::reported(
                PLUGIN,
                source,
                "limited to postcodes or cities, which tax rates here can't be",
            ));
            continue;
        }
        let Some(ppm) = cms_commerce::store::rate_ppm(&s(r, "tax_rate")) else {
            w.items
                .push(Item::reported(PLUGIN, source, "the rate isn't a number"));
            continue;
        };
        w.tax_rates.push(Rate {
            wp_id: id,
            country: s(r, "tax_rate_country").to_uppercase(),
            state: s(r, "tax_rate_state").to_uppercase(),
            rate_ppm: ppm,
            name,
            priority: int(r, "tax_rate_priority").max(1) as i32,
            compound: int(r, "tax_rate_compound") == 1,
            shipping: int(r, "tax_rate_shipping") == 1,
            class: s(r, "tax_rate_class"),
            position: int(r, "tax_rate_order") as i32,
        });
        w.items.push(Item::mapped(PLUGIN, source, "a tax rate"));
    }

    // Shipping zones; zone 0, the rest of the world, goes last.
    let mut zones: Vec<(i64, String, i64)> = dump
        .rows("woocommerce_shipping_zones")
        .iter()
        .map(|r| (int(r, "zone_id"), s(r, "zone_name"), int(r, "zone_order")))
        .collect();
    zones.push((0, "Everywhere else".into(), i64::MAX));
    zones.sort_by_key(|z| z.2);
    for (position, (zid, name, _)) in zones.into_iter().enumerate() {
        let mut locations = Vec::new();
        let mut unsupported = Vec::new();
        for l in dump
            .rows("woocommerce_shipping_zone_locations")
            .iter()
            .filter(|l| int(l, "zone_id") == zid)
        {
            match s(l, "location_type").as_str() {
                kind @ ("country" | "state" | "postcode") => {
                    locations.push((s(l, "location_code"), kind.to_string()))
                }
                other => unsupported.push(format!("{other} {}", s(l, "location_code"))),
            }
        }
        let zone_src = format!("shipping zone {name}");
        if !unsupported.is_empty() {
            w.items.push(Item::reported(
                PLUGIN,
                zone_src,
                format!(
                    "locations by {} aren't supported; the zone isn't imported",
                    unsupported.join(", ")
                ),
            ));
            continue;
        }
        let mut methods = Vec::new();
        let mut rows: Vec<&Row> = dump
            .rows("woocommerce_shipping_zone_methods")
            .iter()
            .filter(|r| int(r, "zone_id") == zid)
            .collect();
        rows.sort_by_key(|r| int(r, "method_order"));
        for r in rows {
            let (kind, instance) = (s(r, "method_id"), int(r, "instance_id"));
            let src = format!("{zone_src}: {kind}:{instance}");
            if int(r, "is_enabled") != 1 {
                w.items
                    .push(Item::reported(PLUGIN, src, "switched off in WooCommerce"));
                continue;
            }
            let settings = dump
                .option(&format!("woocommerce_{kind}_{instance}_settings"))
                .and_then(php_json)
                .unwrap_or(json!({}));
            let title = settings["title"].as_str().unwrap_or(&kind).to_string();
            let kind_of = match kind.as_str() {
                "flat_rate" => {
                    let cost = settings["cost"].as_str().unwrap_or("0").trim();
                    match Money::parse(if cost.is_empty() { "0" } else { cost }, decimals) {
                        Some(c) => Some(MethodKind::Flat {
                            cost: c,
                            taxable: settings["tax_status"].as_str() != Some("none"),
                        }),
                        None => {
                            w.items.push(Item::reported(
                                PLUGIN,
                                src.clone(),
                                format!(
                                    "the cost formula “{cost}” isn't supported; set a fixed cost"
                                ),
                            ));
                            None
                        }
                    }
                }
                "free_shipping" => Some(MethodKind::Free {
                    requires: match settings["requires"].as_str().unwrap_or("") {
                        "min_amount" => FreeRequires::MinAmount,
                        "coupon" => FreeRequires::Coupon,
                        "either" => FreeRequires::Either,
                        "both" => FreeRequires::Both,
                        _ => FreeRequires::Nothing,
                    },
                    min_amount: m(settings["min_amount"].as_str().unwrap_or("0")),
                    ignore_discounts: settings["ignore_discounts"].as_str() == Some("yes"),
                }),
                other => {
                    w.items.push(Item::reported(
                        PLUGIN,
                        src.clone(),
                        format!(
                            "{other} isn't a shipping method here (flat rate and free shipping are)"
                        ),
                    ));
                    None
                }
            };
            if let Some(k) = kind_of {
                methods.push(Method {
                    id: format!("{kind}:{instance}"),
                    title,
                    kind: k,
                });
                w.items.push(Item::mapped(PLUGIN, src, "a shipping method"));
            }
        }
        if zid == 0 && methods.is_empty() {
            continue;
        }
        w.zones.push(Zone {
            wp_id: zid,
            name,
            position: position as i32,
            locations,
            methods,
        });
        w.items
            .push(Item::mapped(PLUGIN, zone_src, "a shipping zone"));
    }

    let posts = dump.rows("posts");
    let pmeta = meta_of(dump.rows("postmeta"), "post_id");

    // Coupons.
    for p in posts
        .iter()
        .filter(|p| s(p, "post_type") == "shop_coupon" && s(p, "post_status") != "trash")
    {
        let id = int(p, "ID");
        let code = s(p, "post_title").trim().to_lowercase();
        let src = format!("coupon {code}");
        let amount = pmeta.get(id, "coupon_amount").unwrap_or("0");
        let kind = match pmeta.get(id, "discount_type").unwrap_or("fixed_cart") {
            "percent" => cms_commerce::store::rate_ppm(amount).map(CouponKind::Percent),
            "fixed_cart" => Money::parse(amount, decimals).map(CouponKind::FixedCart),
            "fixed_product" => Money::parse(amount, decimals).map(CouponKind::FixedProduct),
            other => {
                w.items.push(Item::reported(
                    PLUGIN,
                    src,
                    format!("the discount type {other} isn't supported"),
                ));
                continue;
            }
        };
        let Some(kind) = kind else {
            w.items
                .push(Item::reported(PLUGIN, src, "the amount isn't a number"));
            continue;
        };
        // Restrictions this store can't apply: in, but switched off.
        let set = |k: &str| {
            pmeta.get(id, k).is_some_and(|v| {
                let v = v.trim();
                !(v.is_empty() || v == "0" || v == "a:0:{}" || v == "no")
            })
        };
        let restrictions: Vec<&str> = [
            "date_expires",
            "usage_limit",
            "usage_limit_per_user",
            "limit_usage_to_x_items",
            "product_ids",
            "exclude_product_ids",
            "product_categories",
            "exclude_product_categories",
            "minimum_amount",
            "maximum_amount",
            "customer_email",
        ]
        .into_iter()
        .filter(|k| set(k))
        .collect();
        let enabled = restrictions.is_empty() && s(p, "post_status") == "publish";
        if restrictions.is_empty() {
            w.items.push(Item::mapped(PLUGIN, src, "a coupon"));
        } else {
            w.items.push(Item::reported(
                PLUGIN,
                src,
                format!(
                    "imported switched off: its {} can't be applied here",
                    restrictions.join(", ")
                ),
            ));
        }
        w.coupons.push(Coupon {
            wp_id: id,
            code,
            kind,
            free_shipping: yes(pmeta.get(id, "free_shipping")),
            exclude_sale_items: yes(pmeta.get(id, "exclude_sale_items")),
            individual_use: yes(pmeta.get(id, "individual_use")),
            enabled,
            usage_count: pmeta
                .get(id, "usage_count")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        });
    }

    // Products and their variations. The product's type is a term.
    let terms: HashMap<i64, (String, String)> = dump
        .rows("terms")
        .iter()
        .map(|t| (int(t, "term_id"), (s(t, "slug"), s(t, "name"))))
        .collect();
    let taxonomies: HashMap<i64, (i64, String)> = dump
        .rows("term_taxonomy")
        .iter()
        .map(|t| {
            (
                int(t, "term_taxonomy_id"),
                (int(t, "term_id"), s(t, "taxonomy")),
            )
        })
        .collect();
    let mut product_type: HashMap<i64, String> = HashMap::new();
    for r in dump.rows("term_relationships") {
        if let Some((term, tax)) = taxonomies.get(&int(r, "term_taxonomy_id"))
            && tax == "product_type"
            && let Some((slug, _)) = terms.get(term)
        {
            product_type.insert(int(r, "object_id"), slug.clone());
        }
    }
    let term_name = |taxonomy: &str, slug: &str| -> String {
        taxonomies
            .values()
            .filter(|(_, t)| t == taxonomy)
            .filter_map(|(id, _)| terms.get(id))
            .find(|(s, _)| s == slug)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| slug.to_string())
    };
    let attribute_label: HashMap<String, String> = dump
        .rows("woocommerce_attribute_taxonomies")
        .iter()
        .map(|r| {
            (
                format!("pa_{}", s(r, "attribute_name")),
                s(r, "attribute_label"),
            )
        })
        .collect();
    let variant_of = |p: &Row,
                      title: String,
                      values: BTreeMap<String, String>,
                      position: i32|
     -> Result<Variant, String> {
        let id = int(p, "ID");
        let price = pmeta.get(id, "_regular_price").unwrap_or("").trim();
        if price.is_empty() {
            return Err("it has no price".into());
        }
        let price = Money::parse(price, decimals).ok_or("the price isn't a number")?;
        let sale = pmeta
            .get(id, "_sale_price")
            .filter(|v| !v.trim().is_empty())
            .and_then(|v| Money::parse(v, decimals));
        let scheduled = pmeta
            .get(id, "_sale_price_dates_from")
            .is_some_and(|v| !v.is_empty())
            || pmeta
                .get(id, "_sale_price_dates_to")
                .is_some_and(|v| !v.is_empty());
        let stock = (pmeta.get(id, "_manage_stock") == Some("yes")).then(|| {
            let n = pmeta
                .get(id, "_stock")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0) as i32;
            let policy = if pmeta.get(id, "_backorders").is_some_and(|v| v != "no") {
                "allow_backorder"
            } else {
                "deny"
            };
            (n, policy.to_string())
        });
        let unit = dump.option("woocommerce_weight_unit").unwrap_or("kg");
        let weight_g = pmeta
            .get(id, "_weight")
            .and_then(|v| v.parse::<f64>().ok())
            .map(|w| {
                (w * match unit {
                    "g" => 1.0,
                    "lbs" => 453.592,
                    "oz" => 28.3495,
                    _ => 1000.0,
                })
                .round() as i64
            });
        Ok(Variant {
            wp_id: id,
            title,
            sku: pmeta.get(id, "_sku").unwrap_or("").trim().to_string(),
            option_values: values,
            price,
            // A scheduled sale isn't supported: the regular price stands.
            sale_price: if scheduled {
                None
            } else {
                sale.filter(|s| *s < price)
            },
            requires_shipping: pmeta.get(id, "_virtual") != Some("yes"),
            weight_g,
            position,
            stock,
            published: s(p, "post_status") == "publish",
        })
    };
    for p in posts.iter().filter(|p| {
        s(p, "post_type") == "product"
            && matches!(
                s(p, "post_status").as_str(),
                "publish" | "draft" | "private" | "pending"
            )
    }) {
        let id = int(p, "ID");
        let title = s(p, "post_title");
        let src = format!("product {title} ({id})");
        let kind = product_type
            .get(&id)
            .cloned()
            .unwrap_or_else(|| "simple".into());
        let taxable = pmeta.get(id, "_tax_status") != Some("none");
        let tax_class = pmeta.get(id, "_tax_class").unwrap_or("").to_string();
        let mut product = Product {
            wp_id: id,
            title: title.clone(),
            slug: s(p, "post_name"),
            content: s(p, "post_content"),
            excerpt: s(p, "post_excerpt"),
            status: if s(p, "post_status") == "publish" {
                "published".into()
            } else {
                "draft".into()
            },
            kind: kind.clone(),
            taxable,
            tax_class,
            options: Vec::new(),
            variants: Vec::new(),
        };
        match kind.as_str() {
            "simple" => match variant_of(p, title.clone(), BTreeMap::new(), 0) {
                Ok(v) => product.variants.push(v),
                Err(why) => {
                    w.items
                        .push(Item::reported(PLUGIN, src, format!("not imported: {why}")));
                    continue;
                }
            },
            "variable" => {
                // The options shoppers choose between, by label.
                let attrs = pmeta
                    .get(id, "_product_attributes")
                    .and_then(php_json)
                    .unwrap_or(json!({}));
                let mut names: BTreeMap<String, String> = BTreeMap::new();
                for (key, a) in attrs.as_object().into_iter().flatten() {
                    if a["is_variation"].as_i64().unwrap_or(0) != 1
                        && a["is_variation"] != json!(true)
                    {
                        continue;
                    }
                    let label = attribute_label
                        .get(key)
                        .cloned()
                        .unwrap_or_else(|| a["name"].as_str().unwrap_or(key).to_string());
                    names.insert(key.clone(), label.clone());
                    let values: Vec<String> = if a["is_taxonomy"].as_i64() == Some(1) {
                        let mut v: Vec<String> = dump
                            .rows("term_relationships")
                            .iter()
                            .filter(|r| int(r, "object_id") == id)
                            .filter_map(|r| taxonomies.get(&int(r, "term_taxonomy_id")))
                            .filter(|(_, t)| t == key)
                            .filter_map(|(t, _)| terms.get(t).map(|(_, n)| n.clone()))
                            .collect();
                        v.sort();
                        v
                    } else {
                        a["value"]
                            .as_str()
                            .unwrap_or("")
                            .split('|')
                            .map(|v| v.trim().to_string())
                            .filter(|v| !v.is_empty())
                            .collect()
                    };
                    product
                        .options
                        .push(json!({ "name": label, "values": values }));
                }
                let mut vars: Vec<&Row> = posts
                    .iter()
                    .filter(|v| {
                        s(v, "post_type") == "product_variation"
                            && int(v, "post_parent") == id
                            && s(v, "post_status") != "trash"
                    })
                    .collect();
                vars.sort_by_key(|v| (int(v, "menu_order"), int(v, "ID")));
                for (i, v) in vars.into_iter().enumerate() {
                    let vid = int(v, "ID");
                    let mut values = BTreeMap::new();
                    let mut any = false;
                    for (k, val) in pmeta.all(vid) {
                        let Some(attr) = k.strip_prefix("attribute_") else {
                            continue;
                        };
                        if val.is_empty() {
                            any = true;
                            continue;
                        }
                        let label = names.get(attr).cloned().unwrap_or_else(|| attr.to_string());
                        let shown = if attr.starts_with("pa_") {
                            term_name(attr, val)
                        } else {
                            val.clone()
                        };
                        values.insert(label, shown);
                    }
                    let vsrc = format!("variation {} of {title}", vid);
                    if any {
                        w.items.push(Item::reported(PLUGIN, vsrc, "it's for “any” value of an option, which a variant can't be; make one per value"));
                        continue;
                    }
                    let vtitle = values.values().cloned().collect::<Vec<_>>().join(" / ");
                    match variant_of(
                        v,
                        if vtitle.is_empty() {
                            s(v, "post_title")
                        } else {
                            vtitle
                        },
                        values,
                        i as i32,
                    ) {
                        Ok(variant) => {
                            w.items.push(Item::mapped(PLUGIN, vsrc, "a variant"));
                            product.variants.push(variant);
                        }
                        Err(why) => w.items.push(Item::reported(
                            PLUGIN,
                            vsrc,
                            format!("not imported: {why}"),
                        )),
                    }
                }
                if product.variants.is_empty() {
                    w.items.push(Item::reported(
                        PLUGIN,
                        src,
                        "not imported: no variation could be",
                    ));
                    continue;
                }
            }
            other => {
                w.items.push(Item::reported(
                    PLUGIN,
                    src,
                    format!("{other} products aren't supported (simple and variable are)"),
                ));
                continue;
            }
        }
        // A SKU is how a variant is found; make one for any without.
        for v in &mut product.variants {
            if v.sku.is_empty() {
                v.sku = format!("WC-{}", v.wp_id);
            }
        }
        w.items.push(Item::mapped(
            PLUGIN,
            src,
            format!(
                "a {kind} product with {} variant(s)",
                product.variants.len()
            ),
        ));
        w.products.push(product);
    }

    // Orders, from the authoritative storage.
    let hpos_on = dump.option("woocommerce_custom_orders_table_enabled") == Some("yes");
    let hpos_rows = dump
        .rows("wc_orders")
        .iter()
        .filter(|r| s(r, "type") == "shop_order")
        .count();
    let post_rows = posts
        .iter()
        .filter(|p| s(p, "post_type") == "shop_order")
        .count();
    let storage = if hpos_on && dump.has("wc_orders") {
        Storage::Hpos
    } else {
        Storage::Legacy
    };
    w.storage = Some(storage);
    let (ours, other, other_name) = match storage {
        Storage::Hpos => (hpos_rows, post_rows, "legacy posts"),
        Storage::Legacy => (post_rows, hpos_rows, "HPOS tables"),
    };
    if other > 0 && other != ours {
        w.items.push(Item::reported(
            PLUGIN,
            "order storage",
            format!("{ours} orders read from the authoritative storage; the {other_name} have {other} (sync can lag): those aren't imported"),
        ));
    }
    let items = dump.rows("woocommerce_order_items");
    let imeta = meta_of(dump.rows("woocommerce_order_itemmeta"), "order_item_id");
    let raw = match storage {
        Storage::Hpos => hpos_orders(dump, &m),
        Storage::Legacy => legacy_orders(posts, &pmeta, &m),
    };
    let parse_list = |v: &str| php_json(v).unwrap_or(Value::Null);
    let product_sku = |pid: i64| -> Option<String> {
        pmeta
            .get(pid, "_sku")
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    for mut o in raw {
        let src = format!("order {}", o.wp_id);
        if o.wc_status == "checkout-draft" || o.wc_status == "trash" {
            w.items.push(Item::reported(
                PLUGIN,
                src,
                format!("a {} order isn't imported", o.wc_status),
            ));
            continue;
        }
        let mut lines_total = 0i64;
        for it in items.iter().filter(|i| int(i, "order_id") == o.wp_id) {
            let iid = int(it, "order_item_id");
            let get = |k: &str| imeta.get(iid, k).unwrap_or("");
            let name = s(it, "order_item_name");
            match s(it, "order_item_type").as_str() {
                "line_item" => {
                    let pid = get("_variation_id").parse::<i64>().ok().filter(|v| *v > 0).or_else(|| get("_product_id").parse().ok()).unwrap_or(0);
                    let (total, tax) = (m(get("_line_total")).0, m(get("_line_tax")).0);
                    lines_total += total;
                    o.lines.push(json!({
                        "title": name, "wp_product": pid, "sku": product_sku(pid),
                        "qty": get("_qty").parse::<i64>().unwrap_or(0),
                        "subtotal": m(get("_line_subtotal")).0, "subtotal_tax": m(get("_line_subtotal_tax")).0,
                        "total": total, "tax": tax, "taxes": parse_list(get("_line_tax_data")),
                    }));
                }
                "shipping" => o.shipping_lines.push(json!({
                    "method": format!("{}:{}", get("method_id"), get("instance_id")), "title": name,
                    "cost": m(get("cost")).0, "tax": m(get("total_tax")).0,
                })),
                "fee" => {
                    let total = m(get("_line_total")).0;
                    lines_total += total;
                    o.fee_lines.push(json!({ "title": name, "total": total, "tax": m(get("_line_tax")).0 }));
                }
                "coupon" => o.discount_lines.push(json!({
                    "code": name.to_lowercase(), "amount": m(get("discount_amount")).0, "tax": m(get("discount_amount_tax")).0,
                })),
                "tax" => o.tax_lines.push(json!({
                    "rate_id": get("rate_id").parse::<i64>().unwrap_or(0), "label": get("label"),
                    "amount": m(get("tax_amount")).0 + m(get("shipping_tax_amount")).0,
                    "compound": get("compound") == "1",
                })),
                other => w.items.push(Item::reported(PLUGIN, format!("{src}: {other} item {name}"), "this kind of order item isn't kept")),
            }
        }
        o.subtotal = o
            .lines
            .iter()
            .map(|l| l["subtotal"].as_i64().unwrap_or(0))
            .sum();
        // As recorded: checked, never corrected.
        let sum = lines_total + o.shipping_total + o.tax_total;
        let refunds: i64 = o
            .refunds
            .iter()
            .map(|r| r["amount"].as_i64().unwrap_or(0))
            .sum();
        o.refunded_total = refunds.min(o.total);
        if sum != o.total {
            w.items.push(Item::reported(PLUGIN, src.clone(), format!("its items, shipping and tax come to {sum}, but its total is {}: imported as recorded", o.total)));
        }
        o.status = match (o.wc_status.as_str(), o.refunded_total) {
            ("refunded", _) => "refunded",
            ("completed", r) if r > 0 && r < o.total => "partially_refunded",
            ("processing", r) if r > 0 && r < o.total => "partially_refunded",
            ("completed", _) => "fulfilled",
            ("processing", _) => "paid",
            ("on-hold", _) => "awaiting_payment",
            ("pending", _) => "pending",
            ("cancelled", _) => "cancelled",
            ("failed", _) => "failed",
            _ => "pending",
        }
        .into();
        if !matches!(
            o.wc_status.as_str(),
            "refunded"
                | "completed"
                | "processing"
                | "on-hold"
                | "pending"
                | "cancelled"
                | "failed"
        ) {
            w.items.push(Item::reported(
                PLUGIN,
                src.clone(),
                format!("the custom status {} is kept as pending", o.wc_status),
            ));
        }
        w.items.push(Item::mapped(
            PLUGIN,
            src,
            format!("an order ({}, as recorded)", o.status),
        ));
        w.orders.push(o);
    }

    // Customers: registered ones, and guests by their order email.
    let mut customers: BTreeMap<String, Customer> = BTreeMap::new();
    let users = dump.rows("users");
    let umeta = meta_of(dump.rows("usermeta"), "user_id");
    let cap_key = format!("{}capabilities", dump.prefix);
    for u in users {
        let id = int(u, "ID");
        let caps = umeta.get(id, &cap_key).unwrap_or("");
        let ordered = w.orders.iter().any(|o| o.wp_user == Some(id));
        if !caps.contains("\"customer\"") && !ordered {
            continue;
        }
        let address = |kind: &str| -> Option<Value> {
            let g = |k: &str| {
                umeta
                    .get(id, &format!("{kind}_{k}"))
                    .unwrap_or("")
                    .to_string()
            };
            let a = json!({
                "name": format!("{} {}", g("first_name"), g("last_name")).trim(), "line1": g("address_1"), "line2": g("address_2"),
                "city": g("city"), "state": g("state"), "postcode": g("postcode"), "country": g("country"), "phone": g("phone"),
            });
            (!g("address_1").is_empty() || !g("country").is_empty()).then_some(a)
        };
        let email = s(u, "user_email").to_lowercase();
        let name = format!(
            "{} {}",
            umeta.get(id, "first_name").unwrap_or(""),
            umeta.get(id, "last_name").unwrap_or("")
        )
        .trim()
        .to_string();
        customers.insert(
            email.clone(),
            Customer {
                email,
                name: if name.is_empty() {
                    s(u, "display_name")
                } else {
                    name
                },
                wp_user: Some(id),
                billing: address("billing"),
                shipping: address("shipping"),
            },
        );
    }
    for o in &w.orders {
        let email = o.email.to_lowercase();
        if email.is_empty() || customers.contains_key(&email) {
            continue;
        }
        let name = o
            .billing
            .as_ref()
            .and_then(|b| b["name"].as_str())
            .unwrap_or("")
            .to_string();
        customers.insert(
            email.clone(),
            Customer {
                email,
                name,
                wp_user: None,
                billing: o.billing.clone(),
                shipping: o.shipping.clone(),
            },
        );
    }
    w.customers = customers.into_values().collect();
    let _ = currency;
    Ok(w)
}

/// An address from WooCommerce's parts (`first_name`, `address_1`, …), by `get`.
fn address_json(get: impl Fn(&str) -> String) -> Option<Value> {
    let (first, a1, country) = (get("first_name"), get("address_1"), get("country"));
    if a1.is_empty() && country.is_empty() && first.is_empty() {
        return None;
    }
    Some(json!({
        "name": format!("{first} {}", get("last_name")).trim(), "line1": a1, "line2": get("address_2"),
        "city": get("city"), "state": get("state"), "postcode": get("postcode"), "country": country,
        "phone": get("phone"),
    }))
}

fn blank_order(wp_id: i64) -> Order {
    Order {
        wp_id,
        wc_status: String::new(),
        status: String::new(),
        currency: String::new(),
        email: String::new(),
        wp_user: None,
        billing: None,
        shipping: None,
        lines: Vec::new(),
        shipping_lines: Vec::new(),
        fee_lines: Vec::new(),
        tax_lines: Vec::new(),
        discount_lines: Vec::new(),
        subtotal: 0,
        discount_total: 0,
        shipping_total: 0,
        tax_total: 0,
        total: 0,
        refunded_total: 0,
        refunds: Vec::new(),
        prices_include_tax: false,
        payment_method: None,
        transaction_id: None,
        note: None,
        created_at: None,
        paid_at: None,
    }
}

/// Orders from the HPOS tables (`OrdersTableDataStore`'s schema, 11.2.1 [V]).
fn hpos_orders(dump: &Dump, m: &dyn Fn(&str) -> Money) -> Vec<Order> {
    let rows = dump.rows("wc_orders");
    let addresses = dump.rows("wc_order_addresses");
    let ops: HashMap<i64, &Row> = dump
        .rows("wc_order_operational_data")
        .iter()
        .map(|r| (int(r, "order_id"), r))
        .collect();
    let ometa = meta_of(dump.rows("wc_orders_meta"), "order_id");
    let address = |id: i64, kind: &str| {
        addresses
            .iter()
            .find(|a| int(a, "order_id") == id && s(a, "address_type") == kind)
            .and_then(|a| address_json(|k| s(a, k)))
    };
    let mut out = Vec::new();
    for r in rows.iter().filter(|r| s(r, "type") == "shop_order") {
        let id = int(r, "id");
        let op = ops.get(&id);
        let opv = |k: &str| op.map(|o| s(o, k)).unwrap_or_default();
        let mut o = blank_order(id);
        o.wc_status = s(r, "status").trim_start_matches("wc-").to_string();
        o.currency = s(r, "currency");
        o.email = s(r, "billing_email").to_lowercase();
        o.wp_user = Some(int(r, "customer_id")).filter(|u| *u > 0);
        o.billing = address(id, "billing");
        o.shipping = address(id, "shipping");
        o.total = m(&s(r, "total_amount")).0;
        // `tax_amount` is the items' tax; shipping's is kept apart.
        o.tax_total = m(&s(r, "tax_amount")).0 + m(&opv("shipping_tax_amount")).0;
        o.shipping_total = m(&opv("shipping_total_amount")).0;
        o.discount_total = m(&opv("discount_total_amount")).0;
        o.prices_include_tax = opv("prices_include_tax") == "1";
        o.payment_method = Some(s(r, "payment_method_title")).filter(|v| !v.is_empty());
        o.transaction_id = Some(s(r, "transaction_id")).filter(|v| !v.is_empty());
        o.note = Some(s(r, "customer_note")).filter(|v| !v.is_empty());
        o.created_at = gmt(&s(r, "date_created_gmt"));
        o.paid_at = gmt(&opv("date_paid_gmt"));
        for f in rows
            .iter()
            .filter(|f| s(f, "type") == "shop_order_refund" && int(f, "parent_order_id") == id)
        {
            let rid = int(f, "id");
            let amount = ometa
                .get(rid, "_refund_amount")
                .map(m)
                .unwrap_or_else(|| Money(m(&s(f, "total_amount")).0.abs()));
            o.refunds.push(json!({
                "wp_id": rid, "amount": amount.0, "reason": ometa.get(rid, "_refund_reason").unwrap_or(""),
                "at": gmt(&s(f, "date_created_gmt")),
            }));
        }
        out.push(o);
    }
    out.sort_by_key(|o| o.wp_id);
    out
}

/// Orders from `shop_order` posts and their meta.
fn legacy_orders(posts: &[Row], meta: &Meta, m: &dyn Fn(&str) -> Money) -> Vec<Order> {
    let mut out = Vec::new();
    for p in posts.iter().filter(|p| s(p, "post_type") == "shop_order") {
        let id = int(p, "ID");
        let g = |k: &str| meta.get(id, k).unwrap_or("").to_string();
        let address = |kind: &str| address_json(|k| g(&format!("_{kind}_{k}")));
        let mut o = blank_order(id);
        o.wc_status = s(p, "post_status").trim_start_matches("wc-").to_string();
        o.currency = g("_order_currency");
        o.email = g("_billing_email").to_lowercase();
        o.wp_user = g("_customer_user").parse().ok().filter(|u: &i64| *u > 0);
        o.billing = address("billing");
        o.shipping = address("shipping");
        o.total = m(&g("_order_total")).0;
        o.tax_total = m(&g("_order_tax")).0 + m(&g("_order_shipping_tax")).0;
        o.shipping_total = m(&g("_order_shipping")).0;
        o.discount_total = m(&g("_cart_discount")).0;
        o.prices_include_tax = g("_prices_include_tax") == "yes";
        o.payment_method = Some(g("_payment_method_title")).filter(|v| !v.is_empty());
        o.transaction_id = Some(g("_transaction_id")).filter(|v| !v.is_empty());
        o.note = Some(s(p, "post_excerpt")).filter(|v| !v.is_empty());
        o.created_at = gmt(&s(p, "post_date_gmt"));
        o.paid_at = g("_date_paid")
            .parse::<i64>()
            .ok()
            .and_then(|t| DateTime::from_timestamp(t, 0))
            .or_else(|| gmt(&g("_paid_date")));
        for f in posts
            .iter()
            .filter(|f| s(f, "post_type") == "shop_order_refund" && int(f, "post_parent") == id)
        {
            let rid = int(f, "ID");
            o.refunds.push(json!({
                "wp_id": rid, "amount": m(meta.get(rid, "_refund_amount").unwrap_or("0")).0,
                "reason": meta.get(rid, "_refund_reason").unwrap_or(""), "at": gmt(&s(f, "post_date_gmt")),
            }));
        }
        out.push(o);
    }
    out.sort_by_key(|o| o.wp_id);
    out
}

/// What an import did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub storage: Option<Storage>,
    pub tax_rates: usize,
    pub zones: usize,
    pub coupons: usize,
    pub products: usize,
    pub variants: usize,
    pub customers: usize,
    pub orders: usize,
    /// Rows already imported by an earlier run.
    pub unchanged: usize,
    pub items: Vec<Item>,
}

/// Writes `w` to the store. Rows that came from WooCommerce before (by their
/// origin) are left as they are; the store's settings are only set while it
/// has no orders.
pub async fn apply(state: &AppState, actor: &Actor, w: &Woo) -> ApiResult<Report> {
    let mut report = Report {
        storage: w.storage,
        items: w.items.clone(),
        ..Report::default()
    };
    let origin = |id: i64| format!("woocommerce:{id}");
    let mut tx = state.pool.begin().await?;
    if let Some(s) = &w.settings {
        let orders: i64 = sqlx::query_scalar("SELECT count(*) FROM commerce_orders")
            .fetch_one(&mut *tx)
            .await?;
        if orders == 0 {
            let enabled = super::settings(&mut tx).await?.enabled;
            super::save_settings(
                &mut tx,
                &Settings {
                    enabled,
                    ..s.clone()
                },
            )
            .await?;
        }
    }
    for r in &w.tax_rates {
        let n = sqlx::query(
            "INSERT INTO commerce_tax_rates (country, state, rate_ppm, name, priority, compound, shipping, class, position, origin)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) ON CONFLICT (origin) DO NOTHING",
        )
        .bind(&r.country)
        .bind(&r.state)
        .bind(r.rate_ppm)
        .bind(&r.name)
        .bind(r.priority)
        .bind(r.compound)
        .bind(r.shipping)
        .bind(&r.class)
        .bind(r.position)
        .bind(origin(r.wp_id))
        .execute(&mut *tx)
        .await?
        .rows_affected();
        count(&mut report.tax_rates, &mut report.unchanged, n);
    }
    for z in &w.zones {
        let n = sqlx::query(
            "INSERT INTO commerce_shipping_zones (name, position, locations, methods, origin)
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT (origin) DO NOTHING",
        )
        .bind(&z.name)
        .bind(z.position)
        .bind(json!(z.locations))
        .bind(json!(z.methods))
        .bind(format!("woocommerce:zone:{}", z.wp_id))
        .execute(&mut *tx)
        .await?
        .rows_affected();
        count(&mut report.zones, &mut report.unchanged, n);
    }
    for c in &w.coupons {
        let n = sqlx::query(
            "INSERT INTO commerce_coupons (code, discount, free_shipping, exclude_sale_items, individual_use, enabled, usage_count, origin)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT DO NOTHING",
        )
        .bind(&c.code)
        .bind(json!(c.kind))
        .bind(c.free_shipping)
        .bind(c.exclude_sale_items)
        .bind(c.individual_use)
        .bind(c.enabled)
        .bind(c.usage_count.max(0))
        .bind(origin(c.wp_id))
        .execute(&mut *tx)
        .await?
        .rows_affected();
        count(&mut report.coupons, &mut report.unchanged, n);
    }
    // Customers, linked to an account imported from the same site.
    let mut customer_ids: HashMap<String, Uuid> = HashMap::new();
    for c in &w.customers {
        let user: Option<Uuid> = match c.wp_user {
            Some(id) => sqlx::query_scalar(
                "SELECT target_id FROM import_id_map WHERE wp_type IN ('user', 'author') AND wp_id = $1 AND target_type = 'user' LIMIT 1",
            )
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?,
            None => None,
        };
        let (id, inserted): (Uuid, bool) = sqlx::query_as(
            "INSERT INTO commerce_customers (id, email, name, user_id, addresses, origin) VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (email) DO UPDATE SET user_id = COALESCE(commerce_customers.user_id, EXCLUDED.user_id)
             RETURNING id, (xmax = 0)",
        )
        .bind(Uuid::now_v7())
        .bind(&c.email)
        .bind(&c.name)
        .bind(user)
        .bind(json!({ "billing": c.billing, "shipping": c.shipping }))
        .bind(c.wp_user.map(|u| format!("woocommerce:user:{u}")).unwrap_or_else(|| format!("woocommerce:guest:{}", c.email)))
        .fetch_one(&mut *tx)
        .await?;
        count(
            &mut report.customers,
            &mut report.unchanged,
            u64::from(inserted),
        );
        customer_ids.insert(c.email.clone(), id);
    }
    tx.commit().await?;

    // Products and variants, as content, each in its own transaction.
    let mut variant_ids: HashMap<i64, Uuid> = HashMap::new();
    let writer = Writer::User(actor);
    for p in &w.products {
        let mut tx = state.pool.begin().await?;
        let existing: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM obj_commerce_product WHERE ext->>'origin' = $1")
                .bind(origin(p.wp_id))
                .fetch_optional(&mut *tx)
                .await?;
        let product_id = match existing {
            Some(id) => {
                report.unchanged += 1;
                id
            }
            None => {
                let mut input = serde_json::Map::new();
                input.insert("title".into(), json!(p.title));
                if !p.slug.is_empty() {
                    input.insert("slug".into(), json!(p.slug));
                }
                input.insert("excerpt".into(), json!(strip_tags(&p.excerpt)));
                let body = cms_wp::convert_content(
                    &p.content,
                    &cms_wp::ConvertContext {
                        attachments: &cms_wp::AttachmentIndex::default(),
                        post_id: p.wp_id as u64,
                        reusable: None,
                    },
                );
                input.insert("body".into(), body.doc);
                input.insert(
                    "kind".into(),
                    json!(if p.kind == "variable" {
                        "variable"
                    } else {
                        "simple"
                    }),
                );
                input.insert("options".into(), json!(p.options));
                input.insert(
                    "tax_status".into(),
                    json!(if p.taxable { "taxable" } else { "none" }),
                );
                input.insert("tax_class".into(), json!(p.tax_class));
                input.insert("status".into(), json!(p.status));
                let created =
                    match objects::create_in(&mut tx, state, &writer, "commerce.product", &input)
                        .await
                    {
                        Ok(v) => v,
                        // A slug that's taken: let one be made from the title.
                        Err(e) if e.fields.contains_key("slug") => {
                            input.remove("slug");
                            objects::create_in(&mut tx, state, &writer, "commerce.product", &input)
                                .await?
                        }
                        Err(e) => return Err(e),
                    };
                let id: Uuid = created["id"]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| ApiError::internal("no id"))?;
                let mut ext = serde_json::Map::new();
                ext.insert("origin".into(), json!(origin(p.wp_id)));
                objects::merge_ext_in(&mut tx, state, "commerce.product", id, &ext).await?;
                report.products += 1;
                id
            }
        };
        for v in &p.variants {
            let existing: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM obj_commerce_variant WHERE ext->>'origin' = $1")
                    .bind(origin(v.wp_id))
                    .fetch_optional(&mut *tx)
                    .await?;
            if let Some(id) = existing {
                variant_ids.insert(v.wp_id, id);
                report.unchanged += 1;
                continue;
            }
            let mut input = serde_json::Map::new();
            input.insert("title".into(), json!(v.title));
            input.insert("product".into(), json!(product_id));
            input.insert("sku".into(), json!(v.sku));
            input.insert("option_values".into(), json!(v.option_values));
            input.insert("price".into(), json!(v.price.0));
            input.insert("sale_price".into(), json!(v.sale_price.map(|m| m.0)));
            input.insert("requires_shipping".into(), json!(v.requires_shipping));
            input.insert("weight_g".into(), json!(v.weight_g));
            input.insert("position".into(), json!(v.position));
            input.insert(
                "status".into(),
                json!(if v.published && p.status == "published" {
                    "published"
                } else {
                    "draft"
                }),
            );
            let created =
                objects::create_in(&mut tx, state, &writer, "commerce.variant", &input).await?;
            let id: Uuid = created["id"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| ApiError::internal("no id"))?;
            let mut ext = serde_json::Map::new();
            ext.insert("origin".into(), json!(origin(v.wp_id)));
            objects::merge_ext_in(&mut tx, state, "commerce.variant", id, &ext).await?;
            if let Some((on_hand, policy)) = &v.stock {
                super::inventory::set(&mut tx, id, Some((*on_hand, policy, None)), Some(actor.id))
                    .await?;
            }
            variant_ids.insert(v.wp_id, id);
            report.variants += 1;
        }
        tx.commit().await?;
    }

    // Orders, as recorded.
    for o in &w.orders {
        let lines: Vec<Value> = o
            .lines
            .iter()
            .map(|l| {
                let mut l = l.clone();
                let wp = l["wp_product"].as_i64().unwrap_or(0);
                l["variant"] = json!(variant_ids.get(&wp));
                l["unit_price"] = json!(
                    l["subtotal"].as_i64().unwrap_or(0) / l["qty"].as_i64().unwrap_or(1).max(1)
                );
                l
            })
            .collect();
        let mut tx = state.pool.begin().await?;
        let id: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO commerce_orders (id, status, currency, customer_id, email, billing_address, shipping_address,
                lines, shipping_lines, tax_lines, discount_lines, subtotal, discount_total, shipping_total, tax_total,
                total, refunded_total, prices_include_tax, payment_provider, payment_ref, source, origin, note,
                created_at, updated_at, paid_at, stock_released)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20,
                     'import:woocommerce', $21, $22, COALESCE($23, now()), now(), $24, true)
             ON CONFLICT (origin) DO NOTHING RETURNING id",
        )
        .bind(Uuid::now_v7())
        .bind(&o.status)
        .bind(if o.currency.is_empty() { w.settings.as_ref().map_or("USD", |s| s.currency.as_str()) } else { o.currency.as_str() })
        .bind(customer_ids.get(&o.email))
        .bind(&o.email)
        .bind(o.billing.as_ref().map(Json))
        .bind(o.shipping.as_ref().map(Json))
        .bind(Json(&lines))
        .bind(Json(&o.shipping_lines))
        .bind(Json(&o.tax_lines))
        .bind(Json(&o.discount_lines))
        .bind(o.subtotal.max(0))
        .bind(o.discount_total.max(0))
        .bind(o.shipping_total.max(0))
        .bind(o.tax_total.max(0))
        .bind(o.total.max(0))
        .bind(o.refunded_total.clamp(0, o.total.max(0)))
        .bind(o.prices_include_tax)
        .bind(&o.payment_method)
        // The payment reference is the gateway's; kept for the record, not
        // as a session (the unique index covers provider + ref).
        .bind(o.transaction_id.as_ref().map(|t| format!("woocommerce:{}:{t}", o.wp_id)))
        .bind(origin(o.wp_id))
        .bind(&o.note)
        .bind(o.created_at)
        .bind(o.paid_at)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(id) = id else {
            report.unchanged += 1;
            continue;
        };
        super::orders::event(
            &mut tx,
            id,
            "imported",
            json!({ "from": "woocommerce", "wp_id": o.wp_id, "status": o.wc_status }),
            Some(actor.id),
        )
        .await?;
        for r in &o.refunds {
            super::orders::event(&mut tx, id, "refunded", json!({ "key": format!("woocommerce:{}", r["wp_id"]), "amount": r["amount"], "reason": r["reason"], "imported": true }), Some(actor.id)).await?;
        }
        tx.commit().await?;
        report.orders += 1;
    }
    crate::audit::record(&state.pool, Some(actor.id), "commerce.woocommerce_imported", None, json!({
        "storage": report.storage, "products": report.products, "variants": report.variants, "orders": report.orders,
        "customers": report.customers, "coupons": report.coupons, "unchanged": report.unchanged,
    }))
    .await?;
    Ok(report)
}

fn count(new: &mut usize, unchanged: &mut usize, rows: u64) {
    if rows > 0 {
        *new += 1;
    } else {
        *unchanged += 1;
    }
}

fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out.trim().chars().take(5000).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table in mysqldump's shape.
    fn table(name: &str, cols: &[&str], rows: &[&[&str]]) -> String {
        let mut s = format!("CREATE TABLE `wp_{name}` (\n");
        for c in cols {
            s.push_str(&format!("  `{c}` text,\n"));
        }
        s.push_str(");\n");
        if !rows.is_empty() {
            let vals: Vec<String> = rows
                .iter()
                .map(|r| {
                    format!(
                        "({})",
                        r.iter()
                            .map(|v| format!("'{}'", v.replace('\'', "\\'")))
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                })
                .collect();
            s.push_str(&format!(
                "INSERT INTO `wp_{name}` VALUES {};\n",
                vals.join(",")
            ));
        }
        s
    }

    fn dump() -> Dump {
        let post = [
            "ID",
            "post_type",
            "post_status",
            "post_title",
            "post_name",
            "post_content",
            "post_excerpt",
            "post_parent",
            "menu_order",
            "post_date_gmt",
        ];
        let meta = ["post_id", "meta_key", "meta_value"];
        let sql = [
            table("users", &["ID", "user_login", "user_email", "display_name"], &[]),
            table("usermeta", &["user_id", "meta_key", "meta_value"], &[]),
            table("options", &["option_name", "option_value"], &[
                &["woocommerce_currency", "AUD"],
                &["woocommerce_price_num_decimals", "2"],
                &["woocommerce_flat_rate_1_settings", r#"a:2:{s:5:"title";s:4:"Flat";s:4:"cost";s:14:"10 + [qty] * 2";}"#],
                &["woocommerce_local_pickup_2_settings", r#"a:1:{s:5:"title";s:6:"Pickup";}"#],
            ]),
            table("woocommerce_tax_rates", &["tax_rate_id", "tax_rate_country", "tax_rate_state", "tax_rate", "tax_rate_name", "tax_rate_priority", "tax_rate_compound", "tax_rate_shipping", "tax_rate_order", "tax_rate_class"], &[
                &["1", "AU", "", "10.0000", "GST", "1", "0", "1", "0", ""],
                &["2", "AU", "", "5.0000", "City levy", "2", "0", "0", "0", ""],
            ]),
            table("woocommerce_tax_rate_locations", &["location_id", "location_code", "tax_rate_id", "location_type"], &[&["1", "4000", "2", "postcode"]]),
            table("woocommerce_shipping_zones", &["zone_id", "zone_name", "zone_order"], &[&["1", "Australia", "0"], &["2", "Oceania", "1"]]),
            table("woocommerce_shipping_zone_locations", &["location_id", "zone_id", "location_code", "location_type"], &[&["1", "1", "AU", "country"], &["2", "2", "OC", "continent"]]),
            table("woocommerce_shipping_zone_methods", &["zone_id", "instance_id", "method_id", "method_order", "is_enabled"], &[&["1", "1", "flat_rate", "1", "1"], &["1", "2", "local_pickup", "2", "1"]]),
            table("posts", &post, &[
                &["10", "shop_coupon", "publish", "LIMITED", "limited", "", "", "0", "0", "2026-01-01 00:00:00"],
                &["11", "product", "publish", "Tee", "tee", "<p>Soft.</p>", "", "0", "0", "2026-01-01 00:00:00"],
                &["12", "product_variation", "publish", "Tee - any", "", "", "", "11", "0", "2026-01-01 00:00:00"],
                &["13", "product_variation", "publish", "Tee - M", "", "", "", "11", "1", "2026-01-01 00:00:00"],
                &["14", "product", "publish", "Bundle", "bundle", "", "", "0", "0", "2026-01-01 00:00:00"],
                &["15", "product", "publish", "Sale later", "sale-later", "", "", "0", "0", "2026-01-01 00:00:00"],
                &["20", "shop_order", "wc-completed", "", "", "", "", "0", "0", "2026-02-01 10:00:00"],
            ]),
            table("postmeta", &meta, &[
                &["10", "discount_type", "percent"],
                &["10", "coupon_amount", "10"],
                &["10", "usage_limit", "5"],
                &["10", "minimum_amount", "50"],
                &["11", "_product_attributes", r#"a:1:{s:4:"size";a:4:{s:4:"name";s:4:"Size";s:5:"value";s:5:"S | M";s:12:"is_variation";i:1;s:11:"is_taxonomy";i:0;}}"#],
                &["12", "attribute_size", ""],
                &["12", "_regular_price", "20"],
                &["13", "attribute_size", "M"],
                &["13", "_regular_price", "22.50"],
                &["13", "_manage_stock", "yes"],
                &["13", "_stock", "4"],
                &["15", "_regular_price", "30"],
                &["15", "_sale_price", "25"],
                &["15", "_sale_price_dates_from", "1798761600"],
                &["20", "_order_currency", "AUD"],
                &["20", "_order_total", "99.00"],
                &["20", "_order_tax", "2.25"],
                &["20", "_order_shipping", "0"],
                &["20", "_billing_email", "Kiri@Example.test"],
            ]),
            table("terms", &["term_id", "name", "slug"], &[&["1", "variable", "variable"], &["2", "grouped", "grouped"]]),
            table("term_taxonomy", &["term_taxonomy_id", "term_id", "taxonomy"], &[&["1", "1", "product_type"], &["2", "2", "product_type"]]),
            table("term_relationships", &["object_id", "term_taxonomy_id"], &[&["11", "1"], &["14", "2"]]),
            table("woocommerce_order_items", &["order_item_id", "order_item_name", "order_item_type", "order_id"], &[&["1", "Tee - M", "line_item", "20"]]),
            table("woocommerce_order_itemmeta", &["meta_id", "order_item_id", "meta_key", "meta_value"], &[
                &["1", "1", "_variation_id", "13"],
                &["2", "1", "_qty", "1"],
                &["3", "1", "_line_subtotal", "22.50"],
                &["4", "1", "_line_total", "22.50"],
                &["5", "1", "_line_tax", "2.25"],
            ]),
        ]
        .concat();
        cms_wp::dump::read_dump(sql.as_bytes(), TABLES).unwrap()
    }

    fn reported(w: &Woo, source: &str) -> String {
        w.items
            .iter()
            .find(|i| {
                i.source.contains(source) && i.status == crate::import::plugins::Status::Reported
            })
            .map(|i| i.detail.clone())
            .unwrap_or_else(|| panic!("{source} wasn't reported: {:#?}", w.items))
    }

    #[test]
    fn what_has_no_equivalent_is_reported_not_approximated() {
        let w = read(&dump()).unwrap();
        // A rate limited to a postcode can't be applied as it was.
        assert_eq!(
            w.tax_rates
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["GST"]
        );
        assert!(reported(&w, "City levy").contains("postcodes"));
        // A cost formula and local pickup aren't guessed at; a continent zone isn't matched.
        assert!(reported(&w, "flat_rate:1").contains("10 + [qty] * 2"));
        assert!(reported(&w, "local_pickup:2").contains("isn't a shipping method here"));
        assert!(reported(&w, "Oceania").contains("continent"));
        assert!(
            w.zones
                .iter()
                .all(|z| z.methods.is_empty() || z.name != "Australia"),
            "{:?}",
            w.zones
        );
        // A restricted coupon comes in switched off.
        assert_eq!(w.coupons.len(), 1);
        assert!(!w.coupons[0].enabled);
        assert!(reported(&w, "coupon limited").contains("usage_limit, minimum_amount"));
        // A variation for "any" value isn't a variant; the rest of the product comes.
        assert!(reported(&w, "variation 12").contains("any"));
        let tee = w.products.iter().find(|p| p.title == "Tee").unwrap();
        assert_eq!(tee.variants.len(), 1);
        assert_eq!(
            tee.variants[0].option_values,
            BTreeMap::from([("Size".to_string(), "M".to_string())])
        );
        assert_eq!(tee.variants[0].stock, Some((4, "deny".to_string())));
        assert_eq!(
            tee.variants[0].sku, "WC-13",
            "a SKU is made for one without"
        );
        assert_eq!(
            tee.options,
            [json!({ "name": "Size", "values": ["S", "M"] })]
        );
        assert!(reported(&w, "Bundle").contains("grouped"));
        // A scheduled sale keeps the regular price.
        let later = w.products.iter().find(|p| p.title == "Sale later").unwrap();
        assert_eq!(
            (later.variants[0].price, later.variants[0].sale_price),
            (Money(3000), None)
        );
        // An order that doesn't add up is imported as recorded, and said so.
        assert_eq!(w.storage, Some(Storage::Legacy));
        let o = &w.orders[0];
        assert_eq!(
            (o.total, o.status.as_str(), o.email.as_str()),
            (9900, "fulfilled", "kiri@example.test")
        );
        assert!(reported(&w, "order 20").contains("2475"));
        assert_eq!(w.customers.len(), 1, "the guest, by their email");
    }
}
