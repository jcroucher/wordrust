#!/usr/bin/env bash
# S4 spike runner. Uses the rustup toolchain pinned in rust-toolchain.toml.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
case "${1:-all}" in
  goldens) (cd goldens && npm ci --no-audit --no-fund && node generate.mjs richtext && (cd .. && python3 goldens/random_docs.py 7) && node generate.mjs richtext-random) ;;
  test)    cargo test --release -- --nocapture --test-threads=1 ;;
  bench)   cargo run --release -p s4-sections --bin bench ;;
  all)     "$0" test && "$0" bench ;;
  *) echo "usage: $0 [goldens|test|bench|all]"; exit 2 ;;
esac
