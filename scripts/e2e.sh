#!/usr/bin/env bash
# Runs the content-slice end-to-end test (docs/slices/content-slice.md "Done when").
# Needs Postgres (the local socket in /tmp as $USER, or PGHOST/PGUSER/PGPASSWORD),
# Node 20+, zip, and the Rust toolchain.
# Uses and then drops the database wordrust_e2e (override with E2E_DB; keep it with E2E_KEEP_DB=1).
set -euo pipefail
cd "$(dirname "$0")/../e2e"
export PATH="$HOME/.cargo/bin:$PATH"
[ -d node_modules ] || npm ci --no-audit --no-fund
# CI runners also need the browser's system libraries.
if [ -n "${CI:-}" ]; then npx playwright install --with-deps chromium; else npx playwright install chromium >/dev/null; fi
npx playwright test "$@"
