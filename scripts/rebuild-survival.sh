#!/usr/bin/env bash
# Rebuild-survival e2e, compose layer (E09d-09; docs/ops/persistence.md §8,
# ADR-013). Proves that rebuilding, recreating and `down -v` lose nothing:
#
#   1. install the site with the real compose file (lite + AI profiles)
#   2. create content and upload media (sha256 of every original recorded)
#   3. deploy an AI change: recorded LLM (fixtures/llm/event-change.jsonl, no
#      provider is ever called), approved over HTTP with step-up
#   5. save a draft: a draft post, and a visual-editor draft saved through the
#      editor API that the builder commits to drafts/<user> (E16a-08)
#      (the stand-in until the visual editor exists)
#   4. start a second change request and kill the builder while its checks
#      gate runs, leaving it mid-flight
#   6. `build --no-cache` + `up -d --force-recreate`, then `down` + `up`, then
#      `down -v` + `up`, asserting after each that content, upload bytes, the
#      site's git history and HEAD, the release pointer (and that it serves),
#      the draft, file ownership and the interrupted change request are intact
#   7. resume the interrupted change request (POST /resume) to `ready`
#   8. move the database away (a lost DB volume): cms must refuse to start or
#      initialise next to the populated data root; then put it back
#
# Every assertion prints a PASS or FAIL line. Uses a throwaway data root and
# compose project, never ./data or a running dev stack.
#
# Needs: Docker with Compose v2, curl, jq, git, sha256sum, GNU stat, and root
# or passwordless sudo (the data root holds files owned by the containers'
# fixed UIDs). Takes a long time: three image builds, one without the cache.
#
# Env:
#   RS_PORT         host port for cms (default 18080)
#   RS_BUILD_SECS   limit for each wait on the builder's sandbox builds (default 3600)
#   RS_KEEP=1       keep the stack and data root on exit, for debugging
#
# The process-level layer of the same test runs without Docker:
#   cargo test -p cms --test rebuild_survival -- --nocapture
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
port="${RS_PORT:-18080}"
build_secs="${RS_BUILD_SECS:-3600}"
work="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/wordrust-rs.XXXXXX")"
data="$work/data"
project="wordrust-rs-$$"
base="http://127.0.0.1:$port"
admin="admin@example.com"
password="rebuild-survival-$(od -An -tx1 -N8 /dev/urandom | tr -d ' \n')"
resp="$work/resp.json"
jar="$work/cookies"
csrf=""
code=""
phase="setup"
fails=0

# ---- helpers -------------------------------------------------------------------

pass() { printf 'PASS [%s] %s\n' "$phase" "$*"; }
fail() {
  printf 'FAIL [%s] %s\n' "$phase" "$*"
  fails=$((fails + 1))
}
die() {
  printf 'FAIL [%s] %s\n' "$phase" "$*"
  exit 1
}
# Stops after a group of assertions if any failed.
gate() { [ "$fails" = 0 ] || die "$fails assertion(s) failed"; }

for tool in docker curl jq git sha256sum stat od; do
  command -v "$tool" >/dev/null || die "needs $tool"
done
docker compose version >/dev/null 2>&1 || die "needs Docker Compose v2 (docker compose)"
if [ "$(id -u)" = 0 ]; then
  as_root() { "$@"; }
elif sudo -n true 2>/dev/null; then
  as_root() { sudo "$@"; }
else
  die "needs root or passwordless sudo to read and hash the containers' files in the data root"
fi

rand() { od -An -tx1 -N16 /dev/urandom | tr -d ' \n'; }

