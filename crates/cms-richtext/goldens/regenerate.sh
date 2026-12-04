#!/usr/bin/env bash
# Regenerates the @tiptap/html goldens for tests/fixtures/{richtext,richtext-random}.
# Needs Node 20+. Pinned Tiptap versions are in package.json.
set -euo pipefail
cd "$(dirname "$0")"
npm ci --no-audit --no-fund
node generate.mjs richtext
(cd .. && python3 goldens/random_docs.py 7)
node generate.mjs richtext-random
