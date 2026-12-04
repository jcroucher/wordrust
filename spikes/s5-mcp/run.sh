#!/usr/bin/env bash
# S5 manual-check server. Prints fresh editor/reader PATs and config snippets for
# Claude Code, Cursor and VS Code. Nothing is written to any client config.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
case "${1:-serve}" in
  test)  cargo test -- --nocapture ;;
  serve) cargo run --release -q ;;
  *) echo "usage: $0 [serve|test]"; exit 2 ;;
esac
