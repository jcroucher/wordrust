# E15 Performance

- **Goal.** Meet and enforce the PLAN §7 targets. Includes:
  - a reproducible perf harness
  - caching tiers with tag invalidation
  - a query-plan gate
  - perf budgets in the change-request checks gate
- **Milestones.**
  - M0: the harness itself is E00-14.
  - M1: CI perf job, caching tiers, query-plan gate (targets enforced from M1).
  - M2: budgets in the checks gate (wired by E11-11).
- **Dependencies.** E00-14 (baseline), E03 (queries), E06 (fragments), E08-04 (query cache).
- **Effort.** 2–3 wk (PLAN §16). Task sum 11–12.5 d (≈ 2.2–2.5 wk).

**Targets (PLAN §7, on 2 vCPU / 4 GB, Postgres on the same host, 10k articles + 1k events):**

| Scenario | Target |
|---|---|
| Cached anonymous page | ≥ 15k req/s, p99 ≤ 5 ms |
| Uncached article page (5 sections, 2 declared queries) | ≥ 2k req/s, p95 ≤ 15 ms, p99 ≤ 40 ms |
| Logged-in dynamic page (personalised section + 1 module filter) | ≥ 1.5k req/s, p95 ≤ 20 ms |
| REST/MCP typed query (20 rows) | p95 ≤ 10 ms |
| Module invocation overhead | p99 ≤ 100 µs |
| Core RSS under load | ≤ 200 MB |

---

### E15-01 Perf harness productionised
**Description:** Move the S6 harness into the repo: seed generator, k6/oha scenarios for all 6 targets, JSON + Markdown report, a comparison against the stored baseline.
**Acceptance criteria:**
- `cms perf run --scenario all` [I] produces the report.
- The comparison flags a > 15% p95 regression.
**Test plan:** Self-test with an injected sleep.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M1 (skeleton uses the S6 scripts)
**Assumptions:** —

