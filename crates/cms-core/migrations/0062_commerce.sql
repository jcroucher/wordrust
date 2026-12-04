-- E16d-01 commerce (M9, docs/migration/commerce.md §3). Products and variants
-- are object types (schemas/commerce); what follows are the store's settings
-- and its business records. Amounts are integer minor units of the store's
-- currency; rates are parts per million.

-- One row: the store.
CREATE TABLE commerce_settings (
  id                 boolean PRIMARY KEY DEFAULT true CHECK (id),
  enabled            boolean NOT NULL DEFAULT false,
  currency           text NOT NULL DEFAULT 'USD' CHECK (currency ~ '^[A-Z]{3}$'),
  decimals           integer NOT NULL DEFAULT 2 CHECK (decimals BETWEEN 0 AND 4),
  prices_include_tax boolean NOT NULL DEFAULT false,
  round_at_subtotal  boolean NOT NULL DEFAULT false,
  -- Where order notifications go, besides the customer.
  notify_email       text,
  updated_at         timestamptz NOT NULL DEFAULT now()
);
INSERT INTO commerce_settings DEFAULT VALUES;

CREATE TABLE commerce_tax_rates (
  id         bigserial PRIMARY KEY,
  country    text NOT NULL DEFAULT '' CHECK (country ~ '^([A-Z]{2})?$'),
  state      text NOT NULL DEFAULT '',
  rate_ppm   bigint NOT NULL CHECK (rate_ppm BETWEEN 0 AND 1000000),
  name       text NOT NULL,
  priority   integer NOT NULL DEFAULT 1 CHECK (priority > 0),
  compound   boolean NOT NULL DEFAULT false,
  shipping   boolean NOT NULL DEFAULT true,
  class      text NOT NULL DEFAULT '',
  position   integer NOT NULL DEFAULT 0,
  -- `woocommerce:<tax_rate_id>` when imported.
  origin     text UNIQUE
);

CREATE TABLE commerce_shipping_zones (
  id        bigserial PRIMARY KEY,
  name      text NOT NULL,
  -- Evaluated in order; the first that matches wins. A zone with no
  -- locations matches everywhere, so it belongs last.
  position  integer NOT NULL DEFAULT 0,
  -- [[code, kind]]: ["AU", "country"], ["US:CA", "state"], ["40*", "postcode"].
  locations jsonb NOT NULL DEFAULT '[]',
  -- [{id, title, kind: "flat"|"free", ...}] (cms_commerce::store::Method).
  methods   jsonb NOT NULL DEFAULT '[]',
  origin    text UNIQUE
);

CREATE TABLE commerce_coupons (
  code               text PRIMARY KEY CHECK (code = lower(code) AND code ~ '^\S{1,64}$'),
  -- {kind: "percent", amount: ppm} | {kind: "fixed_cart"|"fixed_product", amount: minor units}
  discount           jsonb NOT NULL,
  free_shipping      boolean NOT NULL DEFAULT false,
  exclude_sale_items boolean NOT NULL DEFAULT false,
  individual_use     boolean NOT NULL DEFAULT false,
  enabled            boolean NOT NULL DEFAULT true,
  usage_count        integer NOT NULL DEFAULT 0 CHECK (usage_count >= 0),
  origin             text UNIQUE,
  created_at         timestamptz NOT NULL DEFAULT now()
);

-- Personal data.
CREATE TABLE commerce_customers (
  id         uuid PRIMARY KEY,
  email      text NOT NULL UNIQUE CHECK (email = lower(email)),
  name       text NOT NULL DEFAULT '',
  user_id    uuid REFERENCES users (id) ON DELETE SET NULL,
  -- {billing, shipping}
  addresses  jsonb NOT NULL DEFAULT '{}',
  origin     text UNIQUE,
  created_at timestamptz NOT NULL DEFAULT now()
);

-- Stock per variant (obj_commerce_variant.id; the object tables are made
-- from the schemas after these migrations, hence no foreign key). With
-- `deny`, what's reserved can never exceed what's on hand, so two checkouts
-- can't both take the last one.
CREATE TABLE commerce_inventory (
  variant_id uuid PRIMARY KEY,
  on_hand    integer NOT NULL DEFAULT 0,
  reserved   integer NOT NULL DEFAULT 0 CHECK (reserved >= 0),
  policy     text NOT NULL DEFAULT 'deny' CHECK (policy IN ('deny', 'allow_backorder')),
  low_stock  integer CHECK (low_stock >= 0),
  updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (policy <> 'deny' OR (on_hand >= 0 AND reserved <= on_hand))
);

