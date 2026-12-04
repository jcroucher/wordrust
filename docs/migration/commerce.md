# Commerce module and WooCommerce migration

Expands [PLAN §12.5](../PLAN.md), C3, and [research/woocommerce.md](../research/woocommerce.md). Milestone **M9** (12–20 wk). See also [site.md](site.md), [plugins.md](plugins.md) (WooCommerce is T3), [extension-api.md](../extension-api.md), [data-model.md](../data-model.md), [performance.md](../performance.md), [security/threat-model.md](../security/threat-model.md).

Tags: **[V]** verified · **[S]** secondary · **[I]** inference or detail added here. Nothing here is legal, tax or PCI advice.

---

## 1. Position

- **No conversion of WooCommerce.** It has two storage models, serialized PHP, hundreds of totals hooks, two checkouts, gateway-specific PCI scope, Action Scheduler-driven subscriptions and a large commercial extension tail [I woocommerce.md]. It is T3: **native module + data importer** ([plugins.md §5](plugins.md#5-compatibility-tiers)).
- **First-party `commerce` module**, native Rust in the core binary, versioned with core (PLAN §9). The AI **configures and extends it through contracts**; payment, auth and tax code is never generated per install (C3).
- **Money** is integer minor units with an ISO 4217 currency; no floats anywhere in the pipeline (PLAN §12.5).
- **Hosted payments only.** No raw card data ever reaches the site (PLAN §2 non-goal).
- Cart and checkout are **dynamic-page performance targets** (PLAN §7): logged-in dynamic page ≥ 1.5k req/s, p95 ≤ 20 ms on the reference box; M9 DoD "checkout meets the dynamic-page perf target".

---

## 2. Scope (M9)

In (PLAN §12.5): products, variants, inventory, carts, orders, customers, tax rules plus a provider hook, shipping, discounts, emails; Stripe Checkout / Payment Element; WooCommerce importer; golden totals.

Out of M9 [I, consistent with PLAN non-goals and C3]: subscriptions, memberships, bookings, marketplaces/multi-vendor, multi-currency pricing, B2B quotes, POS, digital-download licence servers, generated payment integrations. Some can be added later by the AI **as site modules that extend commerce through its contracts** (e.g. "trade customers pay by invoice", brief §7) — never by changing payment code.

---

## 3. Object types

Defined as TOML schemas shipped with the module (PLAN §6.1 format). Data class per PLAN §6: editorial content has a publish workflow; business records are append-audited with strict FKs and idempotency keys. Field lists are indicative [I].

| Type | Class | Key fields | Notes |
|---|---|---|---|
| **`commerce.product`** | editorial | `title`, `slug`, `body` (richtext), `kind` (`simple`·`variable`·`grouped`·`external`), `status`, `visibility` (`catalog`·`search`·`hidden`), `media[]`, `categories` (terms), `tags` (terms), `options[]` (`{name, values[], global_attribute?}`), `tax_class`, `shipping_class`, `seo` | routes `/product/{slug}` [I]; prices live on variants |
| **`commerce.variant`** | editorial (child) | `product` ref, `sku` (unique), `option_values` (`{name: value}`), `price` (minor units), `compare_at_price`, `sale` (`{price, starts_at, ends_at}`), `currency`, `weight_g`, `dimensions_mm`, `requires_shipping`, `digital`, `media` ref, `position` | every product has ≥ 1 variant; a simple product has exactly one [I] |
| **`commerce.inventory`** | business record | `variant` ref, `location` (default `main`), `on_hand`, `reserved`, `policy` (`deny`·`allow_backorder`·`notify`), `low_stock_threshold`; append-only `inventory_movements` (`delta`, `reason`, `order` ref, `idempotency_key`) | reservations taken in the order-placement transaction (interceptor), released on expiry/cancel |
| **`commerce.cart`** | business record (ephemeral) | `token`, `customer` ref?, `currency`, `lines[]` (`{variant, qty, unit_price_snapshot}`), `coupons[]`, `shipping_address`, `billing_address`, `selected_shipping`, `totals` (cached pipeline output + pipeline version), `expires_at` | anonymous carts by token cookie; merged on login [I]; retention job purges expired carts |
| **`commerce.order`** | business record | `number` (sequential, human), `status` (`pending`·`awaiting_payment`·`paid`·`fulfilled`·`partially_refunded`·`refunded`·`cancelled`·`failed`), `currency`, `customer` ref?, `email`, addresses, `lines[]` (snapshot: title, sku, options, unit price, qty, discounts, tax lines), `shipping_lines[]`, `fee_lines[]`, `tax_lines[]` (per rate), `discount_lines[]`, `totals` (`subtotal`, `discount`, `shipping`, `tax`, `total`), `prices_include_tax`, `payment` (`provider`, `reference`, `status`), `refunds[]`, `source` (`checkout`·`import:woocommerce`·`admin`), `idempotency_key`, `pipeline_version` | **immutable totals** once placed; changes are new events (refund, adjustment); PII flags on email/addresses |
| **`commerce.customer`** | business record | `user` ref? (guests allowed), `email` (unique per store), `name`, `addresses[]`, `default_billing`, `default_shipping`, `tax_exempt`, `marketing_consent` (`{granted, at, source}`), `provider_customer_ids` (`{stripe: "cus_…"}`) | PII-flagged; privacy export/erase (M10) |
| **`commerce.coupon`** | business record | `code` (case-insensitive unique), `kind` (`percent`·`fixed_cart`·`fixed_line`·`free_shipping`), `amount` (bp or minor units), `starts_at`, `ends_at`, `usage_limit`, `usage_limit_per_customer`, `usage_count`, `min_subtotal`, `max_subtotal`, `applies_to` / `excludes` (products, variants, categories), `exclude_sale_items`, `individual_use`, `allowed_emails[]` | redemption recorded per order with an idempotency key |
| **`commerce.tax_rule`** | system config (DB) | `tax_class`, `country`, `region`, `postcodes[]` (ranges/wildcards), `cities[]`, `rate_bp` (basis points, e.g. 2000 = 20%; finer precision via `rate_micro` [I]), `name`, `priority`, `compound`, `applies_to_shipping`, `position` | Woo-compatible semantics (priority + compound) so imported rates compute the same; external tax via the provider hook (§4.3) |
| **`commerce.shipping_zone`** | system config (DB) | `name`, `position`, `regions[]` (country / state / postcode patterns), `methods[]` (`{kind: flat·free·pickup·table, cost_expr?, min_subtotal?, requires_coupon?, tax_status, shipping_classes{}}`) | evaluated in `position` order, first match wins (Woo semantics [I]) |

Events (PLAN §8.1 primitives; names illustrative [I] except `commerce.order.created@1` which PLAN names): `commerce.order.created@1`, `commerce.order.paid@1`, `commerce.order.refunded@1`, `commerce.inventory.low@1`. Interceptor: `commerce.order.validate@1` (PLAN). Command: `commerce.order.refund@1` (PLAN). Emails (order confirmation, payment received, shipped, refunded, admin new-order) are minijinja templates on these events, sent through the email queue.

---

## 4. Contracts

### 4.1 Pricing pipeline — `commerce.pricing.pipeline@1`

PLAN §8.4 maps `woocommerce_before_calculate_totals` and `woocommerce_cart_calculate_fees` to **steps** in this pipeline. Contract [I: step names and record shapes]:

```
input  PricingInput  { currency, prices_include_tax, customer?{id, tax_exempt, groups[]},
                       lines[{line_id, variant_id, qty, unit_price, tax_class, shipping_class, on_sale}],
                       coupons[], addresses{billing?, shipping?}, selected_shipping?, now }
output PricingResult { lines[{line_id, unit_price, subtotal, discounts[], tax[], total}],
                       fees[], shipping[{method, cost, tax[]}], discounts[], tax[{rate_id, label, amount}],
                       totals{subtotal, discount, fees, shipping, tax, total}, notes[], pipeline_version }
```

Fixed stages, in order. Extension steps attach **before/after a named stage** with explicit ordering (PLAN §8.1 filters: pure, same schema in and out, declared read queries only, 10 ms deadline):

| # | Stage | Owner | Extension point |
|---|---|---|---|
| 1 | `catalog_price` — resolve variant price, sale windows | core | `commerce.pricing.line_price@1` filter (e.g. trade price list) [I] |
| 2 | `line_adjustments` — quantity breaks, bundles | site modules | filter steps (≈ `woocommerce_before_calculate_totals`) |
| 3 | `coupons` — validate + apply in a defined order (individual-use, percent before fixed [I: verify against Woo oracle]) | core | `commerce.coupon.validate@1` interceptor [I] |
| 4 | `fees` | site modules | filter steps (≈ `woocommerce_cart_calculate_fees`) |
| 5 | `shipping` — zone match, method costs | core | `commerce.shipping.rates@1` provider [I] |
| 6 | `tax` — rules (priority/compound) or the tax provider | core | `commerce.tax-provider@1` [I: name; PLAN "tax rules plus a provider hook"] |
| 7 | `rounding` — per-line or at-subtotal (store setting, imported from Woo) | core | none |
| 8 | `totals` — sum, invariants | core | none |

Invariants checked after every run (violations are errors, not warnings) [I]:

- all amounts are integers in minor units; no negative `total`; `total = subtotal − discount + fees + shipping + tax`;
- the tax lines sum to `totals.tax`; discounts never exceed the discounted base;
- **deterministic:** same input + same release → same output (filters must be pure, PLAN §8.1). The result records `pipeline_version` (release id + config hash) so a placed order can be explained later.

The order-placement **interceptor** re-runs the pipeline inside the transaction and rejects the order if the result differs from what the customer confirmed (`price_changed` error) [I].

### 4.2 Payment provider — `commerce.payment-provider@1`

PLAN §8.4: `woocommerce_payment_gateways` → `commerce.payment-provider@1` (partial: **hosted providers only**). First provider: **Stripe Checkout / Payment Element** (PLAN §12.5).

Contract [I: function names]:

| Operation | Semantics |
|---|---|
| `create_session(order_snapshot, return_urls) → {kind: redirect\|embedded, url?, client_secret?, provider_ref}` | creates a hosted session for the exact order total; the provider-side idempotency key is derived from the order id + attempt |
| `parse_webhook(headers, raw_body) → VerifiedEvent \| error` | signature verification with the provider secret and timestamp tolerance; returns a normalised event (`payment.succeeded`, `payment.failed`, `refund.succeeded`, `dispute.opened`, …) |
| `refund(provider_ref, amount, reason, idempotency_key) → RefundResult` | backs the `commerce.order.refund@1` command |
| `capabilities() → {refunds, partial_refunds, saved_methods, …}` | drives the admin UI |

Rules:

- The provider **never** receives or returns card numbers, CVCs or raw PANs; only hosted session ids, references and status.
- Provider credentials are envelope-encrypted secrets (PLAN §11); configuring them is **always human + step-up** (PLAN §10.7 "payment/auth config").
- The AI may build *non-card* payment options as site modules on this contract (e.g. "pay by invoice" for trade customers) after approval; it may not modify the first-party Stripe provider.

**PCI caveat (C3).** Hosted Stripe Checkout or the Payment Element keep card data off our servers, which is the basis for SAQ-A eligibility. **SAQ-A eligibility is not automatic:** under PCI DSS 4.0.1 it depends on the merchant meeting the script-integrity criteria for the pages that host or redirect to the payment form, so the merchant must confirm eligibility with their acquirer/QSA [I/S, PLAN C3]. What we provide [I]:

- a strict CSP with nonces/hashes on checkout pages, and island JS only after review (ADR-005);
- no third-party scripts on checkout routes by default; any addition is a capability diff on a change request;
- a checkout-page script inventory (hash list) the merchant can use as evidence;
- documentation in the admin's Payments settings stating the caveat.

### 4.3 Tax provider hook

Built-in rules (§3) cover Woo-style rate tables. External calculators plug in through `commerce.tax-provider@1` [I: name] as a pipeline stage-6 replacement: input = the post-shipping pricing state + addresses; output = tax lines. Calls go through `http-egress` to an allow-listed host (approval needed). On provider failure the checkout **fails closed** (no order placed with unknown tax) [I].

---

## 5. Idempotent webhooks

PLAN §12.5 / M9 DoD: "webhook replay is idempotent".

```
POST /commerce/webhooks/{provider}            (route exempt from CSRF; signature is the auth)
 1. read raw body (size-capped); provider.parse_webhook → VerifiedEvent or 400
 2. INSERT INTO webhook_events (provider, event_id, type, received_at, payload_hash, status='received')
      ON CONFLICT (provider, event_id) DO NOTHING
    → 0 rows inserted ⇒ duplicate ⇒ return 200 immediately
 3. enqueue job "commerce.webhook.process" {provider, event_id}  (same transaction as 2)
 4. return 200 (fast; provider retries on non-2xx)

job commerce.webhook.process:
 - load event; in one DB transaction:
     apply state transition on the order/refund via a monotonic state machine
       (e.g. awaiting_payment → paid; paid → paid is a no-op; refunded never → paid)
     amount + currency must equal the order's expected values, else mark "mismatch" and alert
     write audit_log + event_outbox (commerce.order.paid@1 …)
     update webhook_events.status = 'processed'
 - out-of-order events: transitions not yet valid are retried with backoff, then dead-lettered
```

[I: table and job names.] Also:

- **Reconciliation:** the return URL handler and a periodic job fetch the session status from the provider, so a lost webhook doesn't leave an order unpaid [I].
- Every outbound call to the provider carries an idempotency key (order id + operation + attempt) [I].
- Tests: replay every recorded Stripe test-mode event twice and in shuffled order; the order state and the email outbox must be identical to a single in-order delivery (M9 DoD).

---

## 6. WooCommerce importer

Native Rust in `cms-migrate`, run as part of a site migration ([site.md](site.md)) with a **DB dump** input (WXR does not carry orders' operational data or Woo tables) [I]. Uses the safe unserializer ([site.md §8](site.md#8-safe-php-unserializer)) and the ID map ([site.md §5.5](site.md#55-id-remap)).

Reads (PLAN §12.5): **HPOS and legacy storage**, products, variations and `pa_*` attributes, customers, coupons, and order history. Also tax rates and shipping zones so golden totals can be reproduced [I].

### 6.1 Storage-mode detection

| Signal | Meaning |
|---|---|
| option `woocommerce_custom_orders_table_enabled = yes` | HPOS is authoritative [I] |
| option `woocommerce_custom_orders_table_data_sync_enabled = yes` | compatibility (sync) mode: both stores populated [I; three modes V woocommerce.md] |
| `{prefix}wc_orders` absent or empty, `shop_order` posts present | legacy only |

In compatibility mode the importer reads the **authoritative** store, then compares order counts and totals against the other store and reports any drift (sync can lag) [I]. Table names are from `OrdersTableDataStore.php` [V]: `wc_orders`, `wc_order_addresses`, `wc_order_operational_data` (not `wc_operational_data`, as the developer docs say), `wc_orders_meta`. Column names below are [I] and must be checked against the 11.2.1 schema in M9.

### 6.2 Orders — HPOS

| Source | Native `commerce.order` |
|---|---|
| `wc_orders.id` | ID map; original kept as `legacy_number` / display number |
| `status` (`wc-pending`, `wc-processing`, `wc-on-hold`, `wc-completed`, `wc-cancelled`, `wc-refunded`, `wc-failed`, `wc-checkout-draft`) | `pending`, `paid`, `awaiting_payment`, `fulfilled`, `cancelled`, `refunded`, `failed`, *skip* [I mapping]; custom statuses → reported, kept as a tag |
| `type` = `shop_order` / `shop_order_refund` | order / refund attached to `parent_order_id` |
| `currency`, `total_amount`, `tax_amount` | `currency`, `totals.total`, `totals.tax` (decimal string → minor units using the currency exponent; never via float) |
| `customer_id` (0 = guest), `billing_email` | `customer` ref (via user → customer) or guest customer by email |
| `payment_method`, `payment_method_title`, `transaction_id` | `payment.provider` (label only), `payment.reference` |
| `date_created_gmt`, `date_updated_gmt` | `created_at`, `updated_at` |
| `customer_note`, `ip_address`, `user_agent` | `note`; IP/UA imported only if the retention policy allows (PII) [I] |
| `wc_order_addresses` (`address_type` billing/shipping: `first_name`, `last_name`, `company`, `address_1`, `address_2`, `city`, `state`, `postcode`, `country`, `email`, `phone`) | `billing_address`, `shipping_address` |
| `wc_order_operational_data` (`prices_include_tax`, `order_key`, `date_paid_gmt`, `date_completed_gmt`, `shipping_total_amount`, `shipping_tax_amount`, `discount_total_amount`, `discount_tax_amount`, `created_via`, `order_stock_reduced`, `coupon_usages_are_counted`) | `prices_include_tax`, `paid_at`, `fulfilled_at`, `totals.shipping`, `totals.discount`, `source`; `order_key` kept for legacy "view order" links [I] |
| `wc_orders_meta` | allow-listed keys → `ext` jsonb; others reported |

### 6.3 Orders — legacy (`shop_order` posts)

| Source | Native |
|---|---|
| `posts` `post_type = shop_order` / `shop_order_refund`, `post_status` `wc-*`, `post_date_gmt`, `post_parent` | as above |
| meta `_order_currency`, `_order_total`, `_order_tax`, `_order_shipping`, `_order_shipping_tax`, `_cart_discount`, `_cart_discount_tax`, `_prices_include_tax` | currency and totals |
| meta `_customer_user`, `_billing_*`, `_shipping_*` | customer and addresses |
| meta `_payment_method`, `_payment_method_title`, `_transaction_id`, `_paid_date` / `_date_paid`, `_completed_date` / `_date_completed`, `_order_key`, `_created_via`, `customer_note` (`post_excerpt`) | payment, dates, note |
| refunds: `_refund_amount`, `_refunded_by`, `_refund_reason` | `refunds[]` |

### 6.4 Order items (both storages)

`{prefix}woocommerce_order_items` (`order_item_id`, `order_item_name`, `order_item_type`, `order_id`) + `{prefix}woocommerce_order_itemmeta` [I]:

| `order_item_type` | Meta | Native |
|---|---|---|
| `line_item` | `_product_id`, `_variation_id`, `_qty`, `_line_subtotal`, `_line_subtotal_tax`, `_line_total`, `_line_tax`, `_line_tax_data` (serialized per-rate), `_tax_class`, attribute meta (`pa_color` = slug) | `lines[]` snapshot (title from item name, product/variant refs remapped, may be dangling if deleted) |
| `shipping` | `method_id`, `instance_id`, `cost`, `total_tax`, `taxes` | `shipping_lines[]` |
| `fee` | `_line_total`, `_line_tax`, `_tax_class` | `fee_lines[]` |
| `coupon` | `discount_amount`, `discount_amount_tax`, `coupon_data` / `coupon_info` | `discount_lines[]` + coupon redemption |
| `tax` | `rate_id`, `label`, `compound`, `tax_amount`, `shipping_tax_amount`, `rate_percent` | `tax_lines[]` |

**Historical orders are imported as recorded, never recomputed.** The importer checks that line, shipping, fee and tax amounts sum to the stored totals, and reports discrepancies without changing anything [I].

### 6.5 Products and variations

| Source [I woocommerce.md] | Native |
|---|---|
| `product` post (`post_title`, `post_name`, `post_content`, `post_excerpt`, `post_status`, `menu_order`) | `commerce.product` (body via [site.md §5](site.md#5-transforms) transforms) |
| taxonomy `product_type` (`simple`, `variable`, `grouped`, `external`) | `kind` |
| taxonomy `product_visibility` (`exclude-from-catalog`, `exclude-from-search`, `featured`, `outofstock`) | `visibility`, `featured` flag |
| `product_cat`, `product_tag` | `categories`, `tags` (terms, IDs remapped) |
| `product_shipping_class` | `shipping_class` |
| `_sku`, `_regular_price`, `_sale_price`, `_sale_price_dates_from` / `_to`, (`_price` is derived — ignored) | default variant `sku`, `price`, `sale` (simple products) |
| `_manage_stock`, `_stock`, `_stock_status`, `_backorders`, `_low_stock_amount` | `commerce.inventory` (`on_hand`, `policy`, threshold) |
| `_weight`, `_length`, `_width`, `_height` (+ store units option) | `weight_g`, `dimensions_mm` (unit-converted) |
| `_tax_status`, `_tax_class` | `tax_class` (`none` when `_tax_status = none`) |
| `_virtual`, `_downloadable`, `_downloadable_files` | `requires_shipping = false`, `digital`; files → private media (reported if remote) |
| `_thumbnail_id`, `_product_image_gallery` | `media[]` (remapped) |
| `_product_attributes` (serialized: name, value, position, is_visible, is_variation, is_taxonomy) | `options[]`; `is_taxonomy = 1` → global attribute from `pa_*` |
| `pa_*` taxonomies + `{prefix}woocommerce_attribute_taxonomies` | global attributes (name, slug, order, terms) |
| `_upsell_ids`, `_crosssell_ids`, `_children` (grouped) | related refs (remapped) |
| `_product_url`, `_button_text` (external) | `external_url`, `button_label` |
| `total_sales`, `_wc_average_rating`, `_wc_review_count` | not imported (derived) |
| `wc_product_meta_lookup` | **ignored** (denormalised copy) |
| `product_variation` child posts: `attribute_pa_<x>` = term slug, `attribute_<custom>` = value (empty = "any"), own `_sku`, prices, stock, `_variation_description`, `_thumbnail_id`, `menu_order` | `commerce.variant` rows with `option_values`; "any" attributes expanded or reported [I] |

### 6.6 Customers, coupons, tax, shipping

| Source [I] | Native |
|---|---|
| users with role `customer` (and any user with orders); usermeta `billing_*`, `shipping_*`, `paying_customer` | `commerce.customer` linked to the imported `core.user` (passwords via [site.md §7](site.md#7-users-and-passwords)) |
| `{prefix}wc_customer_lookup` | used to find guest customers (by email) [I] |
| `shop_coupon` posts: `post_title` = code; meta `discount_type` (`percent`, `fixed_cart`, `fixed_product`), `coupon_amount`, `date_expires`, `usage_limit`, `usage_limit_per_user`, `usage_count`, `_used_by`, `individual_use`, `product_ids`, `exclude_product_ids`, `product_categories`, `exclude_product_categories`, `minimum_amount`, `maximum_amount`, `customer_email`, `free_shipping`, `exclude_sale_items`, `limit_usage_to_x_items` | `commerce.coupon` (`fixed_product` → `fixed_line`; `free_shipping` flag → combined coupon [I]; `limit_usage_to_x_items` → reported if unsupported) |
| `{prefix}woocommerce_tax_rates` (`tax_rate_country`, `tax_rate_state`, `tax_rate`, `tax_rate_name`, `tax_rate_priority`, `tax_rate_compound`, `tax_rate_shipping`, `tax_rate_order`, `tax_rate_class`) + `woocommerce_tax_rate_locations` (postcodes, cities) | `commerce.tax_rule` (rate string → basis points/micro-units exactly) |
| options `woocommerce_prices_include_tax`, `woocommerce_tax_round_at_subtotal`, `woocommerce_tax_based_on`, `woocommerce_tax_classes`, `woocommerce_calc_taxes`, `woocommerce_currency`, `woocommerce_price_num_decimals` | store settings (rounding mode, tax basis, classes, currency) |
| `{prefix}woocommerce_shipping_zones`, `_zone_locations`, `_zone_methods` + options `woocommerce_<method>_<instance>_settings` (cost expressions like `10 + [qty] * 2`, `min_amount`, `requires`) | `commerce.shipping_zone` (cost expressions parsed by a restricted evaluator; unknown syntax reported [I]) |

---

## 7. Golden totals testing

PLAN §12.5: golden totals checked against a WooCommerce oracle. M9 DoD: **golden totals match on 50 carts**.

1. **Oracle:** WordPress + WooCommerce 11.2.1 in the sandbox (Playground or Docker; no egress), seeded from the importer's **source** data (the real store's catalogue, tax rates, shipping zones, coupons and settings), or from a fixture store for CI [I].
2. **Fixture carts:** 50 committed cart scenarios (`fixtures/commerce/carts/*.yaml`) [I] covering at least:
   - tax-inclusive vs tax-exclusive prices; compound and multiple-priority rates; zero-rated and exempt customers;
   - rounding at subtotal vs per line; quantities that provoke rounding (e.g. 3 × 0.333);
   - percent, fixed-cart and fixed-product coupons; individual-use; sale items excluded; min/max subtotal; usage limits;
   - free shipping thresholds; flat-rate cost expressions; shipping classes; local pickup;
   - variations with "any" attributes; out-of-stock and backorder lines;
   - currency exponent 0 (e.g. JPY) and 2 [I].
3. **Record:** drive each scenario through the Woo **Store API** (`wc/store/v1` cart: add items, apply coupon, set address, select rate [V Store API exists; I usage]) and record `subtotal`, per-line totals, discounts, each tax line by rate, shipping, fees, `total` as goldens.
4. **Replay:** run the same scenario through `commerce.pricing.pipeline@1` on the imported configuration.
5. **Compare:** **exact equality in minor units** for every recorded amount. No tolerance. A mismatch fails the gate and shows the first differing stage [I].
6. **Historical check:** for imported orders, recompute is *not* applied; instead the per-order sum check (§6.4) runs on 100% of orders [I].

These goldens become regression tests in the checks gate, so later AI changes to pricing steps can't silently change totals.

---

## 8. What won't migrate, and why

| Item | Why | What happens |
|---|---|---|
| **WooCommerce Subscriptions** (and renewals, retries, prorations) | a large state machine driven by Action Scheduler [I woocommerce.md]; recurring billing is payment code (C3); saved payment tokens belong to the gateway account | reported with counts; subscriptions remain on the legacy site via the strangler until handled by a future first-party feature [I] |
| **Other extensions** (memberships, bookings, product add-ons, bundles, dynamic pricing, multi-currency, gift cards, points) | huge commercial long tail [S]; each changes totals arithmetic mid-pipeline [I] | data exported to `ext` jsonb where safe, else reported; features rebuilt as site modules on the pricing pipeline contract, each with golden totals |
| **Payment gateways** and their settings | gateway code is PCI-scoped vendor integration; we use hosted providers only | not migrated; Stripe configured fresh (step-up). Stripe customer ids may be re-linked if the **same Stripe account** is used [I] |
| **Saved cards / payment tokens** (`woocommerce_payment_tokens`) | tokens are only valid in the gateway's vault | not migrated; customers re-enter payment details |
| **Action Scheduler queue** (`actionscheduler_*`) | pending actions are plugin-specific PHP callbacks | not migrated; reported by hook name |
| **Sessions / live carts** (`woocommerce_sessions`) | ephemeral | not migrated |
| **Analytics** (`wc_order_stats` and analytics tables) | derived data | rebuilt from imported orders [I] |
| **Theme template overrides** (`woocommerce/*.php`) | PHP templates, GPL-derived | layout via theme conversion ([themes.md](themes.md)); reported |
| **Classic/blocks checkout customisations** (Store API `ExtendSchema`, `registerPaymentMethod` JS) | frontend extensions tied to Woo's two checkouts [V woocommerce.md] | reported; rebuilt as checkout sections/steps if needed |
| **REST API keys and webhooks** (`woocommerce_api_keys`, `wc_webhooks`) | secrets and integration endpoints | not migrated; integrations re-created against our REST/MCP |
| **Downloadable product permissions** | depends on file hosting and expiry rules | reported; imported only if files are local and a decision is made [I] |
| **Reviews** | product reviews are comments; comments land in M10 | counted and reported in M9 [I] |

---

## 9. As built (M9, 2026-10-27)

What exists, where it differs from the design above, and what's still open. [V] is checked by the tests named; [I] is inference.

**Data.** As §3, with these differences:
- Products and variants are object types (`schemas/commerce/commerce.{product,variant,category}.toml`) and get the editorial workflow, revisions and routes (`/product/{slug}`). A variant's price and sale price are integers in minor units; a product's `tax_status` and `tax_class` apply to all its variants [V].
- The business records are tables (migration 0062), not object types: `commerce_settings`, `_tax_rates` (rates in parts per million, so `7.2500%` is exact), `_shipping_zones` (locations and methods as JSON), `_coupons`, `_customers`, `_inventory` plus `_inventory_movements`, `_carts`, `_orders` plus `_order_events`, `_coupon_redemptions` and `_webhook_events` [V].
- Stock has one location. Sale windows, compare-at prices, dimensions, shipping classes, coupon dates, usage limits, product lists, minimum and maximum spend and allowed emails aren't modelled yet [V].

**Pricing** (`crates/cms-commerce`, §4.1).
- A pure crate over integer minor units. Lines with the same SKU merge.
- Coupons are checked in the order entered: duplicates, a coupon after an individual-use one, and one that fits nothing in the cart are refused with a reason. An unknown code gets the same answer as an unfitting one, so the answers don't reveal which codes exist. Discounts are taken from undiscounted line prices, with leftover cents going to the dearest lines first.
- Tax is per line and per rate: one rate per priority, compound rates on top, rounded half away from zero. Shipping tax uses the class the shipped items have.
- The invariants are checked after every run.
- It matches WooCommerce 11.2.1 on 50 seeded carts, every field [V: `tests/woo_goldens.rs`].
- **Refused, not guessed:** prices entered with tax and rounding at the subtotal (no goldens cover them yet) [V].
- **Not built:** the extension stages (2 and 4) and the tax provider hook (§4.3) [V].

**Carts and checkout** (`cms_core::commerce::{cart, orders, http}`).
- The cart is named by an `HttpOnly`, `SameSite=Lax` cookie; its token is stored hashed. It's priced fresh on every view and never cached.
- Placing an order reprices inside the transaction and refuses a total the shopper didn't confirm (`price_changed`). Each shipping option on the checkout page carries its own total, which is what's confirmed. Stock is reserved in the same transaction. A repeated submit returns the same order.
- Unpaid orders lapse after two hours, after Stripe is asked. If Stripe can't be reached, the order waits up to a day.
- Coupon attempts are limited per cart and per address, or across everyone where a proxy hides addresses [V].

**Payments** (`commerce::payments`, §4.2, §5).
- Stripe Checkout only; the Payment Element isn't built.
- Webhooks follow §5. The return page and the sweep reconcile.
- Refunds go through Stripe with a key. Refunds made in the dashboard arrive through `charge.refunded` and are counted once.
- The checkout and order pages allow Stripe Checkout's origin in `form-action`, and nothing else [V].
- **Checked against a stand-in** (`e2e/stripe-standin.ts`). A run against Stripe's test mode needs the owner's keys and a reachable webhook URL [I].
- The script inventory for SAQ-A evidence (§4.2) isn't produced yet. The checkout pages load no third-party script [V: the default and ledger themes].

**Emails**: confirmation, the store's notice, shipped and refunded, each queued once by key [V].

**Importer** (`commerce::woo`, §6).
- Run from Store settings (check the dump, then import), from `POST /api/v1/commerce/import/woocommerce`, or as the **store step of a site import** (2026-10-31): when the migration's database dump holds a store, its dry run and its commit import it after the content, with counts `store_*` in the import report and what the store importer reports listed with the skipped items (`crates/cms-core/tests/migration_store.rs`) [V]. The mapping plan skips WooCommerce's post types (products, variations, orders, refunds, coupons) because this step brings them, and lists its taxonomies (`product_cat`, `product_tag`, `pa_*`, …) as not imported: product categories and tags don't come over yet [V].
- Orders come from the authoritative storage (§6.1); in legacy mode WooCommerce 11.2.1 still mirrors orders into `wc_orders`, and the counts are compared.
- **Imported as recorded:** HPOS's `tax_amount` is the items' tax, and shipping's is in `wc_order_operational_data` [V]. A completed order with a partial refund becomes `partially_refunded`.
- **Reported, not imported:** tax rates limited to postcodes or cities, zones by continent, flat-rate cost formulas, other shipping methods, "any"-value variations, grouped and external products. A scheduled sale keeps the regular price. A coupon with restrictions comes in switched off [V: `woo.rs` unit test].
- Re-running the same dump changes nothing (each row keeps its `woocommerce:<id>` origin) [V].

**Performance.** `scripts/perf/run.sh checkout` covers the cart page, the checkout page and a cart update, held to P3. The reference-box run is pending (E15-02) [I].
