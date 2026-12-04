#!/usr/bin/env bash
# Regenerates the Twenty Twenty-One render-capture fixture (E16b-08, DoD
# 7.2): the M5 fixture WordPress site (fixtures/wp-site) with Twenty
# Twenty-One 2.9 active, captured by e2e/capture/capture.mjs at 375, 768
# and 1440 px. Writes twentytwentyone.capture.json (measurements and hashes
# only: no screenshots, no page text). WordPress runs only here, in Docker,
# never in production (C6). Needs Docker and the e2e Playwright install.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
site="$root/fixtures/wp-site"
TT1_URL="https://downloads.wordpress.org/theme/twentytwentyone.2.9.zip"
TT1_SHA256="51d4ac1dcaef18b0e35a1a313bce8115d3aa4ff315bb1143f95c223c38817d8b"
port="${WP_FIXTURE_PORT:-8089}"
base="http://127.0.0.1:$port"

dc() { docker compose -f "$site/compose.yml" "$@"; }
wp() { dc run --rm -T cli wp "$@"; }
cleanup() { dc --profile cli down -v --remove-orphans >/dev/null 2>&1 || true; }
trap cleanup EXIT

# The fixture site, built at its canonical address and left up; then served
# at $base (wp-config reads WP_FIXTURE_HOME when the container starts).
REPLACE=0 KEEP=1 "$site/generate.sh"
export WP_FIXTURE_HOME="$base"
dc up -d --wait wordpress

curl -fsSL -o "$site/.build/twentytwentyone.zip" "$TT1_URL"
echo "$TT1_SHA256  $site/.build/twentytwentyone.zip" | shasum -a 256 -c -
wp theme install /out/twentytwentyone.zip --activate

post="$(wp post list --post_type=post --post_status=publish --posts_per_page=1 --field=url | tr -d '\r' | head -n1)"
page="$(wp post list --post_type=page --post_status=publish --posts_per_page=1 --field=url | tr -d '\r' | head -n1)"
category="$(wp term list category --hide_empty=1 --number=1 --field=url | tr -d '\r' | head -n1)"
urls=("$base/" "$post" "$page" "$category" "$base/?s=the" "$base/no-such-page-xyz")
for u in "${urls[@]}"; do curl -fsS -o /dev/null -w "%{http_code} $u\n" "$u" || true; done

(cd "$root/e2e" && node capture/capture.mjs --no-fingerprints --out "$here/twentytwentyone.capture.json" "${urls[@]}")
echo "fixture written: $here/twentytwentyone.capture.json"
