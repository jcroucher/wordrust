# WooCommerce research

Researched 2026-10-13.

| Tag | Meaning |
|---|---|
| [V] | Checked against a primary source |
| [S] | From a search summary or secondary source |
| [I] | Inference |

## Version and repository

| Item | Detail |
|---|---|
| Latest release | **11.2.1**, published 2026-10-09 [V]. The 10.x line ended at 10.8.1. https://github.com/woocommerce/woocommerce/releases |
| 11.0.0 | Shipped 2026-08-04 [S]. https://developer.woocommerce.com/release-posts/ |
| Plugin metadata (`composer.json`) | `GPL-2.0-or-later`, `php >=7.4`, pins `woocommerce/action-scheduler 4.1.0` [V] |
| Repo licence on GitHub | Shows "NOASSERTION" because the monorepo mixes licences. About 10.5k stars [V] |

## Order storage: HPOS

**HPOS tables** [V], as named in `OrdersTableDataStore.php`:

| Table | Source note |
|---|---|
| `{prefix}wc_orders` | |
| `wc_order_addresses` | |
| `wc_order_operational_data` | The developer docs wrongly call this `wc_operational_data`, so trust the source. |
| `wc_orders_meta` | |

**Defaults and modes** [V]:
- HPOS has been the default for new installs since WooCommerce 8.2 (October 2023).
- There are three storage modes:
  - HPOS only.
  - Legacy posts only.
  - **Compatibility mode**, which keeps both in sync.
- Sync can run immediately, manually (`wp wc cot sync`), or in background batches.
- Extensions must declare HPOS compatibility. If any extension doesn't, HPOS is disabled.
- Source: https://developer.woocommerce.com/docs/features/high-performance-order-storage/

**Legacy storage** [V/I]:
- Orders are `shop_order` posts with postmeta. Refunds are `shop_order_refund` posts.
- Older stores and stores migrated from older versions often still use it.

## Product storage [I]

Based on general knowledge of the codebase, not re-checked line by line.

| Data | How it is stored |
|---|---|
| Products | `product` posts with postmeta (`_price`, `_sku`, `_stock`). There is no custom table. |
| Lookup table | `wc_product_meta_lookup`, a denormalised copy for queries |
| Product type, visibility, shipping class | Taxonomies |
| Global attributes | `pa_*` taxonomies |
| Custom attributes | Serialized `_product_attributes` meta |
| Variations | Child `product_variation` posts with `attribute_pa_*` meta |

Other tables:
- `wc_order_stats` and analytics tables.
- `woocommerce_sessions`, `woocommerce_api_keys`, tax-rate tables.
- Action Scheduler's `actionscheduler_*` tables.

## Extension APIs

**Payment gateways** [I]:
- Gateways extend `WC_Payment_Gateway`.
- They implement `process_payment()` and `process_refund()`.
- Form fields come from `WC_Settings_API`.
- Webhooks and IPN arrive through `woocommerce_api_*` endpoints.

**Blocks checkout** [V]:
- Gateways that support the blocks checkout also need a JS side, registered with `registerPaymentMethod`.
- The Store API (`wc/store/v1`) can be extended through `ExtendSchema`.
- Source: https://developer.woocommerce.com/docs/block-development/extensibility-in-blocks/

**Admin API** [I]: the admin REST API is `wc/v3`, and there is a separate webhooks system.

## Why converting WooCommerce is hard [I]

1. **Storage.** Two storage models (HPOS and legacy posts), plus sync and lookup tables.
2. **Serialized PHP.** It appears in options, meta and attributes.
3. **Totals logic.** Hundreds of hooks run through cart totals, tax and shipping, and extensions change the arithmetic part-way through.
4. **Two frontends.** The classic shortcode/template checkout and the React blocks checkout.
5. **Payment gateways.** Each one brings PCI scope, tokenisation, a provider SDK, webhooks to fixed URLs, and a vendor account.
6. **Action Scheduler.** It drives subscriptions, renewals and emails. Subscriptions alone is a large state machine.
7. **Theme template overrides** (`woocommerce/*.php`).
8. **A huge long tail of extensions**, many of them commercial. I couldn't find a verified count [S].
9. **Money and tax correctness.** This needs golden-test parity, not "mostly works".

## What we do about it

- **No conversion.** Build a native first-party `commerce` module.
- **Importer.** Read HPOS and legacy storage, products, variations, `pa_*` attributes, customers, coupons and order history.
- **Totals.** Golden totals tests run against a WooCommerce oracle on fixture carts.
- **Payments.** Use hosted providers only, starting with Stripe Checkout / Payment Element.
- **Hooks.** Woo hooks map to steps in `commerce.pricing.pipeline@1` where possible. See [`../extension-api.md`](../extension-api.md).
