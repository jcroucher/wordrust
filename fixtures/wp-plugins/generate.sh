#!/usr/bin/env bash
# Regenerates the M8 plugin fixture site (E16c-01): WordPress 7.1.3 with ACF,
# CPT UI, Yoast SEO, Rank Math, Redirection, Contact Form 7 and Flamingo at
# the pinned versions in plugins.txt (checksums verified), filled by
# build-site.php through each plugin's own API, checked by
# assert-fixture.php, then exported as site.xml (WXR) and site.sql
# (mysqldump). The committed files are replaced only when every check passes.
# Needs Docker; pulls the pinned images and downloads the plugins.
set -euo pipefail
cd "$(dirname "$0")"
SITE_URL="https://fixture.example.test"
dc() { docker compose -f compose.yml "$@"; }
wp() { dc run --rm -T cli wp "$@"; }
cleanup() { [[ "${KEEP:-0}" == 1 ]] || dc --profile cli down -v --remove-orphans >/dev/null 2>&1 || true; }
trap cleanup EXIT

dc --profile cli down -v --remove-orphans >/dev/null 2>&1 || true
rm -rf .build && mkdir -p .build && chmod 0777 .build
while read -r slug version sha; do
  [[ -z "$slug" || "$slug" == \#* ]] && continue
  curl -fsSL -o ".build/$slug.zip" "https://downloads.wordpress.org/plugin/$slug.$version.zip"
  echo "$sha  .build/$slug.zip" | shasum -a 256 -c - >/dev/null
done < plugins.txt

dc up -d --wait db wordpress
for _ in $(seq 1 60); do
  dc exec -T wordpress test -f /var/www/html/wp-config.php && break
  sleep 1
done
wp core install --url="$SITE_URL" --title="Plugin Fixture" --admin_user=admin \
  --admin_password=fixture-admin-password --admin_email=admin@example.test --skip-email
wp rewrite structure '/%postname%/'
for zip in .build/*.zip; do wp plugin install "/out/$(basename "$zip")" --activate; done
wp redirection database install
wp eval-file /fixture/build-site.php
wp eval-file /fixture/assert-fixture.php

wp export --dir=/out --filename_format=site.xml --skip_comments >/dev/null
dc exec -T -e MYSQL_PWD=fixture db mysqldump -uroot --single-transaction --skip-dump-date \
  --no-tablespaces --default-character-set=utf8mb4 wordpress > .build/site.sql
# Secrets plugins generate in this throwaway install (plugins recreate them on
# every request, so this happens in the dump) are never committed.
sed -E -i.bak "s/('[a-z_]*(secret|token)[a-z_]*',)'[0-9a-f]{32,}'/\1'fixture-not-a-secret'/g" .build/site.sql
rm -f .build/site.sql.bak
mv .build/site.xml .build/site.sql .
rm -rf .build
echo "fixture written: $(du -sh site.xml site.sql | tr '\n' ' ')"
