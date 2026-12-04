#!/usr/bin/env bash
# The perf harness (E15-01, docs/performance.md §7–8): seeds the data set,
# starts `cms serve`, runs the PLAN §7 scenarios with oha, samples the
# server's RSS, and writes report.{json,md} with target checks and, given a
# baseline, a regression comparison.
#
#   scripts/perf/run.sh [all|p1|p2|p3|p4|checkout|gate|seed]   (default: all)
#
# Environment (defaults in brackets):
#   PERF_DB [wordrust_perf]      database (created if missing; PERF_RESEED=1 recreates it)
#   PERF_DATABASE_URL            full URL instead [postgres:///$PERF_DB?host=/tmp]
#   PERF_OUT [target/perf]       results directory (raw/, report.json, report.md)
#   PERF_WORKERS [2]             server Tokio worker threads (the reference box has 2 vCPU)
#   PERF_DURATION [60s] PERF_WARMUP [30s] PERF_RUNS [3]   per §8 "Procedure"
#   PERF_BASELINE                a previous report.json: fail on a > PERF_REGRESSION_PCT [15] % p95 regression
#   PERF_ENFORCE_TARGETS [0]     1: also fail when a §7 target is missed (the reference box only)
#   CMS_BIN [target/release/cms] skip the build and use this binary
#   PERF_PORT [8790]
#   PERF_MAX_LOAD                refuse to measure (exit 3) when the 1-minute load
#                                average is above this: a busy host gives noise
#   PERF_SERVER_CPUS, PERF_LOAD_CPUS   Linux: pin the server and oha to these CPUs
#                                (taskset -c), e.g. 0,1 and 2,3, so the load
#                                generator doesn't steal the server's 2 vCPU
#
# Needs: Postgres reachable at the URL (local socket by default), oha 1.16
# (`cargo install --locked --version 1.16.0 oha`), python3, curl.
# P5 (module invocation) has no benchmark in cms-host yet; it isn't run here.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
HERE="$ROOT/scripts/perf"
export PATH="$HOME/.cargo/bin:$PATH"

WHAT="${1:-all}"
DB="${PERF_DB:-wordrust_perf}"
DATABASE_URL="${PERF_DATABASE_URL:-postgres:///$DB?host=/tmp}"
OUT="${PERF_OUT:-$ROOT/target/perf}"
PORT="${PERF_PORT:-8790}"
BASE="http://127.0.0.1:$PORT"
WORKERS="${PERF_WORKERS:-2}"
DURATION="${PERF_DURATION:-60s}"
WARMUP="${PERF_WARMUP:-30s}"
RUNS="${PERF_RUNS:-3}"
CMS="${CMS_BIN:-$ROOT/target/release/cms}"

mkdir -p "$OUT/raw"
RAW="$OUT/raw"

log() { echo "[perf] $*" >&2; }

SERVER_PIN=() LOAD_PIN=()
if command -v taskset >/dev/null; then
  [ -n "${PERF_SERVER_CPUS:-}" ] && SERVER_PIN=(taskset -c "$PERF_SERVER_CPUS")
  [ -n "${PERF_LOAD_CPUS:-}" ] && LOAD_PIN=(taskset -c "$PERF_LOAD_CPUS")
fi

build() {
  if [ -z "${CMS_BIN:-}" ]; then
    log "building cms (release)"
    cargo build --release --locked -p cms --manifest-path "$ROOT/Cargo.toml"
  fi
  command -v oha >/dev/null || { echo "oha not found: cargo install --locked --version 1.16.0 oha" >&2; exit 2; }
}

# The perf theme: the default theme plus an article template with header,
# entry, body, a latest-posts list and a per-user section (2 declared queries).
theme() {
  rm -rf "$OUT/themes"
  mkdir -p "$OUT/themes"
  cp -R "$ROOT/themes/default" "$OUT/themes/perf"
  cp -R "$HERE/theme/." "$OUT/themes/perf/"
}

cms_env() {
  export CMS_DATABASE_URL="$DATABASE_URL"
  export CMS_DATA_DIR="$OUT/data"
  export CMS_BIND="127.0.0.1:$PORT"
  export CMS_BASE_URL="$BASE"
  export CMS_THEMES_DIR="$OUT/themes"
  export CMS_THEME="perf"
  export CMS_SCHEMAS_DIR="$ROOT/schemas"
  export CMS_SITE_TEMPLATE_DIR="$ROOT/templates/site"
  export CMS_ADMIN_DIR="$OUT/no-admin"
  export CMS_UPDATE_CHECK=off
  # P4's MCP half sends far more than a client would from one token.
  export CMS_MCP_TOKEN_RATE=0 CMS_MCP_CLIENT_RATE=0
  export RUST_LOG="${RUST_LOG:-warn}"
}

