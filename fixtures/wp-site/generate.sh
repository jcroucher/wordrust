#!/usr/bin/env bash
# Regenerates the M5 fixture site (E14-01): WordPress 7.1.3 built with WP-CLI in
# Docker, exported as site.xml (WXR), site.sql (mysqldump), uploads/,
# users.json, serialized.json and wpautop.json (PHP's own unserialize and
# wpautop results), then checked
# by assert-fixture.php. The committed files are only replaced when every
# assertion passes. Needs Docker; pulls the pinned images.
#
#   fixtures/wp-site/generate.sh           # regenerate and check
#   KEEP=1 fixtures/wp-site/generate.sh    # also leave the site up on 127.0.0.1:8089
#   REPLACE=0 KEEP=1 …/generate.sh         # build and serve it, committed files untouched
set -euo pipefail
cd "$(dirname "$0")"
SITE_URL="https://fixture.example.test"

dc() { docker compose -f compose.yml "$@"; }
wp() { dc run --rm -T cli wp "$@"; }
cleanup() {
  if [[ "${KEEP:-0}" != 1 ]]; then dc --profile cli down -v --remove-orphans >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT

dc --profile cli down -v --remove-orphans >/dev/null 2>&1 || true
rm -rf .build && mkdir -p .build && chmod 0777 .build
dc up -d --wait db wordpress

# The wordpress container copies core into the volume and writes wp-config.php on start.
for _ in $(seq 1 60); do
  dc exec -T wordpress test -f /var/www/html/wp-config.php && break
  sleep 1
done
wp core install --url="$SITE_URL" --title="Fixture Site" --admin_user=admin \
  --admin_password=replaced-by-build-site --admin_email=ada@example.test --skip-email
test "$(wp core version)" = "7.1.3"
wp eval-file /fixture/build-site.php

dc exec -T -e MYSQL_PWD=fixture db mysqldump -uroot --single-transaction --skip-dump-date \
  --no-tablespaces --default-character-set=utf8mb4 wordpress > .build/site.sql

dc run --rm -T cli php /fixture/assert-fixture.php /out

if [[ "${REPLACE:-1}" == 0 ]]; then
  echo "fixture built in .build/ (committed files untouched)"
  exit 0
fi
# uploads/ was made inside the container as www-data (33). On a Linux host
# that owner is kept, and renaming a directory you don't own fails, so hand
# .build back to the caller first (Docker Desktop maps owners and hides this).
dc run --rm -T --user 0 --entrypoint chown cli -R "$(id -u):$(id -g)" /out
rm -rf uploads
mv .build/uploads uploads
mv .build/site.xml .build/site.sql .build/users.json .build/serialized.json .build/wpautop.json .
rm -rf .build
echo "fixture written: $(du -sh . | cut -f1)"