cat >"$work/env" <<EOF
POSTGRES_PASSWORD=rs-$(rand)
PREVIEW_DB_PASSWORD=rs-$(rand)
DATA_ROOT=$data
CMS_PUBLISH=127.0.0.1:$port
CMS_BASE_URL=$base
CMS_LLM_PROVIDER=fixture
EOF
# The recorded LLM: the builder reads the fixture; cargo-deny is off as in the
# fixture's recording run (crates/builder/tests/agent.rs). The perf budget is
# off too: a shared CI runner's jitter fails the fixture's harmless change
# (the budget is tested in crates/builder/tests/perf_budget.rs).
cat >"$work/override.yml" <<EOF
services:
  builder:
    environment:
      CMS_LLM_FIXTURE: /fixtures/llm/event-change.jsonl
      BUILDER_CARGO_DENY: "0"
      BUILDER_PERF_BUDGET: "0"
    volumes:
      - $repo/fixtures/llm:/fixtures/llm:ro
EOF

dc() {
  docker compose -p "$project" --env-file "$work/env" \
    -f "$repo/deploy/compose.yml" -f "$work/override.yml" --profile ai "$@"
}
up() {
  dc up -d "$@" --wait --wait-timeout 600 cms postgres builder sandbox pg-preview
}
sql() { dc exec -T postgres psql -U cms -d wordrust -Atq -v ON_ERROR_STOP=1 -c "$1"; }
git_site() {
  as_root git -c safe.directory='*' -c user.name='Site Owner' \
    -c user.email=owner@example.invalid -C "$data/site" "$@"
}
# A data-root path as the host sees it (rows store container paths under /data).
host_path() { printf '%s' "$data${1#/data}"; }

cleanup() {
  local status=$?
  if [ "$status" != 0 ]; then
    echo "---- compose logs (last 150 lines per service) ----"
    dc logs --no-color --tail 150 2>/dev/null || true
  fi
  if [ "${RS_KEEP:-0}" = 1 ]; then
    echo "kept: project $project, data root $data"
    return
  fi
  dc down -v --remove-orphans >/dev/null 2>&1 || true
  as_root rm -rf "$work"
}
trap cleanup EXIT

# api METHOD PATH [JSON]: the response body lands in $resp, the status in $code.
api() {
  local args=(-sS -o "$resp" -w '%{http_code}' -X "$1" -b "$jar" -c "$jar" -H "x-csrf-token: $csrf")
  if [ -n "${3:-}" ]; then args+=(-H 'content-type: application/json' --data "$3"); fi
  code="$(curl "${args[@]}" "$base/api/v1$2")"
}
expect_code() { [ "$code" = "$1" ] || die "$2: HTTP $code $(cat "$resp")"; }
login() {
  api POST /auth/login "$(jq -nc --arg e "$admin" --arg p "$password" '{email: $e, password: $p}')"
  expect_code 200 "login"
  csrf="$(jq -r .csrf_token "$resp")"
}
create() {
  api POST "/objects/$1" "$2"
  expect_code 201 "creating $1"
  jq -r .id "$resp"
}

cr_field() { sql "SELECT coalesce($2, '') FROM change_requests WHERE id = '$1'"; }
# wait_status ID STATUS SECONDS [POLL]
wait_status() {
  local id="$1" want="$2" limit="$3" poll="${4:-1}" start=$SECONDS s
  while :; do
    s="$(cr_field "$id" status)"
    [ "$s" = "$want" ] && return 0
    if [ "$s" = failed ] || ((SECONDS - start > limit)); then
      die "$id is $s, expected $want ($(cr_field "$id" failure))"
    fi
    sleep "$poll"
  done
}
# start_cr MESSAGE: chat, wait for the plan, approve it. Prints the id.
start_cr() {
  api POST /change-requests "$(jq -nc --arg m "$1" '{message: $m}')"
  expect_code 201 "creating a change request"
  local id
  id="$(jq -r .id "$resp")"
  wait_status "$id" planned 600
  api POST "/change-requests/$id/plan/approve"
  expect_code 200 "approving the plan of $id"
  printf '%s' "$id"
}

