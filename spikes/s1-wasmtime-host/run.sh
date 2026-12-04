#!/usr/bin/env bash
# S1 spike runner. Uses the rustup toolchain pinned in the repo's rust-toolchain.toml.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
case "${1:-all}" in
  guests) cargo build --release --target wasm32-wasip2 -p fixture -p mailer -p big ;;
  test)   "$0" guests && cargo test --release -p s1-host -- --nocapture --test-threads=1 ;;
  bench)  "$0" guests && cargo run --release -p s1-host --bin bench ;;
  all)    "$0" test && "$0" bench ;;
  *) echo "usage: $0 [guests|test|bench|all]"; exit 2 ;;
esac
