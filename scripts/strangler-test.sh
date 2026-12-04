#!/usr/bin/env bash
# Tests the cutover strangler (deploy/caddy/strangler.Caddyfile, E14-14) with
# real Caddy in Docker: legacy paths reach the old site with its Host header,
# WordPress's admin redirects to the old site, everything else reaches
# wordrust. Needs Docker; leaves nothing running.
set -euo pipefail
cd "$(dirname "$0")/.."
image=caddy:2.11.7
port="${STRANGLER_PORT:-18080}"
name="wordrust-strangler-test-$$"
cleanup() { docker rm -f "$name" >/dev/null 2>&1 || true; }
trap cleanup EXIT

env_args=(
  -e "SITE_ADDRESS=:8080"
  -e "LEGACY_PATHS=/forums/* /members/*"
  -e "LEGACY_UPSTREAM=http://127.0.0.1:9001"
  -e "LEGACY_HOST=legacy.example.com"
  -e "LEGACY_URL=https://legacy.example.com"
  -e "CMS_UPSTREAM=127.0.0.1:9002"
)
mounts=(
  -v "$PWD/deploy/caddy/strangler.Caddyfile:/etc/caddy/strangler.Caddyfile:ro"
  -v "$PWD/fixtures/strangler/test.Caddyfile:/etc/caddy/test.Caddyfile:ro"
)

# The shipped file is valid as production would set it.
docker run --rm "${mounts[@]}" \
  -e "SITE_ADDRESS=example.com, www.example.com" -e "LEGACY_PATHS=/forums/*" \
  -e "LEGACY_UPSTREAM=https://legacy.example.com" -e "LEGACY_HOST=legacy.example.com" \
  -e "LEGACY_URL=https://legacy.example.com" \
  "$image" caddy validate --config /etc/caddy/strangler.Caddyfile --adapter caddyfile >/dev/null 2>&1 \
  || { echo "FAIL the shipped Caddyfile doesn't validate"; exit 1; }

docker run -d --name "$name" -p "127.0.0.1:$port:8080" "${mounts[@]}" "${env_args[@]}" \
  "$image" caddy run --config /etc/caddy/test.Caddyfile --adapter caddyfile >/dev/null
for _ in $(seq 1 50); do
  curl -fsS -o /dev/null "http://127.0.0.1:$port/" 2>/dev/null && break
  sleep 0.2
done

fail=0
expect_body() { # path, expected body
  local got
  got=$(curl -sS "http://127.0.0.1:$port$1")
  if [[ "$got" == "$2" ]]; then echo "ok   $1 → $got"; else echo "FAIL $1: got '$got', want '$2'"; fail=1; fi
}
expect_redirect() { # path, expected location
  local out code loc
  out=$(curl -sS -o /dev/null -w '%{http_code} %{redirect_url}' "http://127.0.0.1:$port$1")
  code=${out%% *}; loc=${out#* }
  if [[ "$code" == 302 && "$loc" == "$2" ]]; then echo "ok   $1 → 302 $loc"; else echo "FAIL $1: got '$out', want '302 $2'"; fail=1; fi
}

expect_body /forums/topic/1 "legacy host=legacy.example.com uri=/forums/topic/1"
expect_body "/members/?page=2" "legacy host=legacy.example.com uri=/members/?page=2"
expect_body / "wordrust uri=/"
expect_body /2019/02/hello-rust/ "wordrust uri=/2019/02/hello-rust/"
expect_body /forumsx "wordrust uri=/forumsx"
expect_redirect /wp-admin/ "https://legacy.example.com/wp-admin/"
expect_redirect "/wp-login.php?action=lostpassword" "https://legacy.example.com/wp-login.php?action=lostpassword"
exit $fail
