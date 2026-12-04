#!/usr/bin/env bash
# Records a plugin's goldens in the oracle (E16c-10).
#
#   run.sh <plugin.zip> <fixture-dir> <out-dir>
#
# <fixture-dir> holds scenarios.json, and optionally setup.php (run with
# wp eval-file after activation: the content and settings the scenarios use).
# Fresh WordPress every run: the volumes are dropped before and after. The
# raw goldens land in <out-dir>; normalise them with
# `cargo run -p cms-plugconv --example goldens -- normalise <out-dir>`.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
zip="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
fixture="$(cd "$2" && pwd)"
out="$3"
cd "$here"
SITE="http://wordpress"
dc() { docker compose -f compose.yml "$@"; }
wp() { dc run --rm -T -e ORACLE_SITE="$SITE" cli wp "$@"; }
cleanup() { [[ "${KEEP:-0}" == 1 ]] || dc --profile cli down -v --remove-orphans >/dev/null 2>&1 || true; }
trap cleanup EXIT

dc --profile cli down -v --remove-orphans >/dev/null 2>&1 || true
rm -rf .build && mkdir -p .build/fixture .build/goldens && chmod -R 0777 .build
cp "$zip" .build/plugin.zip
cp -R "$fixture"/. .build/fixture/

dc up -d --wait db wordpress
for _ in $(seq 1 60); do
  dc exec -T wordpress test -f /var/www/html/wp-config.php && break
  sleep 1
done
wp core install --url="$SITE" --title="Oracle" --admin_user=admin \
  --admin_password=oracle-admin-password --admin_email=admin@oracle.invalid --skip-email >/dev/null
wp option update timezone_string UTC >/dev/null
wp rewrite structure '/%postname%/' >/dev/null
dc exec -T -u 33 wordpress mkdir -p /var/www/html/wp-content/mu-plugins
dc exec -T -u 33 wordpress sh -c 'cat > /var/www/html/wp-content/mu-plugins/oracle-recorder.php' < oracle-recorder.php
wp plugin install /work/plugin.zip --activate >/dev/null
[[ -f .build/fixture/setup.php ]] && wp eval-file /work/fixture/setup.php
wp eval-file /oracle/runner.php /work/fixture/scenarios.json /work/goldens
mkdir -p "$out"
cp .build/goldens/*.json "$out"/
