//! The pricing pipeline, `commerce.pricing.pipeline@1`
//! (`docs/migration/commerce.md` §4.1): fixed stages over a cart, in
//! integer minor units, deterministic.
//!
//! 1. **catalog price**: each line's unit price (the sale price when there
//!    is one); lines of the same product merge.
//! 2. **coupons**: checked in the order given (a duplicate, one after an
//!    individual-use coupon, and one with nothing it applies to are refused;
//!    an individual-use coupon removes those before it), then applied: each
//!    to the lines' undiscounted prices, never past what's left of a line.
//! 3. **shipping**: the address's zone, its methods on offer (free shipping
//!    by its minimum or a free-shipping coupon), the chosen one's cost.
//! 4. **tax**: per line, the rates matching the address and the line's tax
//!    class, one per priority, compound ones on top of the rest; shipping
//!    by the rates that apply to it, in the class the items have.
//! 5. **rounding**: per line and per rate, half away from zero. (Rounding
//!    once over the cart, and prices entered with tax, are refused until
//!    goldens hold them.)
//! 6. **totals**, and the invariants.
//!
//! The semantics follow WooCommerce's documented behaviour, so an imported
//! store prices the same; `tests/woo_goldens.rs` holds the pipeline to
//! WooCommerce's own totals on 50 carts [V].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::money::{Money, div_round};
use crate::store::{Coupon, CouponKind, FreeRequires, MethodKind, Store, TaxRate};

