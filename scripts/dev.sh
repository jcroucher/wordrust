#!/usr/bin/env bash
# Starts a local wordrust instance for trying it out:
#   database  wordrust_dev (created if missing; kept between runs; override with CMS_DATABASE_URL)
#   data dir  ./data (uploads, the site repo; never committed)
#   admin     http://127.0.0.1:8080/admin/ (override the address with CMS_BIND / CMS_BASE_URL)
# On first run it creates an admin user and prints the password once.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
export PATH="$HOME/.cargo/bin:$PATH"
export CMS_DATABASE_URL="${CMS_DATABASE_URL:-postgres://${USER}@localhost/wordrust_dev?host=/tmp}"
export CMS_DATA_DIR="${CMS_DATA_DIR:-$root/data}"
export CMS_BIND="${CMS_BIND:-127.0.0.1:8080}"
export CMS_BASE_URL="${CMS_BASE_URL:-http://$CMS_BIND}"

if [[ "$CMS_DATABASE_URL" == *"/wordrust_dev?"* ]] && ! psql -h /tmp -lqt | cut -d '|' -f1 | grep -qw wordrust_dev; then
  createdb -h /tmp wordrust_dev
  echo "created database wordrust_dev"
fi

# Build the admin when it's missing or older than its sources.
if [ ! -f admin/dist/index.html ] || [ -n "$(find admin/src admin/index.html admin/package.json -newer admin/dist/index.html -print -quit)" ]; then
  [ -d admin/node_modules ] || (cd admin && npm ci --no-audit --no-fund)
  (cd admin && npm run build)
fi

cargo build -q -p cms
cms="$root/target/debug/cms"
"$cms" migrate
# Data root layout and the site Git repo (data/site); a no-op once done.
"$cms" init

# Create an admin only when the database has no users yet.
users="$(psql "$CMS_DATABASE_URL" -tAc 'SELECT count(*) FROM users')"
if [ "$users" = "0" ]; then
  email="${CMS_ADMIN_EMAIL:-admin@example.com}"
  echo "Creating the first admin user ($email). Save the password printed below."
  "$cms" user create --email "$email" --name "Admin" --role admin
fi

echo
echo "Admin:  $CMS_BASE_URL/admin/"
echo "Import: $CMS_BASE_URL/admin/import  (or: target/debug/cms import wxr export.xml --uploads wp-content/uploads)"
echo
exec "$cms" serve
