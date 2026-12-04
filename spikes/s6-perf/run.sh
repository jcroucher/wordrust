#!/usr/bin/env bash
# S6 perf harness. One command: build, seed (idempotent), start the server, run every
# PLAN §7 scenario 3 times with oha, sample server RSS, write results/report.{json,md}.
#
#   ./run.sh              full run (defaults: 2 tokio workers, 10 s per run, 3 runs)
#   ./run.sh build        build guest + server, install oha if missing
#   ./run.sh test         smoke tests
#   S6_WORKERS=8 S6_DURATION=5s S6_RUNS=3 ./run.sh
#   S6_RICHTEXT_CACHE=0 S6_OUT=results/richtext-off ./run.sh   (no tier-3 rich-text cache)
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
WORKERS="${S6_WORKERS:-2}"; DURATION="${S6_DURATION:-10s}"; RUNS="${S6_RUNS:-3}"
PORT="${S6_PORT:-8687}"; BASE="http://127.0.0.1:$PORT"
OUT="${S6_OUT:-results}"   # e.g. S6_OUT=results/richtext-off S6_RICHTEXT_CACHE=0 ./run.sh
OHA_VERSION="1.16.0"

build() {
  command -v oha >/dev/null || cargo install --locked --version "$OHA_VERSION" oha
  cargo build -q --release --target wasm32-wasip2 \
    --manifest-path ../s1-wasmtime-host/guests/fixture/Cargo.toml --target-dir target
  cargo build -q --release -p s6-server
}

wait_quiet() {
  # Other spikes may be compiling; measuring next to rustc skews everything.
  for _ in $(seq 1 120); do
    if ! pgrep -x rustc >/dev/null && ! pgrep -f "cargo (build|test|run|install)" >/dev/null; then return 0; fi
    echo "waiting for concurrent cargo/rustc to finish…"; sleep 10
  done
  echo "warning: still busy after 20 min; measuring anyway"
}

case "${1:-all}" in
  build) build; exit 0 ;;
  test)  build; cargo test -q --release -p s6-server; exit 0 ;;
  all)   ;;
  *) echo "usage: $0 [all|build|test]"; exit 2 ;;
esac

build
./target/release/s6-server seed
mkdir -p "$OUT/raw"
rm -f $OUT/raw/*

S6_WORKERS="$WORKERS" S6_ADDR="127.0.0.1:$PORT" ./target/release/s6-server serve > $OUT/raw/server.log 2>&1 &
SERVER=$!
trap 'kill $SERVER 2>/dev/null || true' EXIT
for _ in $(seq 1 100); do curl -sf "$BASE/healthz" >/dev/null && break; sleep 0.2; done
curl -sf "$BASE/healthz" >/dev/null || { cat $OUT/raw/server.log; exit 1; }

wait_quiet
uptime > "$OUT/raw/load-before.txt"
(ps -Ao pcpu,comm -r | head -6 > "$OUT/raw/top-before.txt") || true
sysctl -n machdep.cpu.brand_string hw.ncpu hw.memsize 2>/dev/null > $OUT/raw/machine.txt || nproc > $OUT/raw/machine.txt

# name | concurrency | oha target args
SCENARIOS=(
  "cached_anonymous|64|--rand-regex-url $BASE/news/article-[1-9][0-9]{0,2}"
  "uncached_article|64|--rand-regex-url $BASE/_uncached/news/article-[1-9][0-9]{0,3}"
  "logged_in_dynamic|64|-H Cookie:session=sess-7 $BASE/account"
  "rest_query_20|32|$BASE/api/v1/content.latest?limit=20"
  "module_invocation|32|$BASE/bench/module"
)

sample_rss() { # pid outfile — max RSS (KiB) while the flag file exists
  local max=0 v
  while [ -f "$2.on" ]; do
    v=$(ps -o rss= -p "$1" 2>/dev/null | tr -d ' ' || echo 0)
    [ -n "$v" ] && [ "$v" -gt "$max" ] && max=$v
    sleep 0.25
  done
  echo "$max" > "$2"
}

for entry in "${SCENARIOS[@]}"; do
  IFS='|' read -r name conc args <<< "$entry"
  echo "== $name (c=$conc, $DURATION × $RUNS)"
  # Warm-up fills caches and pools; not recorded.
  # shellcheck disable=SC2086
  oha -z 3s -c "$conc" --no-tui --output-format quiet $args >/dev/null 2>&1 || true
  for run in $(seq 1 "$RUNS"); do
    curl -sf -X POST "$BASE/metrics/module/reset" >/dev/null
    touch "$OUT/raw/$name-$run.rss.on"
    sample_rss "$SERVER" "$OUT/raw/$name-$run.rss" &
    SAMPLER=$!
    # shellcheck disable=SC2086
    oha -z "$DURATION" -c "$conc" --no-tui --output-format json $args > "$OUT/raw/$name-$run.json"
    rm -f "$OUT/raw/$name-$run.rss.on"; wait $SAMPLER
    curl -sf "$BASE/metrics/module" > "$OUT/raw/$name-$run.module.json"
    python3 -c "import json;d=json.load(open('$OUT/raw/$name-$run.json'));s=d['summary'];p=d['latencyPercentiles'];print(f\"   run $run: {s['requestsPerSec']:.0f} req/s  p95 {p['p95']*1e3:.2f} ms  p99 {p['p99']*1e3:.2f} ms  ok {s['successRate']*100:.1f}%\")"
  done
done
uptime > $OUT/raw/load-after.txt
python3 report.py --dir "$OUT" --richtext-cache "${S6_RICHTEXT_CACHE:-1}" --workers "$WORKERS" --duration "$DURATION" --runs "$RUNS" --oha "$(oha --version)"
echo "wrote $OUT/report.md and $OUT/report.json"