seed() {
  if [ -z "${PERF_DATABASE_URL:-}" ]; then
    # Local socket: create (or with PERF_RESEED=1 recreate) the database.
    # The data root belongs to the database it was initialised with.
    if [ "${PERF_RESEED:-0}" = "1" ] || [ ! -d "$OUT/data" ]; then
      dropdb --if-exists -h /tmp "$DB"
      rm -rf "$OUT/data" "$OUT/urls.txt" "$OUT/sessions.txt"
    fi
    if ! psql "$DATABASE_URL" -tAc "SELECT 1" >/dev/null 2>&1; then
      log "creating database $DB"
      createdb -h /tmp "$DB"
      rm -rf "$OUT/data" "$OUT/urls.txt" "$OUT/sessions.txt"
    fi
  fi
  cms_env
  "$CMS" init >/dev/null
  if [ ! -s "$OUT/urls.txt" ]; then
    log "seeding (10k articles, 1k pages, 1k users)"
    "$CMS" perf seed --urls-out "$OUT/urls.txt" --sessions-out "$OUT/sessions.txt"
  fi
  if [ ! -s "$OUT/carts.txt" ]; then
    log "seeding the store (20 products, 100 carts)"
    "$CMS" perf seed --carts-out "$OUT/carts.txt" --cart-update-out "$OUT/cart-update.txt"
  fi
}

SERVER=""
start() { # mode: cached | uncached
  stop
  cms_env
  if [ "$1" = "uncached" ]; then
    export CMS_PAGE_CACHE=off CMS_FRAGMENT_CACHE=off
  else
    unset CMS_PAGE_CACHE CMS_FRAGMENT_CACHE
  fi
  TOKIO_WORKER_THREADS="$WORKERS" ${SERVER_PIN[@]+"${SERVER_PIN[@]}"} "$CMS" serve --role web > "$RAW/server-$1.log" 2>&1 &
  SERVER=$!
  for _ in $(seq 1 200); do curl -sf "$BASE/healthz" >/dev/null && break; sleep 0.1; done
  curl -sf "$BASE/healthz" >/dev/null || { cat "$RAW/server-$1.log"; exit 1; }
  ps -o rss= -p "$SERVER" | tr -d ' ' > "$RAW/rss-idle-$1.kib"
}
stop() {
  if [ -n "$SERVER" ]; then kill "$SERVER" 2>/dev/null || true; wait "$SERVER" 2>/dev/null || true; SERVER=""; fi
}
trap stop EXIT

sample_rss() { # outfile: max RSS (KiB) of the server while $outfile.on exists
  local max=0 v
  while [ -f "$1.on" ]; do
    v=$(ps -o rss= -p "$SERVER" 2>/dev/null | tr -d ' ' || echo 0)
    [ -n "$v" ] && [ "$v" -gt "$max" ] && max=$v
    sleep 0.25
  done
  echo "$max" > "$1"
}

scenario() { # name concurrency oha-args...
  local name=$1 conc=$2; shift 2
  log "$name: warm-up $WARMUP, then $RUNS × $DURATION at c=$conc"
  ${LOAD_PIN[@]+"${LOAD_PIN[@]}"} oha -z "$WARMUP" -c "$conc" --no-tui --output-format quiet "$@" >/dev/null 2>&1 || true
  for run in $(seq 1 "$RUNS"); do
    touch "$RAW/$name-$run.rss.on"
    sample_rss "$RAW/$name-$run.rss" &
    local sampler=$!
    ${LOAD_PIN[@]+"${LOAD_PIN[@]}"} oha -z "$DURATION" -c "$conc" --no-tui --output-format json "$@" > "$RAW/$name-$run.json"
    rm -f "$RAW/$name-$run.rss.on"; wait "$sampler"
    python3 -I "$HERE/report.py" --line "$RAW/$name-$run.json"
  done
}

machine() {
  {
    uname -srm
    (sysctl -n machdep.cpu.brand_string hw.ncpu hw.memsize 2>/dev/null || (nproc; grep MemTotal /proc/meminfo)) | tr '\n' ' '
    echo
    psql "$DATABASE_URL" -tAc "SHOW server_version"
    git -C "$ROOT" rev-parse HEAD
  } > "$RAW/machine.txt"
  uptime > "$RAW/load-before.txt"
  if [ -n "${PERF_MAX_LOAD:-}" ]; then
    local load
    load=$(uptime | sed -E 's/.*load averages?: ([0-9.]+).*/\1/')
    if python3 -c "import sys; sys.exit(0 if float('$load') > float('$PERF_MAX_LOAD') else 1)"; then
      echo "load average $load > PERF_MAX_LOAD $PERF_MAX_LOAD: not measuring on a busy host" >&2
      exit 3
    fi
  fi
}