# The example events module on main, committed as the site owner would: the
# same files crates/builder/tests/common::site_with_events commits, with the
# SDK at the path the sandbox image provides.
add_events_module() {
  local site="$data/site" sdk=/opt/wordrust/crates/cms-sdk m
  tar -C "$repo/examples" --exclude=target -cf - modules/events site-types | as_root tar -C "$site" -xf -
  as_root cp "$repo/examples/Cargo.lock" "$site/Cargo.lock"
  for m in modules/events/Cargo.toml site-types/Cargo.toml; do
    as_root sed -i -e "s#\"../../../crates/cms-sdk\"#\"$sdk\"#" -e "s#\"../../crates/cms-sdk\"#\"$sdk\"#" "$site/$m"
  done
  as_root tee "$site/Cargo.toml" >/dev/null <<'EOF'
[workspace]
resolver = "3"
members = ["modules/*", "site-types"]

[workspace.package]
edition = "2024"
license = "Apache-2.0"

[profile.release]
opt-level = "z"
lto = "thin"
codegen-units = 16
strip = true
EOF
  git_site add -A
  git_site commit -q -m "Add the events module"
  as_root chown -R 10002:10001 "$site"
}

# editor_draft: saves a visual-editor draft through the editor API (E16a-04) and
# waits for the builder's drafts/<user> commit (E16a-08). Sets draft_branch and
# draft (its commit).
draft_overrides='{"format": 1, "overrides": {"part/header": {"base": {"padding-block": "{space.5}"}}}}'
editor_draft() {
  local user start=$SECONDS
  api GET /auth/me
  expect_code 200 "who am I"
  user="$(jq -r .user.id "$resp")"
  draft_branch="refs/heads/drafts/$user"
  api PUT /editor/draft "$(jq -nc --arg o "$draft_overrides" '{files: {"overrides.json": $o}, revision: 0}')"
  expect_code 200 "saving the editor draft"
  until draft="$(git_site rev-parse --verify -q "$draft_branch")"; do
    ((SECONDS - start < 120)) || die "the builder never committed $draft_branch"
    sleep 0.5
  done
}