/// The pipeline's version: part of every result, so a placed order can be
/// explained later.
pub const PIPELINE_VERSION: &str = "commerce.pricing.pipeline@1/1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Address {
    pub country: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub postcode: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CartLine {
    pub sku: String,
    pub qty: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cart {
    pub address: Address,
    pub lines: Vec<CartLine>,
    /// Codes as the customer entered them, in order.
    #[serde(default)]
    pub coupons: Vec<String>,
    /// The chosen shipping rate's id (`flat_rate:1`).
    #[serde(default)]
    pub shipping: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineResult {
    pub sku: String,
    pub qty: u32,
    pub unit_price: Money,
    pub subtotal: Money,
    pub subtotal_tax: Money,
    pub total: Money,
    pub tax: Money,
    /// Tax by rate id.
    pub taxes: BTreeMap<u64, Money>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShippingRate {
    pub id: String,
    pub title: String,
    pub cost: Money,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Totals {
    pub lines: Vec<LineResult>,
    pub coupons: Vec<String>,
    /// Why a coupon wasn't applied: code → reason.
    pub refused: BTreeMap<String, String>,
    pub shipping_rates: Vec<ShippingRate>,
    /// Whether anything in the cart is shipped: then an order needs one of
    /// `shipping_rates` chosen ([`Totals::ready`]).
    pub ships: bool,
    /// The chosen rate, checked against those on offer.
    pub shipping: Option<String>,
    pub subtotal: Money,
    pub subtotal_tax: Money,
    pub discount_total: Money,
    pub discount_tax: Money,
    pub shipping_total: Money,
    pub shipping_tax: Money,
    pub contents_total: Money,
    pub contents_tax: Money,
    pub total_tax: Money,
    pub total: Money,
    /// Tax by rate id, lines and shipping.
    pub taxes: BTreeMap<u64, Money>,
    pub pipeline_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PricingError {
    #[error("no product has the SKU {0}")]
    UnknownProduct(String),
    #[error("the shipping rate {0} isn't on offer for this cart")]
    ShippingNotOffered(String),
    #[error("choose a shipping option")]
    ShippingRequired,
    #[error("we don't ship to this address")]
    NoShipping,
    #[error("a line can't be more than {MAX_QTY} items")]
    TooMany,
    #[error("this store's settings aren't supported yet: {0}")]
    Unsupported(&'static str),
    #[error("the totals don't add up: {0}")]
    Invariant(String),
}

/// Why a coupon that doesn't exist, or doesn't fit the cart, wasn't applied.
pub const INVALID: &str = "isn't valid for this cart";

/// Units per line.
pub const MAX_QTY: u32 = 10_000;

/// Tax amounts are worked in millionths of a minor unit, rounded once.
const MICRO: i128 = 1_000_000;

/// The rates that apply to `class` at `addr`: per priority, the first that
/// matches (most specific location first, then lowest id), in priority order.
fn matching_rates<'a>(
    store: &'a Store,
    addr: &Address,
    class: &str,
    shipping: bool,
) -> Vec<&'a TaxRate> {
    let mut by_priority: BTreeMap<u32, &TaxRate> = BTreeMap::new();
    let mut candidates: Vec<&TaxRate> = store
        .tax_rates
        .iter()
        .filter(|r| r.class == class)
        .filter(|r| r.country.is_empty() || r.country.eq_ignore_ascii_case(&addr.country))
        .filter(|r| r.state.is_empty() || r.state.eq_ignore_ascii_case(&addr.state))
        .filter(|r| !shipping || r.shipping)
        .collect();
    // More specific locations first.
    candidates.sort_by_key(|r| (r.country.is_empty(), r.state.is_empty(), r.id));
    for r in candidates {
        by_priority.entry(r.priority).or_insert(r);
    }
    by_priority.into_values().collect()
}

/// Tax on `base` (exclusive) for `rates`, in micro-units per rate.
fn exclusive_taxes(base: Money, rates: &[&TaxRate]) -> Vec<(u64, i128)> {
    let base = i128::from(base.0) * MICRO;
    let mut out: Vec<(u64, i128)> = Vec::new();
    for r in rates.iter().filter(|r| !r.compound) {
        out.push((r.id, base * i128::from(r.rate_ppm) / 1_000_000));
    }
    let simple: i128 = out.iter().map(|(_, t)| t).sum();
    for r in rates.iter().filter(|r| r.compound) {
        out.push((r.id, (base + simple) * i128::from(r.rate_ppm) / 1_000_000));
    }
    out
}

/// Adds up to `want` to line `i`'s discount, never past its price; what it added.
fn take(discounts: &mut [Money], subtotals: &[Money], i: usize, want: i64) -> i64 {
    let got = want.min(subtotals[i].0 - discounts[i].0).max(0);
    discounts[i].0 += got;
    got
}

fn round_micro(m: i128) -> Money {
    Money(div_round(m, MICRO) as i64)
}

/// Runs the pipeline over `cart`.
pub fn price(store: &Store, cart: &Cart) -> Result<Totals, PricingError> {
    if store.prices_include_tax {
        return Err(PricingError::Unsupported("prices entered with tax"));
    }
    if store.round_at_subtotal {
        return Err(PricingError::Unsupported("tax rounded at the subtotal"));
    }
    // 1. Catalog price; the same product twice is one line.
    let mut lines: Vec<(String, u32)> = Vec::new();
    for l in &cart.lines {
        if l.qty == 0 {
            continue;
        }
        match lines.iter_mut().find(|(s, _)| *s == l.sku) {
            Some((_, q)) => *q = q.saturating_add(l.qty),
            None => lines.push((l.sku.clone(), l.qty)),
        }
    }
    if lines.iter().any(|(_, q)| *q > MAX_QTY) {
        return Err(PricingError::TooMany);
    }
    let mut products = Vec::new();
    for (sku, _) in &lines {
        products.push(
            store
                .products
                .get(sku)
                .ok_or_else(|| PricingError::UnknownProduct(sku.clone()))?,
        );
    }
    let subtotals: Vec<Money> = lines
        .iter()
        .zip(&products)
        .map(|((_, q), p)| Money(p.price().0 * i64::from(*q)))
        .collect();

    // 2. Coupons: which apply, then the discounts. A code that doesn't
    // exist gets the same answer as one that doesn't fit the cart
    // ([`INVALID`]), and the checks that need no lookup come first, so the
    // answers don't tell which codes exist.
    let mut applied: Vec<&Coupon> = Vec::new();
    let mut refused = BTreeMap::new();
    for code in &cart.coupons {
        let code = code.trim().to_lowercase();
        if applied.iter().any(|a| a.code == code) {
            refused.insert(code, "already applied".into());
            continue;
        }
        if applied.iter().any(|a| a.individual_use) {
            refused.insert(code, "can't be used with the coupon already applied".into());
            continue;
        }
        let Some(c) = store.coupons.get(&code) else {
            refused.insert(code, INVALID.into());
            continue;
        };
        let eligible = products
            .iter()
            .any(|p| !(c.exclude_sale_items && p.on_sale()));
        if !eligible {
            refused.insert(code, INVALID.into());
            continue;
        }
        if c.individual_use {
            for a in applied.drain(..) {
                refused.insert(a.code.clone(), "removed by an individual-use coupon".into());
            }
        }
        applied.push(c);
    }
    // Leftover cents go to the dearest lines first, a cent per unit per pass.
    let mut by_price: Vec<usize> = (0..lines.len()).collect();
    by_price.sort_by_key(|&i| std::cmp::Reverse(products[i].price()));
    let mut discounts = vec![Money::ZERO; lines.len()];
    for c in &applied {
        let eligible: Vec<usize> = by_price
            .iter()
            .copied()
            .filter(|&i| !(c.exclude_sale_items && products[i].on_sale()))
            .collect();
        let mut left = match c.kind {
            CouponKind::Percent(ppm) => {
                // Each line's share rounded down; what the rounded whole is
                // still owed is spread.
                let mut whole: i128 = 0;
                let mut given = 0;
                for &i in &eligible {
                    let exact = i128::from(subtotals[i].0) * i128::from(ppm);
                    whole += exact;
                    given += take(&mut discounts, &subtotals, i, (exact / 1_000_000) as i64);
                }
                div_round(whole, 1_000_000) as i64 - given
            }
            CouponKind::FixedProduct(amount) => {
                for &i in &eligible {
                    take(
                        &mut discounts,
                        &subtotals,
                        i,
                        amount.0 * i64::from(lines[i].1),
                    );
                }
                0
            }
            CouponKind::FixedCart(amount) => {
                // The same amount off every unit, rounded down; the rest spread.
                let units: i64 = eligible.iter().map(|&i| i64::from(lines[i].1)).sum();
                let base: i64 = eligible
                    .iter()
                    .map(|&i| subtotals[i].0 - discounts[i].0)
                    .sum();
                let amount = amount.0.min(base);
                let mut given = 0;
                if units > 0 {
                    for &i in &eligible {
                        given += take(
                            &mut discounts,
                            &subtotals,
                            i,
                            amount / units * i64::from(lines[i].1),
                        );
                    }
                }
                amount - given
            }
        };
        while left > 0 {
            let mut moved = false;
            for &i in &eligible {
                let got = take(
                    &mut discounts,
                    &subtotals,
                    i,
                    left.min(i64::from(lines[i].1)),
                );
                left -= got;
                moved |= got > 0;
            }
            if !moved {
                break;
            }
        }
    }
    let totals_ex: Vec<Money> = subtotals
        .iter()
        .zip(&discounts)
        .map(|(s, d)| *s - *d)
        .collect();

    // 4. Tax on the lines (prices exclusive of tax).
    let mut taxes: BTreeMap<u64, i128> = BTreeMap::new();
    let mut results = Vec::new();
    // The tax the discounts took off, unrounded until the end.
    let mut discounted_tax: i128 = 0;
    for (i, ((sku, qty), p)) in lines.iter().zip(&products).enumerate() {
        let rates = if p.taxable {
            matching_rates(store, &cart.address, &p.tax_class, false)
        } else {
            Vec::new()
        };
        let sub_t = exclusive_taxes(subtotals[i], &rates);
        let tot_t = exclusive_taxes(totals_ex[i], &rates);
        discounted_tax +=
            sub_t.iter().map(|(_, t)| t).sum::<i128>() - tot_t.iter().map(|(_, t)| t).sum::<i128>();
        let mut line_taxes = BTreeMap::new();
        let sub_tax: Money = sub_t.iter().map(|(_, t)| round_micro(*t)).sum();
        let mut tax = Money::ZERO;
        for (id, t) in &tot_t {
            let r = round_micro(*t);
            tax += r;
            line_taxes.insert(*id, r);
            *taxes.entry(*id).or_default() += i128::from(r.0) * MICRO;
        }
        results.push(LineResult {
            sku: sku.clone(),
            qty: *qty,
            unit_price: p.price(),
            subtotal: subtotals[i],
            subtotal_tax: sub_tax,
            total: totals_ex[i],
            tax,
            taxes: line_taxes,
        });
    }

    // 3. Shipping, for what needs it.
    let ships = products.iter().any(|p| p.needs_shipping);
    let free_coupon = applied.iter().any(|c| c.free_shipping);
    let contents_total: Money = totals_ex.iter().copied().sum();
    let subtotal: Money = subtotals.iter().copied().sum();
    let mut offered = Vec::new();
    let mut chosen_cost = Money::ZERO;
    let mut chosen_taxable = false;
    let zone = store
        .zones
        .iter()
        .find(|z| zone_matches(z, &cart.address))
        .filter(|_| ships);
    let mut chosen = None;
    if let Some(zone) = zone {
        for m in &zone.methods {
            let (available, cost) = match &m.kind {
                MethodKind::Flat { cost, .. } => (true, *cost),
                MethodKind::Free {
                    requires,
                    min_amount,
                    ignore_discounts,
                } => {
                    let amount = if *ignore_discounts {
                        subtotal
                    } else {
                        contents_total
                    };
                    let min_ok = amount >= *min_amount;
                    let ok = match requires {
                        FreeRequires::Nothing => true,
                        FreeRequires::MinAmount => min_ok,
                        FreeRequires::Coupon => free_coupon,
                        FreeRequires::Either => min_ok || free_coupon,
                        FreeRequires::Both => min_ok && free_coupon,
                    };
                    (ok, Money::ZERO)
                }
            };
            if available {
                offered.push(ShippingRate {
                    id: m.id.clone(),
                    title: m.title.clone(),
                    cost,
                });
            }
        }
        if let Some(id) = &cart.shipping {
            let m = zone
                .methods
                .iter()
                .find(|m| &m.id == id && offered.iter().any(|o| &o.id == id))
                .ok_or_else(|| PricingError::ShippingNotOffered(id.clone()))?;
            if let MethodKind::Flat { cost, taxable } = m.kind {
                chosen_cost = cost;
                chosen_taxable = taxable;
            }
            chosen = Some(m.id.clone());
        }
    } else if ships && let Some(id) = &cart.shipping {
        return Err(PricingError::ShippingNotOffered(id.clone()));
    }
    let mut shipping_tax = Money::ZERO;
    if chosen_taxable && chosen_cost.0 > 0 {
        // The items' tax class: standard when any shipped item has it, else
        // the first other class found.
        let shipped: Vec<&String> = products
            .iter()
            .filter(|p| p.needs_shipping && p.taxable)
            .map(|p| &p.tax_class)
            .collect();
        let class = if shipped.iter().any(|c| c.is_empty()) {
            String::new()
        } else {
            shipped.first().map(|c| (*c).clone()).unwrap_or_default()
        };
        if !shipped.is_empty() {
            for (id, t) in exclusive_taxes(
                chosen_cost,
                &matching_rates(store, &cart.address, &class, true),
            ) {
                let r = round_micro(t);
                shipping_tax += r;
                *taxes.entry(id).or_default() += i128::from(r.0) * MICRO;
            }
        }
    }

    // 5–6. Rounding and totals.
    let taxes: BTreeMap<u64, Money> = taxes
        .into_iter()
        .map(|(k, v)| (k, round_micro(v)))
        .filter(|(_, v)| v.0 != 0)
        .collect();
    let contents_tax: Money = results.iter().map(|l| l.tax).sum();
    let subtotal_tax: Money = results.iter().map(|l| l.subtotal_tax).sum();
    let total_tax = contents_tax + shipping_tax;
    let t = Totals {
        coupons: applied.iter().map(|c| c.code.clone()).collect(),
        refused,
        shipping_rates: offered,
        ships,
        shipping: chosen,
        subtotal,
        subtotal_tax,
        discount_total: subtotal - contents_total,
        discount_tax: round_micro(discounted_tax),
        shipping_total: chosen_cost,
        shipping_tax,
        contents_total,
        contents_tax,
        total_tax,
        total: contents_total + contents_tax + chosen_cost + shipping_tax,
        taxes,
        lines: results,
        pipeline_version: PIPELINE_VERSION.into(),
    };
    check(&t)?;
    Ok(t)
}

impl Totals {
    /// Whether an order can be placed from these totals: something shipped
    /// needs a rate chosen, and somewhere to ship to.
    pub fn ready(&self) -> Result<(), PricingError> {
        match (self.ships, &self.shipping) {
            (true, None) if self.shipping_rates.is_empty() => Err(PricingError::NoShipping),
            (true, None) => Err(PricingError::ShippingRequired),
            _ => Ok(()),
        }
    }
}

/// A zone matches when the address is in one of its regions (countries or
/// states; none means any) and, if it lists postcodes, has one of them
/// (`4000`, a prefix `40*`, or a range `4000...4099`). Location kinds the
/// store loader doesn't know are refused there, so they never reach here.
fn zone_matches(z: &crate::store::Zone, a: &Address) -> bool {
    let (codes, regions): (Vec<_>, Vec<_>) = z.locations.iter().partition(|(_, k)| k == "postcode");
    let in_region = regions.is_empty()
        || regions.iter().any(|(code, kind)| match kind.as_str() {
            "country" => code.eq_ignore_ascii_case(&a.country),
            "state" => code.eq_ignore_ascii_case(&format!("{}:{}", a.country, a.state)),
            _ => false,
        });
    let pc = normalise_postcode(&a.postcode);
    let in_postcodes =
        codes.is_empty() || codes.iter().any(|(code, _)| postcode_matches(code, &pc));
    in_region && in_postcodes
}

fn normalise_postcode(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase()
}

fn postcode_matches(pattern: &str, pc: &str) -> bool {
    if let Some((lo, hi)) = pattern.split_once("...") {
        return match (
            lo.trim().parse::<u64>(),
            hi.trim().parse::<u64>(),
            pc.parse::<u64>(),
        ) {
            (Ok(lo), Ok(hi), Ok(n)) => (lo..=hi).contains(&n),
            _ => false,
        };
    }
    let pattern = normalise_postcode(pattern);
    match pattern.strip_suffix('*') {
        Some(prefix) => pc.starts_with(prefix),
        None => pattern == pc,
    }
}

/// The invariants (§4.1): no negative amounts, and the totals add up.
fn check(t: &Totals) -> Result<(), PricingError> {
    let bad = |what: &str| Err(PricingError::Invariant(what.into()));
    if t.total.0 < 0 || t.contents_total.0 < 0 || t.discount_total.0 < 0 {
        return bad("a negative total");
    }
    if t.total != t.subtotal - t.discount_total + t.shipping_total + t.total_tax {
        return bad("total ≠ subtotal − discount + shipping + tax");
    }
    if t.lines
        .iter()
        .any(|l| l.total > l.subtotal || l.total.0 < 0)
    {
        return bad("a line discounted below zero or above its price");
    }
    let by_rate: Money = t.taxes.values().copied().sum();
    if by_rate != t.total_tax {
        return bad("the tax by rate doesn't sum to the tax total");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Method, Product, Zone};

    fn store() -> Store {
        let product = |sku: &str, cents: i64, sale: Option<i64>, ships: bool| {
            (
                sku.to_string(),
                Product {
                    sku: sku.into(),
                    name: sku.into(),
                    regular_price: Money(cents),
                    sale_price: sale.map(Money),
                    tax_class: String::new(),
                    taxable: true,
                    needs_shipping: ships,
                },
            )
        };
        let coupon = |code: &str, kind, individual_use, exclude_sale_items| {
            (
                code.to_string(),
                Coupon {
                    code: code.into(),
                    kind,
                    free_shipping: false,
                    exclude_sale_items,
                    individual_use,
                },
            )
        };
        Store {
            currency: "AUD".into(),
            decimals: 2,
            prices_include_tax: false,
            round_at_subtotal: false,
            tax_rates: vec![TaxRate {
                id: 1,
                country: "AU".into(),
                state: String::new(),
                rate_ppm: 100_000,
                name: "GST".into(),
                priority: 1,
                compound: false,
                shipping: true,
                class: String::new(),
            }],
            zones: vec![Zone {
                id: 1,
                name: "Australia".into(),
                locations: vec![("AU".into(), "country".into())],
                methods: vec![Method {
                    id: "flat_rate:1".into(),
                    title: "Flat rate".into(),
                    kind: MethodKind::Flat {
                        cost: Money(1000),
                        taxable: true,
                    },
                }],
            }],
            products: [
                product("A", 1000, None, true),
                product("S", 2000, Some(1500), true),
                product("E", 500, None, false),
            ]
            .into(),
            coupons: [
                coupon("ten", CouponKind::Percent(100_000), false, false),
                coupon("solo", CouponKind::Percent(200_000), true, false),
                coupon("nosale", CouponKind::Percent(150_000), false, true),
                coupon("big", CouponKind::FixedCart(Money(1_000_000)), false, false),
            ]
            .into(),
        }
    }

    fn cart(lines: &[(&str, u32)], coupons: &[&str], shipping: Option<&str>) -> Cart {
        Cart {
            address: Address {
                country: "AU".into(),
                state: "QLD".into(),
                postcode: "4000".into(),
            },
            lines: lines
                .iter()
                .map(|(s, q)| CartLine {
                    sku: (*s).into(),
                    qty: *q,
                })
                .collect(),
            coupons: coupons.iter().map(|c| (*c).into()).collect(),
            shipping: shipping.map(str::to_string),
        }
    }

    #[test]
    fn coupons_are_refused_with_a_reason() {
        let t = price(
            &store(),
            &cart(&[("A", 1)], &["ten", "TEN", "nope", "solo", "nosale"], None),
        )
        .unwrap();
        assert_eq!(t.coupons, ["solo"]);
        assert_eq!(t.refused["ten"], "removed by an individual-use coupon");
        assert_eq!(t.refused["nope"], INVALID);
        assert_eq!(
            t.refused["nosale"],
            "can't be used with the coupon already applied"
        );
        let t = price(&store(), &cart(&[("S", 1)], &["nosale"], None)).unwrap();
        assert_eq!(
            t.refused["nosale"], INVALID,
            "the same as a code that doesn't exist"
        );
        assert_eq!(t.discount_total, Money::ZERO);
    }

    #[test]
    fn a_discount_never_takes_a_line_below_zero() {
        let t = price(
            &store(),
            &cart(&[("A", 2), ("E", 1)], &["big"], Some("flat_rate:1")),
        )
        .unwrap();
        assert_eq!(t.contents_total, Money::ZERO);
        assert_eq!(t.discount_total, Money(2500));
        assert_eq!(t.total, Money(1100), "shipping and its tax are still owed");
    }

    #[test]
    fn a_cart_with_nothing_to_ship_has_no_shipping() {
        let t = price(&store(), &cart(&[("E", 3)], &[], Some("flat_rate:1"))).unwrap();
        assert!(t.shipping_rates.is_empty());
        assert_eq!(t.shipping, None);
        assert_eq!(t.shipping_total, Money::ZERO);
        assert_eq!(t.total, Money(1650));
    }

    #[test]
    fn bad_input_is_an_error_not_a_price() {
        assert_eq!(
            price(&store(), &cart(&[("X", 1)], &[], None)),
            Err(PricingError::UnknownProduct("X".into()))
        );
        assert_eq!(
            price(&store(), &cart(&[("A", 1)], &[], Some("free_shipping:9"))),
            Err(PricingError::ShippingNotOffered("free_shipping:9".into()))
        );
        let mut s = store();
        s.round_at_subtotal = true;
        assert!(matches!(
            price(&s, &cart(&[("A", 1)], &[], None)),
            Err(PricingError::Unsupported(_))
        ));
    }

    #[test]
    fn shipping_is_chosen_from_what_is_offered() {
        let t = price(&store(), &cart(&[("A", 1)], &[], None)).unwrap();
        assert_eq!(t.ready(), Err(PricingError::ShippingRequired));
        let t = price(&store(), &cart(&[("A", 1)], &[], Some("flat_rate:1"))).unwrap();
        assert_eq!(t.ready(), Ok(()));
        let mut c = cart(&[("A", 1)], &[], None);
        c.address.country = "NZ".into();
        assert_eq!(
            price(&store(), &c).unwrap().ready(),
            Err(PricingError::NoShipping)
        );
        c.shipping = Some("flat_rate:1".into());
        assert_eq!(
            price(&store(), &c),
            Err(PricingError::ShippingNotOffered("flat_rate:1".into()))
        );
        assert_eq!(
            price(&store(), &cart(&[("E", 1)], &[], None))
                .unwrap()
                .ready(),
            Ok(()),
            "nothing to ship"
        );
    }

    #[test]
    fn postcode_zones_also_need_their_region() {
        let mut s = store();
        s.zones[0].locations.push(("40*".into(), "postcode".into()));
        s.zones[0]
            .locations
            .push(("2000...2099".into(), "postcode".into()));
        for (country, pc, offered) in [
            ("AU", "4000", true),
            ("AU", " 2050 ", true),
            ("AU", "3000", false),
            ("NZ", "4000", false),
        ] {
            let mut c = cart(&[("A", 1)], &[], None);
            c.address.country = country.into();
            c.address.postcode = pc.into();
            assert_eq!(
                !price(&s, &c).unwrap().shipping_rates.is_empty(),
                offered,
                "{country} {pc}"
            );
        }
    }

    #[test]
    fn quantities_are_bounded() {
        assert_eq!(
            price(&store(), &cart(&[("A", u32::MAX), ("A", 5)], &[], None)),
            Err(PricingError::TooMany)
        );
        assert_eq!(
            price(&store(), &cart(&[("A", MAX_QTY)], &[], None))
                .unwrap()
                .subtotal,
            Money(10_000_000)
        );
    }

    #[test]
    fn the_same_cart_prices_the_same_every_time() {
        let c = cart(
            &[("A", 3), ("S", 2), ("A", 1)],
            &["ten"],
            Some("flat_rate:1"),
        );
        let t = price(&store(), &c).unwrap();
        assert_eq!(t.lines.len(), 2, "the same product twice is one line");
        assert_eq!(t, price(&store(), &c).unwrap());
        assert_eq!(t.pipeline_version, PIPELINE_VERSION);
    }
}
