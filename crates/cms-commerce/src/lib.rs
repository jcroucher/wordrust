//! Commerce (M9, `docs/migration/commerce.md`): what's pure about it.
//!
//! - [`money`]: amounts as integer minor units of one currency. No floats.
//! - [`store`]: a store's pricing configuration (products, tax rates,
//!   shipping zones, coupons), as the importer or the admin sets it.
//! - [`pricing`]: the `commerce.pricing.pipeline@1` stages over a cart:
//!   catalog price, coupons, shipping, tax, rounding, totals. Deterministic;
//!   held to WooCommerce's own totals on 50 carts (`fixtures/woo-store`).

pub mod money;
pub mod pricing;
pub mod store;
