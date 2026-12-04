//! A store's pricing configuration. Shapes follow WooCommerce's so an
//! imported store prices the same; amounts are minor units, rates are parts
//! per million (`10.0000%` = 100_000).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use serde_json::Value;

use crate::money::Money;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Store {
    pub currency: String,
    pub decimals: u32,
    pub prices_include_tax: bool,
    /// Tax rounded once over the cart, not per line.
    pub round_at_subtotal: bool,
    pub tax_rates: Vec<TaxRate>,
    /// In matching order.
    pub zones: Vec<Zone>,
    /// By SKU.
    pub products: BTreeMap<String, Product>,
    /// By lowercase code.
    pub coupons: BTreeMap<String, Coupon>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaxRate {
    pub id: u64,
    /// ISO country, or empty for any.
    pub country: String,
    /// State code, or empty for any.
    pub state: String,
    /// Parts per million.
    pub rate_ppm: i64,
    pub name: String,
    pub priority: u32,
    pub compound: bool,
    /// Applies to shipping too.
    pub shipping: bool,
    /// Tax class (`""` is standard).
    pub class: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    pub id: u64,
    pub name: String,
    /// `(code, type)`: `("AU", "country")`, `("US:CA", "state")`. None
    /// matches every address (the rest of the world).
    pub locations: Vec<(String, String)>,
    pub methods: Vec<Method>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Method {
    /// The rate's id, as WooCommerce writes it: `flat_rate:1`.
    pub id: String,
    pub title: String,
    pub kind: MethodKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MethodKind {
    Flat {
        cost: Money,
        taxable: bool,
    },
    Free {
        requires: FreeRequires,
        min_amount: Money,
        ignore_discounts: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FreeRequires {
    Nothing,
    MinAmount,
    Coupon,
    Either,
    Both,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Product {
    pub sku: String,
    pub name: String,
    pub regular_price: Money,
    pub sale_price: Option<Money>,
    pub tax_class: String,
    pub taxable: bool,
    pub needs_shipping: bool,
}

impl Product {
    pub fn price(&self) -> Money {
        self.sale_price.unwrap_or(self.regular_price)
    }

    pub fn on_sale(&self) -> bool {
        self.sale_price.is_some_and(|s| s < self.regular_price)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Coupon {
    pub code: String,
    pub kind: CouponKind,
    pub free_shipping: bool,
    pub exclude_sale_items: bool,
    pub individual_use: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "amount", rename_all = "snake_case")]
pub enum CouponKind {
    /// Parts per million of the price.
    Percent(i64),
    /// Off the cart, shared across its lines.
    FixedCart(Money),
    /// Off each unit.
    FixedProduct(Money),
}

/// Coupon settings that limit where a coupon applies. Not modelled yet: a
/// coupon with any of them set is refused rather than priced without them.
pub const RESTRICTIONS: &[&str] = &[
    "date_expires",
    "usage_limit",
    "usage_limit_per_user",
    "product_ids",
    "excluded_product_ids",
    "product_categories",
    "excluded_product_categories",
    "minimum_amount",
    "maximum_amount",
    "email_restrictions",
    "limit_usage_to_x_items",
];

/// `"10.0000"` → 100_000 ppm.
pub fn rate_ppm(s: &str) -> Option<i64> {
    Money::parse(s, 4).map(|m| m.0)
}

impl Store {
    /// A store from the JSON `fixtures/woo-store/build-store.php` writes
    /// (WooCommerce's own settings, read through its API).
    pub fn from_woo_json(v: &serde_json::Value) -> Result<Store, String> {
        let decimals = v["decimals"].as_u64().unwrap_or(2) as u32;
        let money = |x: &serde_json::Value| -> Money {
            x.as_str()
                .and_then(|s| Money::parse(s, decimals))
                .or_else(|| {
                    x.as_f64()
                        .map(|f| Money((f * 10f64.powi(decimals as i32)).round() as i64))
                })
                .unwrap_or(Money::ZERO)
        };
        let str_of = |x: &serde_json::Value| x.as_str().unwrap_or_default().to_string();
        let tax_rates = v["tax_rates"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| {
                Ok(TaxRate {
                    id: r["id"].as_u64().unwrap_or(0),
                    country: str_of(&r["country"]),
                    state: str_of(&r["state"]),
                    rate_ppm: rate_ppm(r["rate"].as_str().unwrap_or("0"))
                        .ok_or("a tax rate isn't a number")?,
                    name: str_of(&r["name"]),
                    priority: r["priority"].as_u64().unwrap_or(1) as u32,
                    compound: r["compound"].as_bool().unwrap_or(false),
                    shipping: r["shipping"].as_bool().unwrap_or(false),
                    class: str_of(&r["class"]),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut zones: Vec<(i64, Zone)> = Vec::new();
        for z in v["zones"].as_array().into_iter().flatten() {
            let mut methods = Vec::new();
            for m in z["methods"].as_array().into_iter().flatten() {
                let s = &m["settings"];
                let kind = match m["kind"].as_str() {
                    Some("flat_rate") => MethodKind::Flat {
                        cost: money(&s["cost"]),
                        taxable: s["tax_status"].as_str() != Some("none"),
                    },
                    Some("free_shipping") => MethodKind::Free {
                        requires: match s["requires"].as_str().unwrap_or("") {
                            "min_amount" => FreeRequires::MinAmount,
                            "coupon" => FreeRequires::Coupon,
                            "either" => FreeRequires::Either,
                            "both" => FreeRequires::Both,
                            _ => FreeRequires::Nothing,
                        },
                        min_amount: money(&s["min_amount"]),
                        ignore_discounts: s["ignore_discounts"].as_str() == Some("yes"),
                    },
                    other => return Err(format!("the shipping method {other:?} isn't supported")),
                };
                methods.push(Method {
                    id: str_of(&m["id"]),
                    title: str_of(&m["title"]),
                    kind,
                });
            }
            let id = z["id"].as_u64().unwrap_or(0);
            for l in z["locations"].as_array().into_iter().flatten() {
                if !matches!(l["type"].as_str(), Some("country" | "state" | "postcode")) {
                    return Err(format!(
                        "the zone location type {} isn't supported",
                        l["type"]
                    ));
                }
            }
            // The rest of the world (zone 0) goes last.
            let order = if id == 0 {
                i64::MAX
            } else {
                z["order"].as_i64().unwrap_or(0)
            };
            zones.push((
                order,
                Zone {
                    id,
                    name: str_of(&z["name"]),
                    locations: z["locations"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|l| (str_of(&l["code"]), str_of(&l["type"])))
                        .collect(),
                    methods,
                },
            ));
        }
        zones.sort_by_key(|(o, _)| *o);
        let products = v["products"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                let sale = p["sale_price"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .and_then(|s| Money::parse(s, decimals));
                (
                    str_of(&p["sku"]),
                    Product {
                        sku: str_of(&p["sku"]),
                        name: str_of(&p["name"]),
                        regular_price: money(&p["regular_price"]),
                        sale_price: sale,
                        tax_class: str_of(&p["tax_class"]),
                        taxable: p["tax_status"].as_str() != Some("none"),
                        needs_shipping: !p["virtual"].as_bool().unwrap_or(false),
                    },
                )
            })
            .collect();
        let coupons = v["coupons"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| {
                // Restrictions the pipeline doesn't enforce yet refuse the
                // store, so a limited coupon never prices as an open one.
                for key in RESTRICTIONS {
                    let set = match &c[key] {
                        Value::Null | Value::Bool(false) => false,
                        Value::String(s) => !s.is_empty() && s != "0",
                        Value::Number(n) => n.as_f64() != Some(0.0),
                        Value::Array(a) => !a.is_empty(),
                        _ => true,
                    };
                    if set {
                        return Err(format!(
                            "the coupon {} has a restriction ({key}) that isn't supported yet",
                            c["code"]
                        ));
                    }
                }
                let amount = c["amount"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| c["amount"].to_string());
                let kind = match c["type"].as_str() {
                    Some("percent") => CouponKind::Percent(rate_ppm(&amount).unwrap_or(0)),
                    Some("fixed_cart") => CouponKind::FixedCart(
                        Money::parse(&amount, decimals).unwrap_or(Money::ZERO),
                    ),
                    Some("fixed_product") => CouponKind::FixedProduct(
                        Money::parse(&amount, decimals).unwrap_or(Money::ZERO),
                    ),
                    other => return Err(format!("the coupon type {other:?} isn't supported")),
                };
                let code = str_of(&c["code"]).to_lowercase();
                Ok((
                    code.clone(),
                    Coupon {
                        code,
                        kind,
                        free_shipping: c["free_shipping"].as_bool().unwrap_or(false),
                        exclude_sale_items: c["exclude_sale_items"].as_bool().unwrap_or(false),
                        individual_use: c["individual_use"].as_bool().unwrap_or(false),
                    },
                ))
            })
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        Ok(Store {
            currency: str_of(&v["currency"]),
            decimals,
            prices_include_tax: v["prices_include_tax"].as_bool().unwrap_or(false),
            round_at_subtotal: v["round_at_subtotal"].as_bool().unwrap_or(false),
            tax_rates,
            zones: zones.into_iter().map(|(_, z)| z).collect(),
            products,
            coupons,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_the_pipeline_cant_honour_is_refused() {
        let store = |coupon: Value, location: &str| {
            Store::from_woo_json(&json!({
                "zones": [{ "id": 1, "locations": [{ "code": "EU", "type": location }], "methods": [] }],
                "coupons": [coupon],
            }))
        };
        let open = json!({ "code": "x", "type": "percent", "amount": "10" });
        assert!(store(open.clone(), "country").is_ok());
        assert!(
            store(open.clone(), "continent")
                .unwrap_err()
                .contains("continent")
        );
        for (key, v) in [
            ("usage_limit", json!(5)),
            ("product_ids", json!([3])),
            ("minimum_amount", json!("20.00")),
            ("date_expires", json!("2027-01-01")),
        ] {
            let mut c = open.clone();
            c[key] = v;
            assert!(store(c, "country").unwrap_err().contains(key), "{key}");
        }
        let mut c = open;
        c["usage_limit"] = json!(0);
        c["product_ids"] = json!([]);
        assert!(store(c, "country").is_ok(), "unset restrictions are fine");
    }
}
