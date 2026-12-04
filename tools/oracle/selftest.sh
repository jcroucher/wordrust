#!/usr/bin/env bash
# The oracle harness's self-test (E16c-10): records the goldens of Hello
# Dolly and Table of Contents Plus three times each on fresh WordPress, and
# checks that the normalised goldens are the same every run and the same as
# the committed ones (fixtures/<plugin>/goldens), and as the copies the
# reference conversions replay (examples/modules/*/tests/goldens). Then the
# same for the Press Titles fixture plugin. UPDATE=1 rewrites the committed
# goldens.
# Needs Docker and network (it downloads the pinned plugins).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
cd "$here"
goldens() { (cd "$root" && cargo run -q -p cms-plugconv --example goldens -- "$@"); }

# A reference conversion replays these goldens: keep its copy true to
# WordPress (examples/modules/<module>/tests/goldens).
module_of() {
  case "$1" in
    table-of-contents-plus) echo toc-plus ;;
    press-titles) echo press-titles ;;
  esac
}
check_module() {
  local m; m="$(module_of "$1")"
  [[ -n "$m" ]] || return 0
  local dir="$root/examples/modules/$m/tests/goldens"
  if [[ "${UPDATE:-0}" == 1 ]]; then
    find "$dir" -name '*.json' ! -name setup.json ! -name waivers.json -delete
    goldens normalise "$here/out/$1/1" "$dir"
  fi
  goldens same "$dir" "$here/out/$1/1"
  echo "$1: the $m module's goldens hold"
}

mkdir -p .dl out
while read -r slug version sha <&3; do
  [[ -z "$slug" || "$slug" == \#* ]] && continue
  zip=".dl/$slug.$version.zip"
  [[ -f "$zip" ]] || curl -fsSL -o "$zip" "https://downloads.wordpress.org/plugin/$slug.$version.zip"
  echo "$sha  $zip" | shasum -a 256 -c - >/dev/null
  rm -rf "out/$slug"
  for n in 1 2 3; do
    ./run.sh "$zip" "fixtures/$slug" "out/$slug/$n" >"out/$slug.$n.log" 2>&1 || { cat "out/$slug.$n.log"; exit 1; }
  done
  goldens same "$here/out/$slug/1" "$here/out/$slug/2" "$here/out/$slug/3"
  if [[ "${UPDATE:-0}" == 1 ]]; then
    rm -rf "fixtures/$slug/goldens"
    goldens normalise "$here/out/$slug/1" "$here/fixtures/$slug/goldens"
  fi
  goldens same "$here/fixtures/$slug/goldens" "$here/out/$slug/1"
  check_module "$slug"
  echo "$slug: reproducible"
done 3< plugins.txt

# The reference conversion's plugin (E16c-11).
rm -rf out/press-titles .dl/press-titles.zip
(cd "$root/fixtures/plugins" && zip -qr "$here/.dl/press-titles.zip" press-titles)
for n in 1 2 3; do
  ./run.sh .dl/press-titles.zip fixtures/press-titles "out/press-titles/$n" >"out/press-titles.$n.log" 2>&1 || { cat "out/press-titles.$n.log"; exit 1; }
done
goldens same "$here/out/press-titles/1" "$here/out/press-titles/2" "$here/out/press-titles/3"
check_module press-titles
echo "press-titles: reproducible"
