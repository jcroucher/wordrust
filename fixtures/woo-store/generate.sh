#!/usr/bin/env bash
# Regenerates the M9 store fixture (E16d): WordPress 7.1.3 with WooCommerce
# (plugins.txt, checksummed), the store built through WooCommerce's APIs
# (build-store.php), and 50 golden carts priced by WooCommerce itself
# (carts.php). Writes store.json and carts.json. Needs Docker; pulls the
# pinned images and downloads WooCommerce.
set -euo pipefail
cd "$(dirname "$0")"
SITE_URL="https://store.example.test"
dc() { docker compose -f compose.yml "$@"; }
wp() { dc run --rm -T cli wp "$@"; }
cleanup() { [[ "${KEEP:-0}" == 1 ]] || dc --profile cli down -v --remove-orphans >/dev/null 2>&1 || true; }
trap cleanup EXIT

dc --profile cli down -v --remove-orphans >/dev/null 2>&1 || true
mkdir -p .build && chmod 0777 .build
while read -r slug version sha <&3; do
  [[ -z "$slug" || "$slug" == \#* ]] && continue
  [[ -f ".build/$slug.zip" ]] || curl -fsSL -o ".build/$slug.zip" "https://downloads.wordpress.org/plugin/$slug.$version.zip"
  echo "$sha  .build/$slug.zip" | shasum -a 256 -c - >/dev/null
done 3< plugins.txt

dc up -d --wait db wordpress
for _ in $(seq 1 60); do
  dc exec -T wordpress test -f /var/www/html/wp-config.php && break
  sleep 1
done
wp core install --url="$SITE_URL" --title="Fixture Store" --admin_user=admin \
  --admin_password=fixture-admin-password --admin_email=admin@example.test --skip-email >/dev/null
wp rewrite structure '/%postname%/' >/dev/null
wp plugin install /out/woocommerce.zip --activate >/dev/null
wp eval-file /fixture/build-store.php
wp eval-file /fixture/carts.php

# The importer fixtures (E16d-05): the same orders in each order storage,
# from the same store. Tables of sessions, queues and logs are left out, and
# the secrets plugins mint in this throwaway install are blanked.
dump() {
  dc exec -T -e MYSQL_PWD=fixture db mysqldump -uroot --single-transaction --skip-dump-date \
    --no-tablespaces --default-character-set=utf8mb4 \
    --ignore-table=wordpress.wp_actionscheduler_actions --ignore-table=wordpress.wp_actionscheduler_claims \
    --ignore-table=wordpress.wp_actionscheduler_groups --ignore-table=wordpress.wp_actionscheduler_logs \
    --ignore-table=wordpress.wp_woocommerce_sessions --ignore-table=wordpress.wp_woocommerce_log \
    --ignore-table=wordpress.wp_wc_rate_limits --ignore-table=wordpress.wp_wc_admin_notes \
    --ignore-table=wordpress.wp_wc_admin_note_actions wordpress
}
wp transient delete --all >/dev/null
dump > .build/base.sql
for mode in hpos legacy; do
  dc exec -T -e MYSQL_PWD=fixture db mysql -uroot wordpress < .build/base.sql
  if [[ "$mode" == hpos ]]; then on=yes; else on=no; fi
  wp option update woocommerce_custom_orders_table_enabled "$on" >/dev/null
  wp option update woocommerce_custom_orders_table_data_sync_enabled no >/dev/null
  dc run --rm -T -e ORDER_MODE="$mode" cli wp eval-file /fixture/orders.php
  wp transient delete --all >/dev/null
  dump | sed -E "s/('[a-z_]*(secret|token|_key)[a-z_]*',)'[0-9a-zA-Z_]{32,}'/\1'fixture-not-a-secret'/g" > ".build/store-$mode.sql"
done
cp .build/store.json .build/carts.json .build/orders-hpos.json .build/orders-legacy.json .build/store-hpos.sql .build/store-legacy.sql .
echo "fixture written: $(du -sh store.json carts.json store-*.sql orders-*.json | tr '\n' ' ')"