run_all() {
  local only="$1" session
  session=$(head -n 1 "$OUT/sessions.txt")
  machine
  start cached
  # P1: random article URLs, warm full-page cache. The hot set is the first
  # PERF_HOT_PAGES [1000] articles (S6's P1 set; 10k pages don't fit in the
  # default 32 MB page cache), each fetched once before the warm-up.
  if [[ "$only" =~ ^(all|p1)$ ]]; then
    head -n "${PERF_HOT_PAGES:-1000}" "$OUT/urls.txt" > "$OUT/urls-hot.txt"
    xargs -P 8 -n 1 curl -s -o /dev/null < "$OUT/urls-hot.txt"
    scenario cached_anonymous 64 --urls-from-file "$OUT/urls-hot.txt"
  fi
  # P3: signed in (page cache bypassed), a per-user section, fragments warm.
  [[ "$only" =~ ^(all|p3)$ ]] && scenario logged_in_dynamic 64 -H "Cookie: $session" --urls-from-file "$OUT/urls.txt"
  # P4: the REST typed query, 20 rows.
  [[ "$only" =~ ^(all|p4)$ ]] && scenario rest_query_20 32 "$BASE/api/v1/content/core.article?per_page=20"
  # P4, MCP half: the same 20 rows as a stateless (2026-07-28) tools/call
  # with an editor's read-only token. The body is mcp_query_20.json, which
  # cms-core's tests/mcp_smoke.rs also sends, so it stays a valid call.
  if [[ "$only" =~ ^(all|p4)$ ]]; then
    local token
    token=$("$CMS" token create --email perf-1@example.com --scope content:read --name perf --days 1 | grep -oE 'wrpat_[0-9a-f]{64}')
    local headers=(-H "Authorization: Bearer $token" -H "Accept: application/json, text/event-stream"
      -H "Content-Type: application/json" -H "MCP-Protocol-Version: 2026-07-28"
      -H "Mcp-Method: tools/call" -H "Mcp-Name: core_article_list")
    # One checked call first: timing refused or failing calls would mean nothing.
    curl -sf "${headers[@]}" --data-binary "@$HERE/mcp_query_20.json" "$BASE/mcp" | grep -q '"items"' \
      || { echo "the MCP P4 call doesn't return items" >&2; exit 1; }
    scenario mcp_query_20 32 -m POST "${headers[@]}" -D "$HERE/mcp_query_20.json" "$BASE/mcp"
  fi
  # Checkout (M9 DoD 9.5, the P3 target): one shopper's cart, priced fresh
  # on every request (never cached). The cart page and the checkout page
  # render it through the theme; the update writes the cart and reprices.
  # Placing an order isn't here: it uses up its cart, so it can't repeat.
  if [[ "$only" =~ ^(all|checkout)$ ]]; then
    local cart
    cart=$(head -n 1 "$OUT/carts.txt")
    curl -sf -H "Cookie: $cart" "$BASE/checkout" | grep -q 'name="expected_total"' \
      || { echo "the seeded cart's checkout page doesn't render" >&2; exit 1; }
    scenario cart_page 64 -H "Cookie: $cart" "$BASE/cart"
    scenario checkout_page 64 -H "Cookie: $cart" "$BASE/checkout"
    scenario cart_update 64 -m POST -H "Cookie: $cart" -H "Accept: application/json" \
      -H "Content-Type: application/x-www-form-urlencoded" -D "$OUT/cart-update.txt" "$BASE/cart/update"
  fi
  # P2: page and fragment caches off; query and rich-text caches warm.
  if [[ "$only" =~ ^(all|p2)$ ]]; then
    start uncached
    scenario uncached_article 64 --urls-from-file "$OUT/urls.txt"
  fi
  stop
  uptime > "$RAW/load-after.txt"
  local args=(--dir "$OUT" --workers "$WORKERS" --duration "$DURATION" --runs "$RUNS" --oha "$(oha --version)")
  [ -n "${PERF_BASELINE:-}" ] && args+=(--baseline "$PERF_BASELINE" --regression-pct "${PERF_REGRESSION_PCT:-15}")
  [ "${PERF_ENFORCE_TARGETS:-0}" = "1" ] && args+=(--enforce-targets)
  python3 -I "$HERE/report.py" "${args[@]}"
}

case "$WHAT" in
  seed) build; theme; seed ;;
  gate) build; theme; seed; cms_env; "$CMS" perf plan-gate ;;
  all|p1|p2|p3|p4|checkout) build; theme; seed; rm -f "$RAW"/*.json "$RAW"/*.rss; run_all "$WHAT" ;;
  *) echo "usage: $0 [all|p1|p2|p3|p4|checkout|gate|seed]" >&2; exit 2 ;;
esac
