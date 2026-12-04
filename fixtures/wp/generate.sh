#!/usr/bin/env bash
# Regenerates the WordPress fixture (basic-site.xml, uploads/, password-vectors.json)
# with WordPress Playground. Needs Node 22 (the CLI's fs-ext has no prebuilt binary
# for Node 26 yet) and network access to download WordPress.
#
#   NODE_BIN=~/.nvm/versions/node/v22.22.2/bin fixtures/wp/generate.sh
set -euo pipefail
cd "$(dirname "$0")"
PLAYGROUND_CLI="@wp-playground/cli@3.1.57"
WP_VERSION="${WP_VERSION:-7.1.3}"
PHP_VERSION="${PHP_VERSION:-8.3}"
SITE_URL="https://fixture.example.test"
NODE_BIN="${NODE_BIN:-$HOME/.nvm/versions/node/v22.22.2/bin}"
export PATH="$NODE_BIN:$PATH"

rm -rf .build && mkdir -p .build
"$NODE_BIN/npx" -y "$PLAYGROUND_CLI" run-blueprint \
  --wp="$WP_VERSION" --php="$PHP_VERSION" --site-url="$SITE_URL" \
  --mount="$PWD:/fixture" --mount="$PWD/.build:/out" \
  --blueprint=blueprint.json --verbosity=normal

test -s .build/basic-site.xml
rm -rf uploads
mv .build/uploads uploads
mv .build/basic-site.xml basic-site.xml
mv .build/password-vectors.json password-vectors.json

# Reference outputs of wpautop(), parse_blocks() and shortcode_parse_atts().
mkdir -p .build
"$NODE_BIN/npx" -y "$PLAYGROUND_CLI" run-blueprint \
  --wp="$WP_VERSION" --php="$PHP_VERSION" --site-url="$SITE_URL" \
  --mount="$PWD:/fixture" --mount="$PWD/.build:/out" \
  --blueprint=vectors-blueprint.json --verbosity=normal
mv .build/wp-vectors.json wp-vectors.json
rm -rf .build
echo "fixture written: $(du -sh . | cut -f1)"