# snapshot DIR: one file per aspect that must survive.
snapshot() {
  local dir="$1" t
  mkdir -p "$dir"
  : >"$dir/content"
  for t in $(sql "SELECT tablename FROM pg_tables WHERE schemaname = 'public'
                    AND (tablename LIKE 'obj\_%' OR tablename IN ('theme_drafts', 'media', 'revisions', 'routes', 'taxonomies', 'terms', 'term_assignments'))
                  ORDER BY 1"); do
    printf '%s %s\n' "$t" "$(sql "SELECT count(*) || ' rows, md5 ' || md5(coalesce(string_agg(r::text, E'\n' ORDER BY r::text), '')) FROM $t r")" >>"$dir/content"
  done
  as_root sh -c "cd '$data/uploads/originals' && find . -type f -exec sha256sum {} +" | sort -k2 >"$dir/uploads"
  {
    git_site for-each-ref --format='%(refname) %(objectname)'
    echo "HEAD $(git_site rev-parse refs/heads/main)"
    # Every ref, not --all: that also reads each worktree's HEAD, whose path
    # is the container's (/data/...), which doesn't exist on the host.
    git_site rev-list --glob='refs/*' | sort
  } >"$dir/git"
  sql "SELECT id FROM releases WHERE status = 'active'" >"$dir/release"
  # E09d-02: ownership and modes survive image rebuilds (fixed UIDs/GIDs).
  as_root find "$data" -maxdepth 2 -not -path "$data/postgres/*" -printf '%P %U:%G %m\n' | sort >"$dir/ownership"
}

# assert_intact: compares the stack against the snapshot taken before cycle 1.
assert_intact() {
  local now="$work/snap-now" part sha path served id from
  rm -rf "$now"
  snapshot "$now"
  for part in content uploads git release ownership; do
    if diff -u "$work/snap-before/$part" "$now/$part" >"$work/diff"; then
      pass "$part identical ($(wc -l <"$now/$part" | tr -d ' ') lines)"
    else
      fail "$part changed:"
      cat "$work/diff"
    fi
  done

  login
  api GET /releases
  served="$(jq -r '.active_id // ""' "$resp")"
  if [ "$code" = 200 ] && [ "$served" = "$release" ]; then
    pass "active release $release loaded by the new cms"
  else
    fail "cms serves release '$served', expected $release (HTTP $code)"
  fi
  api GET "$attendees_path"
  if [ "$code" = 200 ] && [ "$(jq -cS . "$resp")" = "$attendees" ]; then
    pass "the release's module serves the same answer"
  else
    fail "the module answered HTTP $code: $(cat "$resp")"
  fi

  while read -r path sha; do
    if [ "$(curl -fsS "$base$path" | sha256sum | cut -d' ' -f1)" = "$sha" ]; then
      pass "$path served byte-identical"
    else
      fail "$path serves different bytes"
    fi
  done <"$work/media"

  api GET "/objects/core.article/$draft_id"
  if [ "$code" = 200 ] && [ "$(jq -r .status "$resp")" = draft ]; then
    pass "draft post present"
  else
    fail "draft post missing (HTTP $code)"
  fi
  if [ "$(git_site rev-parse "$draft_branch" 2>/dev/null)" = "$draft" ]; then
    pass "$draft_branch commit present"
  else
    fail "$draft_branch commit missing"
  fi
  api GET /editor
  if [ "$code" = 200 ] && [ "$(jq -r '.draft.files["overrides.json"] // ""' "$resp")" = "$draft_overrides" ]; then
    pass "editor draft present"
  else
    fail "editor draft missing (HTTP $code)"
  fi

  # The builder's start-up recovery marks the killed run interrupted.
  id="$cr2"
  local start=$SECONDS
  while [ "$(cr_field "$id" status)" != interrupted ] && ((SECONDS - start < 120)); do sleep 1; done
  from="$(cr_field "$id" interrupted_from)"
  if [ "$(cr_field "$id" status)" = interrupted ] && { [ "$from" = checks ] || [ "$from" = implementing ]; }; then
    pass "in-flight change request $id is interrupted (from $from), resumable"
  else
    fail "in-flight change request $id is $(cr_field "$id" status) (from '$from')"
  fi
  if as_root test -e "$(host_path "$cr2_worktree")/.git"; then
    pass "its worktree is kept"
  else
    fail "its worktree $cr2_worktree is gone"
  fi
  gate
}

# ---- 1. install ----------------------------------------------------------------

echo "data root: $data (compose project $project)"
dc version
up --build
dc run --rm --no-deps site-init
add_events_module
dc run --rm --no-deps -e CMS_USER_PASSWORD="$password" cms user create --email "$admin" --name Admin --role admin >/dev/null
login
pass "installed: cms init, events module on main, admin"

# ---- 2. content and media --------------------------------------------------------

create core.article '{"title":"Survives rebuilds","status":"published","excerpt":"Published before the rebuild."}' >/dev/null
create core.page '{"title":"About","status":"published"}' >/dev/null
printf '%s' 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==' | base64 -d >"$work/photo.png"
{
  printf '%%PDF-1.4\n'
  head -c 200000 /dev/urandom
  printf '\n%%%%EOF\n'
} >"$work/brochure.pdf"
: >"$work/media"
for f in photo.png brochure.pdf; do
  code="$(curl -sS -o "$resp" -w '%{http_code}' -b "$jar" -H "x-csrf-token: $csrf" \
    -F "file=@$work/$f" -F 'alt=Survives rebuilds' "$base/api/v1/media")"
  expect_code 201 "uploading $f"
  # The stored file's sha256 (images are re-encoded on upload, E05-02).
  printf '%s %s\n' "$(jq -r .path "$resp")" "$(jq -r .sha256 "$resp")" >>"$work/media"
done
pass "content created, 2 files uploaded"

# ---- 3. an AI change, deployed -----------------------------------------------------

cr1="$(start_cr "When someone RSVPs to an event, tell them how many places are left.")"
wait_status "$cr1" ready "$build_secs"
api POST /auth/step-up "$(jq -nc --arg p "$password" '{password: $p}')"
expect_code 200 "step-up"
api POST "/change-requests/$cr1/approve-deploy"
expect_code 202 "approve-deploy"
wait_status "$cr1" released 900
release="$(sql "SELECT id FROM releases WHERE status = 'active'")"
event="$(create events.event '{"title":"Rust meetup","starts_at":"2027-03-01T18:00:00Z","status":"published","capacity":3}')"
attendees_path="/queries/events.attendees@1?event_id=$event"
api GET "$attendees_path"
expect_code 200 "the deployed module"
attendees="$(jq -cS . "$resp")"
pass "AI change $cr1 released ($release) and serving"

# ---- 5. a draft ---------------------------------------------------------------------

draft_id="$(create core.article '{"title":"Unpublished draft","status":"draft"}')"
editor_draft
pass "draft post, editor draft and $draft_branch saved"

# ---- 4. a second change request, killed mid-flight ------------------------------------

cr2="$(start_cr "Add an online link to events, for events that also stream online.")"
wait_status "$cr2" checks "$build_secs" 0.2
dc kill -s SIGKILL builder
[ "$(cr_field "$cr2" status)" = checks ] || die "the builder finished $cr2 before it was killed"
cr2_worktree="$(sql "SELECT path FROM builder_worktrees WHERE change_request = '$cr2'")"
pass "$cr2 left mid-flight: builder killed while its checks gate ran"

snapshot "$work/snap-before"

# ---- 6. rebuild, recreate, down, down -v ------------------------------------------------

phase="build --no-cache + up --force-recreate"
dc build --no-cache
up --force-recreate
assert_intact

phase="down + up"
dc down
up
assert_intact

phase="down -v + up"
dc down -v
up
assert_intact

# ---- 7. resume -------------------------------------------------------------------------

phase="resume"
api POST "/change-requests/$cr2/resume"
expect_code 200 "resume"
wait_status "$cr2" ready "$build_secs"
[ "$(sql "SELECT path FROM builder_worktrees WHERE change_request = '$cr2'")" = "$cr2_worktree" ] ||
  die "$cr2 resumed in another worktree"
[ "$(git_site rev-parse refs/heads/main)" = "$(sed -n 's/^HEAD //p' "$work/snap-before/git")" ] ||
  die "main moved while $cr2 resumed"
pass "$cr2 resumed via POST /resume and reached ready in the same worktree"

# ---- 8. the install-ID interlock --------------------------------------------------------

phase="interlock"
dc down
as_root mv "$data/postgres" "$work/postgres.saved"
dc up -d --wait --wait-timeout 300 postgres
for cmd in serve init; do
  rc=0
  out="$(timeout 180 docker compose -p "$project" --env-file "$work/env" -f "$repo/deploy/compose.yml" \
    -f "$work/override.yml" --profile ai run --rm --no-deps -T cms "$cmd" 2>&1)" || rc=$?
  if [ "$rc" != 0 ] && [ "$rc" != 124 ] && grep -q "refusing to start" <<<"$out"; then
    pass "cms $cmd refuses an empty database next to the populated data root"
  else
    fail "cms $cmd didn't refuse (exit $rc):"
    printf '%s\n' "$out" | tail -20
  fi
done
installs="$(sql "SELECT count(*) FROM settings WHERE key = 'install'" 2>/dev/null || echo 0)"
if [ "$installs" = 0 ]; then pass "the empty database was not initialised"; else fail "an install row was written"; fi
gate
dc down
as_root rm -rf "$data/postgres"
as_root mv "$work/postgres.saved" "$data/postgres"
up
login
api GET /releases
[ "$(jq -r '.active_id // ""' "$resp")" = "$release" ] || die "the restored database doesn't serve release $release"
pass "the original database starts again and serves release $release"

phase="done"
pass "rebuild-survival e2e passed"
