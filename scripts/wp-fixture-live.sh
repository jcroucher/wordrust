#!/usr/bin/env bash
# The tests that need the M5 fixture WordPress running (Docker): builds it,
# serves it at http://127.0.0.1:$WP_FIXTURE_PORT, then runs
#   - the parity crawler (E14-12): the fixture against the same export imported
#     with the default theme; writes target/parity-fixture.json and fails on a
#     missing URL or a broken internal link;
#   - the REST source (E14-15): the site read over the REST API with an
#     application password matches the export, and imports the same.
# Leaves nothing running and the committed fixture untouched.
set -euo pipefail
cd "$(dirname "$0")/.."
fixture=fixtures/wp-site
port="${WP_FIXTURE_PORT:-8089}"
dc() { docker compose -f "$fixture/compose.yml" "$@"; }
cleanup() { dc --profile cli down -v --remove-orphans >/dev/null 2>&1 || true; }
trap cleanup EXIT

# Built under the export's own address…
env -u WP_FIXTURE_HOME REPLACE=0 KEEP=1 "$fixture/generate.sh"
# …then served under the local one, so WordPress doesn't redirect to it.
export WP_FIXTURE_HOME="http://127.0.0.1:$port"
dc up -d --wait wordpress
for _ in $(seq 1 60); do
  curl -fsS -o /dev/null "$WP_FIXTURE_HOME/" && break
  sleep 1
done
export WP_FIXTURE_URL="$WP_FIXTURE_HOME"
export WP_REST_USER=admin
WP_REST_PASSWORD=$(dc --profile cli run --rm -T cli wp user application-password create admin wordrust-rest-test --porcelain | tr -d '\r\n')
export WP_REST_PASSWORD
cargo test -p cms-theme --locked --test parity_fixture -- --ignored --nocapture
cargo test -p cms-core --locked --test rest_fixture -- --ignored --nocapture
