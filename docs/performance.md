# Performance architecture

This expands PLAN §7 ([`PLAN.md`](PLAN.md#7-performance-architecture-high-traffic-and-dynamic-pages)). The stated priorities are **high traffic** (throughput per core, tail latency) and **dynamic pages** (logged-in, commerce and API traffic that can't be page-cached). Cached pages are fast in any stack. The Rust + Wasmtime advantage only shows on uncached and dynamic paths, so those are what we benchmark ([`research/wasm-runtime.md`](research/wasm-runtime.md) §7).

Evidence tags: **[V]** verified, **[S]** secondary source, **[I]** inference or added detail.

Related: [`architecture/overview.md`](architecture/overview.md), [diagram c](architecture/diagrams.md#c-requestrender-data-flow-with-caching-tiers), [`ops/ci.md`](ops/ci.md), ADR-001 ([index](adr/README.md)).

## 1. Targets

Proposed targets [I]. They are baselined in spike **S6**, enforced in CI from **M1**, and must be met on the reference box for the M1 definition of done.

| # | Scenario | Target |
|---|---|---|
| P1 | Cached anonymous page | ≥ 15k req/s, p99 ≤ 5 ms |
| P2 | Uncached article page (5 sections, 2 declared queries) | ≥ 2k req/s, p95 ≤ 15 ms, p99 ≤ 40 ms |
| P3 | Logged-in dynamic page (personalised section + 1 module filter) | ≥ 1.5k req/s, p95 ≤ 20 ms |
| P4 | REST/MCP typed query (20 rows) | p95 ≤ 10 ms |
| P5a | Module invocation overhead, single-threaded microbenchmark (host → guest → host call) | p99 ≤ 100 µs |
| P5b | Module filter call under page load (P3 profile) | p50 ≤ 150 µs, p99 ≤ 2 ms |
| P6 | Core RSS under load (excluding Postgres) | ≤ 200 MB |

**Scenario definitions** (from [S6](research/spikes/s6-perf.md)):

- **Uncached** means no page, fragment or query cache. The rich-text HTML cache (tier 3) stays warm, because it is per field version and always hit in practice.
- Concurrency: c = 64 for page scenarios, c = 32 for REST and the module scenario. The server runs 2 worker threads.
- **macOS runs are informational only.** Only the Linux reference box (`--cpus 2 --memory 4g`, a quiet host) confirms or fails a target. S6's Mac run had load averages of 51–157 and 3–124% run-to-run p95 variance.
- P5 is split because epoch deadlines are wall-clock time: under page load S6 saw a module p50 of about 100 µs and a p99 of 1.2–2.4 ms, so a single "p99 ≤ 100 µs" can't hold under load.

**S6 Mac baseline (informational).** Best passes: P1 53.4k req/s, p99 4.4 ms; P3 4.3k req/s, p95 23.9 ms; P4 8.9k req/s, p95 5.9 ms; P6 14–44 MB. P2 reached only 1.2k req/s, p95 103 ms, on the overloaded host. The Linux run is pending.

**Related M0 gates** (spike S1, ADR-001):

- Instantiate + call with `InstancePre` + pooling: p99 ≤ 100 µs.
- 50 KB payload across the boundary: ≤ 1 ms.
- RSS per live instance: ≤ 2 MB [I].
- Cranelift compile of a 1 MB component: ≤ 2 s.

The capability-linker task card (E9-03) adds one more: checks add ≤ 5 µs at p99.

**Later targets:** commerce checkout must meet the dynamic-page target (P3) at M9. The scenario is `scripts/perf/run.sh checkout` (the cart page, the checkout page and a cart update over a seeded store and 100 priced carts); it awaits the reference box like the rest.

## 2. Request path

1. **tokio/axum.**
2. **Route lookup.** An in-memory compiled radix trie built from `routes`, refreshed on `NOTIFY`. There is no regex rewrite table, unlike WordPress's `rewrite_rules` option (§3).
3. **Auth and session**, cached. Anonymous requests check the full-page cache here.
4. **Query planning.** The template's declared queries are batched into **one or two SQL round-trips**, with permission predicates injected.
5. **Section render.** minijinja templates are compiled and cached per release. Each section checks the fragment cache first.
6. **Response** with `ETag` and surrogate keys.

**Writes** commit, then `NOTIFY` the affected tags. Events go through the outbox to jobs, so slow listeners never sit on the request path.

## 3. Caching tiers

Each tier is tagged by object and type, and invalidated through Postgres `LISTEN/NOTIFY` (or Valkey pub/sub when multi-node).

| Tier | Key [I where noted] | Holds | Invalidated by | Notes |
|---|---|---|---|---|
| **1. Full-page** | route + locale + variant headers [I] | full anonymous responses | tags of every object/type the page read; release swap | moka in-process; optional Valkey multi-node. **Stale-while-revalidate.** Emits `Cache-Control` + `Surrogate-Key` so Caddy or a CDN can cache too. |
| **2. Fragment** | section instance + settings hash + cacheability scope (role or user) [I] | rendered section HTML | tags of the section's declared queries; release swap; settings change | Cacheability declared per section: `public`, `per-role`, `per-user`, `none`. A logged-in page reuses public fragments and renders only the private ones. |
| **3. Rich-text HTML** | object + field + version | `cms-richtext` output | new object version (the key changes) | Cheap because the key includes the version. |
| **4. Query result** | declared query + params + permission scope [I] | rows from declared queries | tag invalidation per object/type | Must include the permission scope in the key so results never leak across roles [I]. |

**Invalidation rules** [I unless in PLAN]:

- **Tags.** Writes publish tags `type:<type_id>` and `obj:<type_id>:<id>` on `NOTIFY`. Every node drops the matching entries. List-style queries also listen for the type-level tag.
- **Release swap.** Swapping the release registry invalidates every tier that depends on templates, sections or filters. Tiers 1 and 2 are keyed by release id in practice, so the swap makes old entries unreachable rather than flushing them.
- **Lost NOTIFY.** If a node loses its `LISTEN` connection, it must treat all caches as stale on reconnect. NOTIFY isn't durable.
- **CDN or Caddy.** Downstream caches are purged by surrogate key, or rely on short `max-age` + SWR. The purge mechanism is an M1 detail.

## 4. Modules on the hot path

- `InstancePre` + pooling allocator + CoW heap images. Wasmtime 1.0 measured ~5 µs instantiation for SpiderMonkey [V]. Budget low tens of µs with real WASI and resources [I].
- **One `Store` per invocation**, epoch deadlines (filters 2 ms by default, interceptors 5 ms). Epochs are 2–3× cheaper than fuel [V].
- **Payloads** are handles (`resource`s) or compact binary (CBOR via `minicbor-serde`, decided in S1), not big JSON. Canonical ABI copies are O(n) per crossing [I].
- **Heavy work goes to jobs.**
- **Filters** run in a deterministic order and can be memoised per request.
- `async_stack_size` (2 MiB default) and `max_wasm_stack` (512 KiB) are kept well apart [V].

## 5. Database strategy and the query-plan gate

- **Indexes** are generated from schemas: `index = true` fields, `indexes = [[…]]` composites, FKs, unique slugs, the GIN index on `search tsvector` [I], and `ext jsonb` GIN only if declared [I].
- **Connections:** prepared statements and a tuned sqlx pool. Pool size is set per role (`web` vs `jobs`) [I].
- **Batching.** Dataloader-style batching per request. Declared queries are planned together.
- **Reads:** cursor pagination only. No `OFFSET` on large tables [I].
- **Migrations:** `CREATE INDEX CONCURRENTLY` runs outside the transaction, so index builds don't block writes.
- **CI query-plan gate.** `EXPLAIN` on every generated query against seed data fails on **sequential scans over large tables**. Concretely [I]:
  - run `EXPLAIN (FORMAT JSON)` after `ANALYZE` on the S6 seed data set
  - fail on any `Seq Scan` node on a table above a row threshold (start at 1,000 rows)
  - fail on a `Sort` node over more than N rows [I: 1,000] in a list query. S6 found an unqualified `ORDER BY published_at` that bound to a `to_char(…) AS published_at` output alias: Postgres sorted text and ignored the index (0.16 ms → 22 ms per query, REST 148 req/s). A seq-scan-only gate misses this.
  - keep an explicit allow-list for intentionally small tables
- **Read replicas** route declared read-only queries (post-MVP, M10).

## 6. Perf budgets in the checks gate

Every agent change request runs a k6/oha load profile against the **changed routes** in the sandbox, as part of the checks gate (§10.1).

- **A regression of more than 15% on p95 blocks approval**, unless the user explicitly overrides it. The override is audited [I].
- **Baseline:** the same profile run against the currently active release, in the same sandbox, in the same job [I]. Comparing against stored numbers would be distorted by sandbox noise.
- **Scope:** the changed routes come from the diff, via the templates, sections, queries and filters it touches, using `.cms/registry.json` [I].
- **Where it shows:** the result is on the change-request card ("test and perf report").
- **Milestone:** the M2 definition of done requires that a perf regression > 15% blocks approval.

**As built (E11-11, 2026-10-19).** `test-host --perf` in the sandbox: the site built in-process as `cms` serves it, caches off, synthetic rows, the home page and three item pages per public type, 100 requests each at concurrency 4 through the full router. The builder alternates `main` (an export of it, built from the warm base) and the change request for three rounds and compares each page's best p95: a page more than 15 % **and** at least 2 ms slower, or failing where `main`'s answers, fails the `perf` step. The 2 ms floor keeps sub-millisecond pages from failing on jitter; best-of-three discounts a busy moment on the host. An admin accepts a slowdown with a step-up for exactly that commit (`perf_overrides`, audited as `checks.perf_accepted`). Measured here under heavy load from parallel builds: `main`'s pages 1–3 ms p95; a layout printing a long list on every page 11–22 ms, flagged on every page. [I] In-process timing leaves out the network and TLS, which are the same for both sides.

This is separate from **our** CI perf suite (§8 below and [`ops/ci.md`](ops/ci.md)), which guards the core against the §1 targets.

## 7. Scale-out

- **Nodes:** stateless `cms` nodes behind any load balancer. `--role web|jobs` splits rendering from background work.
- **Artifacts:** releases sit in shared storage (S3-compatible) or are replicated by the deployer.
- **Database:** Postgres primary plus replicas.
- **Invalidation:** NOTIFY, or Valkey pub/sub. Valkey also backs the shared full-page cache.
- **Singletons:** builder and sandbox stay singletons.
- **MCP:** 2026-07-28 is stateless, so round-robin works. The 2025-11-25 compatibility path (Cursor) needs **sticky sessions**.

## 8. Benchmark methodology

Proposed [I] unless stated. It is fixed in spike S6, and becomes the E15 perf harness.

### Reference box

- **Size:** 2 vCPU / 4 GB RAM, Postgres on the same host (PLAN §7).
- **Hardware:** a dedicated (not burstable) cloud instance, x86_64. Re-run on arm64 to check multi-arch parity.
- **Configuration:** Docker Compose as shipped, `cms` + `postgres` only. Builder and sandbox are stopped, so this is a `lite`-equivalent footprint.
- **Load generator:** on a **separate** machine on the same network, so it doesn't steal CPU from the system under test.

### Seed data

- **Content:** 10k articles + 1k events (PLAN §7). Articles have realistic rich text (Tiptap JSON with 5–30 nodes), tags and media references.
- **Users:** about 1k users across roles, so logged-in scenarios can pick random sessions.
- **Generation:** a deterministic seed (fixed RNG seed) produced by a `cms` seeding command, so runs are comparable across commits.

### Scenarios

| Target | Scenario |
|---|---|
| P1 | random article URLs, warm full-page cache |
| P2 | full-page and fragment caches disabled for the run; query and rich-text caches warm; random articles |
| P3 | authenticated sessions; one `per-user` section plus one WASM filter |
| P4 | REST typed query returning 20 rows (`rest_query_20`), plus the equivalent MCP tool call (`mcp_query_20`, added 2026-10-23; not yet measured) |
| P5 | Criterion micro-benchmark inside `cms-host` |
| P6 | RSS sampled during the P2 and P3 runs |

### Tools

- **oha** for fixed-concurrency throughput and latency histograms (P1, P2, P4).
- **k6** for scripted scenarios with sessions and mixed traffic (P3, the checks-gate profiles).
- **Criterion** for P5 and the S1 gates.

### Procedure

1. Warm up for 30 s.
2. Measure for 60 s.
3. Repeat 3 times and report the median run.
4. Concurrency is swept (e.g. 32 / 64 / 128). The target is checked at the concurrency that maximises throughput **while** meeting the latency bound.
5. Record the commit, the image digest, the Postgres version and the hardware for every result.

### What counts as a pass

- **Per scenario:** the throughput target is met **and** the latency percentile is met in the median of 3 runs, with an error rate below 0.1% (non-2xx/3xx).
- **P6:** RSS stays at or below 200 MB throughout.
- **CI regression rule:** a regression is a failure. PLAN §14 doesn't set a numeric threshold for our CI. We propose failing at > 10% degradation of p95 or throughput against the last main-branch baseline, measured on the same runner class. Absolute targets are checked on the reference box at milestones.
- **Change requests:** > 15% p95 regression on the changed routes blocks approval (§6).

## 9. As built (M1, 2026-10-16)

E15-01..09 and E03-14. Code: `cms_core::cache` (tiers 1, 2 and 4 and their invalidation), `cms_core::objects::batch` (per-request batching), `cms_core::objects::plan_gate`, `cms_core::perf` (seed), `cms_theme::fragments`, `scripts/perf/`, `.github/workflows/perf.yml`.

### 9.1 Caches and invalidation

- **Off until enabled.** `cms serve` turns the caches on (`Caches::enable`); one-off commands, previews and tests don't have them unless they ask. A tier also stays bypassed while its invalidation listener is down.
- **Tier 1, full page** (E15-03): in front of the public handler. Key: path + raw query string. Stored only for `GET` without a `cms_session` cookie or `Authorization` header, not `/search` or `/?s=`, answered `200` `text/html` with no `Set-Cookie`, `Vary`, `Cache-Control: no-store|private|no-cache` or CSP `'nonce-…'` (a per-request nonce must never be shared), and nothing in the render calling `cache::no_store()`. Responses carry `X-Cache` (`HIT`/`MISS`/`STALE`/`BYPASS`), a strong `ETag` (304 on `If-None-Match`), `Cache-Control: public, max-age=<CMS_PAGE_CACHE_MAX_AGE>, must-revalidate` and `Surrogate-Key` (the tags). Stored headers (CSP included) replay exactly. A signed-in visitor's page is `Cache-Control: private, no-store`. 404s and redirects aren't cached; `/_theme/` assets and other non-fallback routes never pass through it.
- **Tier 2, fragments** (E15-05): key = theme instance + template + section id + scope (`public`, `role:<role>`, `user:<id>:<role>`) + the section's query keys + the page when the template reads `page` (minijinja's undeclared variables; an `include`/`import`/`extends` counts as reading it). `none` is never cached, `per-user` fragments live in their own bounded tier. A section sees `viewer` limited by its cacheability (`public`: never signed in; `per-role`: role; `per-user`/`none`: id and role), so a fragment can't hold more than its key allows. Only the declared queries of sections that must be rendered run.
- **Tier 4, declared-query results** (E15-06): key = permission scope + query name + resolved arguments. Every current declared query reads only public rows, so the scope is `public`; a viewer-dependent query must return its role or user scope (`queries::QueryScope`). The same tier holds three small values every page reads, through `cache::memo` (E15-08): route resolutions (`core:route|<path>`, tagged `path:<path>`, plus the target's `obj:` for a redirect to it), the site title and tagline (`core:site-identity`, dropped by any settings write's `*`) and term names per id set (`core:term-names|…`, tagged `term:<id>`). Unknown paths (`null`) aren't kept.
- **Tags** (E15-04). Triggers from migration 0014 `NOTIFY cms_cache:<schema>` on commit, so every writer is covered (REST, MCP, modules, importer, scheduler, raw SQL in a job):

  | Write | Tags |
  |---|---|
  | object row | `obj:<type>:<id>`; `type:<type>` only when the row was or is public (`published`/`scheduled`), so draft saves don't touch lists |
  | `routes` | `path:<path>`, plus the target's `obj:` and `type:` |
  | `terms` | `term:<id>`, `terms` |
  | `term_assignments` | `obj:`, `type:`, `term:` |
  | `media` (update, delete) | `media:<id>` |
  | `menus`, `menu_locations` | `menus` |
  | `redirect_rules` | `redirects` (only 404s use rules, and they aren't cached) |
  | `settings`, `domain_changes`, `releases` | `*` (everything) |

  Reads tag themselves (`get_public`, the list builders, `public_links`, `terms::find_by_slug`, `to_api`'s terms, `menus::resolve_location`, `media::find`, `search_public`); a value stores the tags its computation read.
- **Validity, not deletion.** Each invalidation bumps a generation counter and records it against the tag. A value records the generation from *before its first read* and is valid only while none of its tags (nor `*`) moved since, so a render that read old rows while a write committed is born stale and never served. No unrelated entry is touched.
- **Edges.** A lost `LISTEN` connection invalidates everything and bypasses the caches until it reconnects (sqlx's `try_recv`, which reports the drop instead of silently reconnecting). Scheduled items become public at `published_at`, before the scheduler job flips them: the listener keeps the next due time and the first request after it invalidates everything. A release swap, rollback or theme switch that replaces the live `Extensions` invalidates everything (pointer comparison, holding the old set so its address can't be reused). Unsafe requests wait, after the handler, until this node has seen its own invalidations (a `sync:` notification of its own; on a 1 s timeout everything is invalidated), so an editor's next page view after publishing is fresh. NOTIFY latency for writes outside HTTP: 17 ms in the test suite [V, debug build].
- **Stale-while-revalidate.** Only for age: after `CMS_PAGE_CACHE_TTL` a page is served for `CMS_PAGE_CACHE_SWR` more while one background render replaces it. An invalidated page is never served.
- **Not done.** Valkey pub/sub and a shared multi-node page cache; CDN purge by surrogate key; per-request coalescing of misses. Data read outside the tagged functions (e.g. a theme reading `users` for author names) is only bounded by the TTL.

### 9.2 Batching (E03-14)

Declared queries run as one statement per phase: `SELECT to_jsonb(ARRAY[(q1), (q2), …])`, lists keeping order through `ARRAY(SELECT … ORDER BY … LIMIT …)`. Phase 1 has every list, search and menu row; phase 2 every menu's targets (all types and terms together) or the fallback page list. A page's declared queries cost at most 2 round trips; a 10-item menu over two types and a taxonomy is one query, not ten [V, `cms-theme/tests/query_batch.rs`]. Whole requests, anonymous [V, `cms-theme/tests/page_statements.rs`, E15-08]:

| Page | Every cache off | As P2 (page and fragment tiers off, query tier warm) | Before E15-08 (every cache off) |
|---|---|---|---|
| Article (2 terms fields) | 6: route, item, site title + tagline, term names, 2 batches | 1: the item | 9–10 (one terms statement per field) |
| Page | 6: route, site identity (front/posts page, E14-12), item, site identity, 2 batches | 1: the item | 8 |
| Home | 4: site identity (front page), site identity, 2 batches | 0 | 4 |

The site identity is one statement for the title, tagline, front page and posts page (`site_settings::identity`, query tier). With every cache off the resolver and the theme each read it, so pages and the home page pay one statement more than before E14-12; with the query tier warm they pay nothing for it.

The item statement carries its canonical path and term assignments as subqueries (`objects::read::push_get_public`), so the content API's single-item read is one statement too. The item itself isn't cached: P2 measures rendering from it.

### 9.3 Query-plan gate (E15-07)

`objects::plan_gate` EXPLAINs every generated query shape with sample values from the data (custom plans): per content type the public get, newest/page-5/sticky/term/top-pages lists, admin list, REST public/staff/search lists, terms and canonical-path lookups, route lookup; and both batch statements. Rules: `Seq Scan` on a table above 1,000 rows, `Sort` over more than 1,000 rows (sorts by `ts_rank` are exempt: relevance can't come from an index). Runs in `cargo test` (`cms-core/tests/plan_gate.rs`, 6k seeded articles) and as `cms perf plan-gate`.

On first run it failed every article list [V]: `PUBLIC_PREDICATE`'s `OR` can't use the `(status, published_at)` index for ordering, so each list sorted every public row. Migration 0014 and `db::listing_index_sql` add, per editorial type, a partial `(published_at DESC NULLS LAST, id DESC) WHERE status IN ('published','scheduled')`, a sticky-first variant where the type has a `sticky` column, and `(updated_at DESC, id DESC)` for the admin and REST lists. The home list query on the 10k seed: 0.7 ms with the index, 465–477 ms without (top-N heapsort over every row's jsonb) [V: EXPLAIN ANALYZE, macOS under a load average of ~300, so the absolute numbers are inflated].

### 9.4 Connections (E15-08)

| Setting | Default | |
|---|---|---|
| `CMS_DB_POOL_MAX` | 16 | per process; set per role (`web`, `jobs`) |
| `CMS_DB_POOL_MIN` | 2 | kept open |
| `CMS_DB_ACQUIRE_TIMEOUT_MS` | 5000 | |
| `CMS_DB_IDLE_TIMEOUT_S` | 600 | 0 = never |
| `CMS_DB_STATEMENT_CACHE` | 512 | prepared statements per connection (sqlx's default 100 churns with per-type generated SQL) |

Connections are no longer pinged on every acquire (sqlx's `test_before_acquire`, one extra round trip per checkout); a connection broken by a Postgres restart fails one query and is dropped. The 2-vCPU reference values aren't tuned yet: that needs the reference box [I].

### 9.5 Cache configuration

| Setting | Default | |
|---|---|---|
| `CMS_PAGE_CACHE` | on | `off` disables tier 1 |
| `CMS_PAGE_CACHE_MB` | 32 | |
| `CMS_PAGE_CACHE_TTL` | 300 | seconds fresh |
| `CMS_PAGE_CACHE_SWR` | 60 | seconds served stale while re-rendering |
| `CMS_PAGE_CACHE_MAX_AGE` | 0 | `max-age` for browsers/CDNs (no purge yet, so revalidate with the ETag) |
| `CMS_FRAGMENT_CACHE` / `_MB` | on / 16 | tier 2 |
| `CMS_FRAGMENT_CACHE_PER_USER` | 2000 | `per-user` fragments kept |
| `CMS_QUERY_CACHE` / `_MB` | on / 16 | tier 4 |

Together ~80 MB at most, plus the theme's 64 MB rich-text cache, to leave room under P6's 200 MB.

### 9.6 Harness (E15-01, E15-02, E15-09)

`scripts/perf/run.sh [all|p1|p2|p3|p4|gate|seed]` (the card's `cms perf run --scenario all` [I] became a script; `cms perf seed` and `cms perf plan-gate` are the server-side parts). It seeds 10k articles, 1k pages (standing in for PLAN's 1k events: core has no event type [I]), 1k users with sessions, 50 categories, 200 tags and a menu, in ~4 s of bulk SQL; serves the default theme plus an article template of 6 sections (header, entry, body, latest posts, a `per-user` account section, footer) with 2 declared queries; and runs P1 (random article URLs, page cache warm), P3 (one session cookie, page cache bypassed, fragments warm), P4 (`/api/v1/content/core.article?per_page=20`, then the same 20 rows as a stateless 2026-07-28 MCP `tools/call` of `core_article_list` with an editor's `content:read` token, body `scripts/perf/mcp_query_20.json`; the script turns the MCP rate limits off and checks one call returns items first), then restarts with `CMS_PAGE_CACHE=off CMS_FRAGMENT_CACHE=off` for P2. RSS is sampled throughout (P6). `report.py` writes `report.{json,md}`, checks §1, and with `PERF_BASELINE` fails on > 15 % worse p95 or req/s; `test_report.py` is its self-test (a 3 ms injected delay is a regression, ±5 % noise isn't). Settings are in the script header. See [`ops/ci.md`](ops/ci.md#5-performance-gate) for the CI job.

Gaps: P5 (no Criterion bench in `cms-host` yet; S1's numbers stand); P3's "module filter" (filter contracts arrive with E08-07); P3 uses one session, so its per-user fragment is always warm; the `lite` (1 GB) and AI-stack (4 GB) footprints aren't measured, only the `cms` process's RSS; oha runs on the same host unless `PERF_LOAD_CPUS` pins it.

### 9.7 Measurements

All [V] on this machine and **informational only** (§1: macOS doesn't confirm or fail a target): Apple M1 Pro, 8 cores, 32 GB, macOS, Postgres 17.11 (Postgres.app) and oha on the same host, release build, 2 Tokio workers, 20 s × 3 runs after a 10 s warm-up, commit `1f7aad2`. The host was shared with other agents' builds: load average 103 → 51 during the run, p95 spread between runs 43–137 %. The reference-box run is pending (E15-02's runner doesn't exist yet) [S: what it will show is unknown].

| Scenario | req/s | p50 ms | p95 ms | p99 ms | RSS max MB | vs target |
|---|---|---|---|---|---|---|
| P1 cached anonymous (1k hot pages) | 30,312 | 1.57 | 5.24 | 11.90 | 77 | req/s pass, p99 fail |
| P2 uncached article | 1,180 | 32.3 | 153 | 236 | 149 | fail |
| P3 logged-in, per-user section | 2,018 | 28.3 | 62.0 | 95.4 | 187 | req/s pass, p95 fail |
| P4 REST, 20 rows | 350 | 76.8 | 188 | 256 | 195 | fail |
| P6 RSS max | | | | | 195 (22 idle) | pass, narrowly |

**P2 after E15-08's statement cuts** (§9.2), measured back to back with the commit before them on the same host, same settings, P2 only, alternating builds [V; load average 20–35, so informational]:

| Build | Load avg (1 min) | req/s | p50 ms | p95 ms | p99 ms | p95 run spread |
|---|---|---|---|---|---|---|
| before (`8ec48e2`) | 34 | 2,154 | 28.9 | 38.3 | 46.4 | 8 % |
| after (`968307c`) | 35 | 2,418 | 26.1 | 45.1 | 59.0 | 67 % |
| after | 21 | 2,527 | 25.2 | 42.2 | 55.5 | 13 % |
| before | 22 | 2,120 | 29.8 | 39.3 | 44.4 | 8 % |

Throughput is 14–19 % higher and the median lower, but p95 is 7–18 % and p99 20–30 % *higher*: fewer round trips, yet a slower tail. Not explained yet [I: candidates are the larger single item statement, query-tier lookups and clones on every request, or host noise]; the reference box should decide before the tail is tuned. Both builds still miss P2's p95 ≤ 15 ms here.

An earlier run under a load average of ~240 got P1 336 req/s because the 10k-URL set didn't fit the page cache and every request missed; P1 now uses S6's 1,000-page hot set, pre-warmed. P4's database time is 1.5 ms for the 20-row query (`EXPLAIN ANALYZE`, index scan on `updated_at`), so its latency here is app-side (building and serialising 20 full objects, bodies included) plus host contention; not investigated further [I]. RSS reached 195 MB with every tier warm: P6 has little headroom, and the reference box should confirm it.