**Status:** partial 2026-10-16 (`scripts/perf/run.sh`, `report.py`, `test_report.py`, `cms perf seed`). [V] Seeds the §8 set deterministically (10k articles, 1k pages for the 1k events [I: core has no event type], 1k users with sessions) in ~4 s, runs P1–P4 with oha (warm-up, N runs, median by p95), samples RSS (P6), writes `report.{json,md}` with the §1 checks and, given `PERF_BASELINE`, fails on > 15 % worse p95 or req/s. [V] Self-test: `test_report.py` (a 3 ms injected delay on every request is flagged, ±5 % noise isn't); 4 tests pass. [I] The command is `scripts/perf/run.sh all`, not `cms perf run --scenario all`. Not done: P5 (no Criterion bench in `cms-host`), P3's module filter (no filter contracts until E08-07), P3 rotating sessions. The MCP half of P4 was added 2026-10-23 (`mcp_query_20`; its request is checked by `crates/cms-core/tests/mcp_smoke.rs` `the_perf_harness_mcp_call_returns_20_rows` [V]) but hasn't been measured yet [I]. Numbers: performance.md §9.7.

### E15-02 CI perf job on the reference box
**Description:** Run the suite on a dedicated 2 vCPU / 4 GB runner per merge to main (and nightly). Fail on target miss or regression.
**Acceptance criteria:** The job fails when a target is missed, and the reports are archived per commit.
**Test plan:** A deliberately slowed branch.
**Priority:** P0 · **Effort:** 1 d · **Milestone:** M1
**Assumptions:** A self-hosted runner with pinned hardware [I]. Shared CI runners are too noisy.

**Status:** partial 2026-10-16 (`.github/workflows/perf.yml`). Written, not run: it needs the self-hosted `[self-hosted, linux, x64, perf-reference]` runner, which doesn't exist, so the deliberately-slowed-branch test hasn't happened. Per push to `main`, nightly and on demand: plan gate on the seed, then all scenarios with `PERF_ENFORCE_TARGETS=1`, server and Postgres pinned to CPUs 0–1 and oha to 2–3, refuses a load average > 1.0, compares with the last `main` report (Actions cache), uploads `perf-<sha>` for 90 days. [V] YAML parses; the report self-test job runs on GitHub's runners. See ops/ci.md §5.

### E15-03 Full-page cache (anonymous)
**Description:** moka in-process cache keyed by route + locale + variant. Stale-while-revalidate. `Cache-Control`, `ETag` and `Surrogate-Key` headers. Bypassed for sessions, previews and `none` sections.
**Acceptance criteria:**
- Cached anonymous page ≥ 15k req/s, p99 ≤ 5 ms.
- A logged-in request never gets a cached anonymous page.
**Test plan:** The perf scenario + a cache-leak integration test.
**Priority:** P0 · **Effort:** 1.5–2 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 (`cms_core::cache::page`), targets unconfirmed. [V] Anonymous-only: never stores a request with a session cookie or `Authorization`, a search, a non-200 or non-HTML answer, `Set-Cookie`, `Vary`, `no-store`/`private`, or a CSP nonce; signed-in pages are `private, no-store`. ETag + 304, `Surrogate-Key`, `X-Cache`, stale-while-revalidate after the TTL only. Headers replay exactly. Tests: `cms-theme/tests/page_cache.rs` (7 tests: leak, publish/unpublish/trash, scheduled, menus/terms/settings/redirects, theme and release swap and domain change, lost listener, CSP nonce). [V] P1 30.3k req/s, p99 11.9 ms on loaded macOS (p99 target missed there; reference box pending). Not done: Valkey multi-node, request coalescing on misses. Shared edits: `server.rs` (fallback + write-barrier layer), `public.rs` (`has_search`), `state.rs` (`cache` field).

### E15-04 Tag invalidation via LISTEN/NOTIFY
**Description:** Each write publishes tags (object id, type). All cache tiers subscribe. Optional Valkey pub/sub behind a trait for multi-node.
**Acceptance criteria:**
- Publishing an article invalidates its page and the lists containing it within 1 s [I].
- No unrelated entries are evicted.
**Test plan:** Integration test.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 (migration 0014, `cms_core::cache::{tags,listener}`). [V] Triggers NOTIFY `cms_cache:<schema>` with `obj:`/`type:`/`path:`/`term:`/`menus`/`media:`/`*` tags for every write (any path, including the scheduler and raw SQL); values are valid only if none of their tags moved since their computation started, so nothing computed across a write is stored fresh; unrelated entries stay (test). Lost LISTEN → invalidate all and bypass until reconnected; scheduled items going public at `published_at` invalidate on time; release/theme swap invalidates all; unsafe requests wait for their own invalidations. [V] A direct SQL write is seen in 17 ms (debug, test suite); the API path is fresh on the next request. Not done: Valkey pub/sub behind a trait; CDN purge.

### E15-05 Per-section fragment cache
**Description:** Fragments are cached by section cacheability: `public`, `per-role` or `per-user` (with bounded size), and `none` is never cached. A logged-in page reuses public fragments.
**Acceptance criteria:**
- The logged-in dynamic page meets ≥ 1.5k req/s, p95 ≤ 20 ms.
- A `per-user` fragment is never served to another user.
**Test plan:** The perf scenario + a cross-user leak test.
**Priority:** P0 · **Effort:** 1.5–2 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 (`cms_theme::fragments`, `ThemeRenderer::render_regions`), targets unconfirmed. [V] `public`/`per-role`/`per-user` (own bounded tier)/`none`; keys include the section's query keys and the page when the template reads `page`; sections see `viewer` limited by their cacheability. Test `cms-theme/tests/fragments.rs`: per-user fragments never cross users, per-role never cross roles, public ones are reused by signed-in pages and can't see the viewer, page edits invalidate. [V] P3 2.0k req/s, p95 62 ms on loaded macOS (p95 target missed there). Shared edits: `theme.rs` (`render_section` extracted, page-read detection), `lib.rs` (render path).

### E15-06 Query result cache for declared queries
**Description:** Cache declared query results with tag invalidation. The key includes the permission context.
**Acceptance criteria:**
- A repeated declared query on a warm cache makes 0 DB round-trips.
- The permission context is part of the key (test).
**Test plan:** Integration test.
**Priority:** P1 · **Effort:** 1 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 (`cms_theme::queries`, `Caches::queries`). [V] Key = permission scope + query name + resolved arguments (`QueryScope`; every current declared query is public-only); results carry their tags. Tests: `query_batch.rs` (warm cache: 0 statements; a new article re-reads the list and leaves unrelated results cached) and a unit test that scope and arguments are part of the key.

### E15-07 Query-plan gate
**Description:** Run `EXPLAIN` on every generated query shape against seed data in CI. Fail on sequential scans over large tables (threshold [I]: > 10k rows), and on `Sort` nodes over more than N rows in list queries ([S6](../research/spikes/s6-perf.md)).
**Acceptance criteria:**
- Removing an index from a fixture schema fails the gate with the query and plan printed.
- An `ORDER BY` bound to a text output alias (the S6 bug) fails the gate.
**Test plan:** A fixture regression.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 (`objects::plan_gate`, `cms perf plan-gate`, `cms-core/tests/plan_gate.rs`). [V] EXPLAINs every generated shape (public get and lists, sticky/term/top-pages lists, admin and REST lists, search, route/term lookups, both batch statements) built by the request code; fails on Seq Scan > 1,000 rows or Sort > 1,000 rows (rank sorts exempt), printing SQL and plan. Dropping `routes_pkey` or the article listing index fails it; S6's `ORDER BY` on a `to_char` alias fails it. [V] It found every article list sorting all public rows; new partial listing indexes (migration 0014 + `db::listing_index_sql`): home list 0.7 ms vs 465 ms without (EXPLAIN ANALYZE, 10k seed, loaded host).

### E15-08 sqlx pool and prepared statement tuning
**Description:** Tune pool size, statement cache and timeouts for the reference box. Document the settings.
**Acceptance criteria:** The uncached article page meets ≥ 2k req/s, p95 ≤ 15 ms, p99 ≤ 40 ms.
**Test plan:** The perf scenario.
**Priority:** P0 · **Effort:** 1 d · **Milestone:** M1
**Assumptions:** —

**Status:** partial 2026-10-16 (`db::PoolTuning`). [V] `CMS_DB_POOL_MAX/MIN`, `CMS_DB_ACQUIRE_TIMEOUT_MS`, `CMS_DB_IDLE_TIMEOUT_S`, `CMS_DB_STATEMENT_CACHE` (512); no ping on every acquire. Documented in performance.md §9.4. Not met here: P2 1.18k req/s, p95 153 ms on loaded macOS vs ≥ 2k / 15 ms; the reference-box tuning run is pending. 2026-10-16, statements cut: an uncached article page was 9 statements (route, item, terms, canonical path, 2 settings, theme terms lookup per field, 2 batches), a page 8, home 4. Now 6 / 5 / 3 with every cache off and 1 / 1 / 0 as P2 runs (query tier warm): `get_public` reads the row, canonical path and term assignments in one statement; route resolutions, site title + tagline and term names go through `cache::memo` in the query tier, invalidated by the migration 0014 triggers [V: `crates/cms-theme/tests/page_statements.rs`, which also checks a tag rename, a title change and a slug change still show]. P2 on loaded macOS, back to back with the previous commit: 2.42–2.53k req/s vs 2.12–2.15k, p50 25–26 vs 29–30 ms, but p95 42–45 vs 38–39 ms and p99 55–59 vs 44–46 ms [V, load average 20–35; performance.md §9.7]. The slower tail is unexplained; the req/s criterion now passes here, p95/p99 don't, and the reference box decides.

### E15-09 RSS and footprint checks
**Description:** Measure core RSS under load (≤ 200 MB) and the `lite` footprint (`cms` + `postgres` on 1 GB). Track 4 GB for the AI-enabled stack.
**Acceptance criteria:** Reported per CI perf run. Failure if RSS exceeds 200 MB.
**Test plan:** The perf job.
**Priority:** P1 · **Effort:** 0.5–1 d · **Milestone:** M1
**Assumptions:** —

**Status:** partial 2026-10-16. [V] The harness samples the `cms` RSS through every scenario and idle, and the report fails P6 above 200 MB: 195 MB max (22 MB idle) on macOS with every tier warm, after lowering the cache defaults to ~80 MB total. Not done: the `lite` (cms + Postgres on 1 GB) and 4 GB AI-stack footprints.