-- Append-only: every change to stock, and why.
CREATE TABLE commerce_inventory_movements (
  id              uuid PRIMARY KEY,
  variant_id      uuid NOT NULL,
  on_hand_delta   integer NOT NULL DEFAULT 0,
  reserved_delta  integer NOT NULL DEFAULT 0,
  reason          text NOT NULL,
  order_id        uuid,
  idempotency_key text UNIQUE,
  actor           uuid,
  created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX commerce_inventory_movements_variant_idx ON commerce_inventory_movements (variant_id, created_at);

-- Shoppers' carts, by a cookie token (stored hashed). Short-lived: expired
-- ones are purged.
CREATE TABLE commerce_carts (
  id          uuid PRIMARY KEY,
  token_hash  bytea NOT NULL UNIQUE,
  customer_id uuid REFERENCES commerce_customers (id) ON DELETE SET NULL,
  -- [{variant, qty}]
  lines       jsonb NOT NULL DEFAULT '[]',
  coupons     jsonb NOT NULL DEFAULT '[]',
  email       text,
  -- {country, state, postcode, ...}
  address     jsonb,
  shipping    text,
  updated_at  timestamptz NOT NULL DEFAULT now(),
  expires_at  timestamptz NOT NULL
);
CREATE INDEX commerce_carts_expires_idx ON commerce_carts (expires_at);

CREATE SEQUENCE commerce_order_number START 1001;

-- Personal data. An order's amounts never change once placed: payments,
-- refunds and fulfilment are events (commerce_order_events) and status.
CREATE TABLE commerce_orders (
  id               uuid PRIMARY KEY,
  number           bigint NOT NULL UNIQUE DEFAULT nextval('commerce_order_number'),
  status           text NOT NULL CHECK (status IN ('pending', 'awaiting_payment', 'paid', 'fulfilled',
                     'partially_refunded', 'refunded', 'cancelled', 'failed')),
  currency         text NOT NULL,
  customer_id      uuid REFERENCES commerce_customers (id) ON DELETE SET NULL,
  email            text NOT NULL,
  billing_address  jsonb,
  shipping_address jsonb,
  -- Snapshots: [{variant, product, sku, title, qty, unit_price, subtotal, subtotal_tax, total, tax, taxes}]
  lines            jsonb NOT NULL,
  -- [{method, title, cost, tax}]
  shipping_lines   jsonb NOT NULL DEFAULT '[]',
  -- [{rate_id, label, amount}]
  tax_lines        jsonb NOT NULL DEFAULT '[]',
  -- [{code, amount}]
  discount_lines   jsonb NOT NULL DEFAULT '[]',
  subtotal         bigint NOT NULL CHECK (subtotal >= 0),
  discount_total   bigint NOT NULL CHECK (discount_total >= 0),
  shipping_total   bigint NOT NULL CHECK (shipping_total >= 0),
  tax_total        bigint NOT NULL CHECK (tax_total >= 0),
  total            bigint NOT NULL CHECK (total >= 0),
  refunded_total   bigint NOT NULL DEFAULT 0 CHECK (refunded_total BETWEEN 0 AND total),
  prices_include_tax boolean NOT NULL DEFAULT false,
  payment_provider text,
  -- The provider's session, and the payment it made (refunds need it).
  payment_ref      text,
  payment_intent   text,
  -- checkout | import:woocommerce | admin
  source           text NOT NULL DEFAULT 'checkout',
  pipeline_version text,
  -- Hash of the secret in the customer's order link.
  access_hash      bytea,
  idempotency_key  text UNIQUE,
  -- `woocommerce:<order id>` when imported.
  origin           text UNIQUE,
  note             text,
  created_at       timestamptz NOT NULL DEFAULT now(),
  updated_at       timestamptz NOT NULL DEFAULT now(),
  paid_at          timestamptz,
  stock_released   boolean NOT NULL DEFAULT false,
  CHECK (total = subtotal - discount_total + shipping_total + tax_total OR source <> 'checkout')
);
CREATE INDEX commerce_orders_created_idx ON commerce_orders (created_at DESC, id DESC);
CREATE INDEX commerce_orders_status_idx ON commerce_orders (status, created_at DESC);
CREATE INDEX commerce_orders_customer_idx ON commerce_orders (customer_id);
CREATE UNIQUE INDEX commerce_orders_payment_ref_idx ON commerce_orders (payment_provider, payment_ref);
CREATE INDEX commerce_orders_payment_intent_idx ON commerce_orders (payment_intent);

-- Append-only: what happened to an order.
CREATE TABLE commerce_order_events (
  id         uuid PRIMARY KEY,
  order_id   uuid NOT NULL REFERENCES commerce_orders (id) ON DELETE CASCADE,
  kind       text NOT NULL,
  data       jsonb NOT NULL DEFAULT '{}',
  actor      uuid,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX commerce_order_events_order_idx ON commerce_order_events (order_id, created_at);

CREATE TABLE commerce_coupon_redemptions (
  order_id uuid NOT NULL REFERENCES commerce_orders (id) ON DELETE CASCADE,
  code     text NOT NULL,
  amount   bigint NOT NULL,
  PRIMARY KEY (order_id, code)
);

-- Payment provider webhooks, deduplicated by the provider's event id
-- (docs/migration/commerce.md §5).
CREATE TABLE commerce_webhook_events (
  provider     text NOT NULL,
  event_id     text NOT NULL,
  type         text NOT NULL,
  payload      jsonb NOT NULL,
  payload_hash bytea NOT NULL,
  status       text NOT NULL DEFAULT 'received' CHECK (status IN ('received', 'processed', 'ignored', 'mismatch', 'failed')),
  error        text,
  received_at  timestamptz NOT NULL DEFAULT now(),
  processed_at timestamptz,
  PRIMARY KEY (provider, event_id)
);

-- Product pages show prices and whether there's stock: they follow these.
CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON commerce_inventory
  FOR EACH ROW EXECUTE FUNCTION cms_cache_shared('commerce');
CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON commerce_settings
  FOR EACH ROW EXECUTE FUNCTION cms_cache_shared('commerce');
