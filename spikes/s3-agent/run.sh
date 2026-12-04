#!/usr/bin/env bash
# S3 spike runner. Needs local Postgres (socket /tmp, user $USER), database wordrust_spike_s3.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
case "${1:-test}" in
  wasm)   cargo build --release --target wasm32-wasip2 -p events ;;
  test)   "$0" wasm && cargo build --release -p s3-host && cargo test --release --workspace --exclude events -- --test-threads=4 && cargo test -p events ;;
  check)  "$0" wasm && cargo build --release -p s3-host && \
          ./target/release/s3-host rsvp-check --wasm target/wasm32-wasip2/release/events.wasm --module-toml modules/events/module.toml ;;
  warm)   "$0" wasm >/dev/null 2>&1; touch modules/events/src/lib.rs; /usr/bin/time -p cargo build --release --target wasm32-wasip2 -p events ;;
  *) echo "usage: $0 [wasm|test|check|warm]"; exit 2 ;;
esac
