#!/usr/bin/env bash
# S2 spike runner. Needs local Postgres (socket /tmp, user $USER); uses database wordrust_spike_s2.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
case "${1:-test}" in
  test)    cargo test --release -- --nocapture --test-threads=1 ;;
  ddl)     cargo run -q --release --bin cms -- ddl fixtures/v1 ;;
  codegen) cargo run -q --release --bin cms -- codegen fixtures/v1 target/site-types ;;
  *) echo "usage: $0 [test|ddl|codegen]"; exit 2 ;;
esac
