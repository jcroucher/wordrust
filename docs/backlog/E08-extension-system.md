# E08 Extension system

- **Goal.** The typed extension contract (ADR-004, PLAN §8.1): a registry builder, the five primitives (event, interceptor, filter, command, query), an ordering solver, outbox + dispatcher on a Postgres job queue, and per-invocation tracing.
- **Milestones.**
  - M0.5: job queue, outbox, registry, commands, queries, events.
  - M2: interceptors, filters, ordering solver, `cms contracts diff`, registry docs.
- **Dependencies.**
  - E03 (CRUD hook points)
  - E09 (guest invocation)
  - E02 (permissions on commands)
- **Effort.** 2–3 wk (PLAN §16). Task sum 14.5–15 d (≈ 2.9–3 wk).

---

### E08-01 Postgres `SKIP LOCKED` job queue with cron [SK]
**Description:** The `jobs` table. Enqueue with `run_at`. Workers claim with `FOR UPDATE SKIP LOCKED`. Retries with exponential backoff, a dead-letter state, and a cron parser for recurring jobs. Each job records its release id. Kept behind a `JobQueue` trait (so apalis can be evaluated later).
**Acceptance criteria:**
- 1k jobs across 4 workers: each runs exactly once.
- A failing job retries N times, then dead-letters.
- A cron job fires on schedule.
- A killed worker's job is reclaimed after its lease [I].
**Test plan:** Integration tests including a kill -9 worker test.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** About 150 lines of core logic (PLAN §4).

### E08-02 Registry builder and `.cms/registry.json` [SK]
**Description:** At release build, collect contracts from first-party modules and site manifests (`provides`, `subscribes`), their schemas, owners and docs. Emit `.cms/registry.json` and `.cms/manifest.json`. Validate single ownership of commands and queries.
**Acceptance criteria:**
- Two modules providing the same command fails the build.
- A subscription to an unknown contract fails the build.
- The registry is deterministic.
- Every capability string has a `label` and `description` for the approval UI (adopted from EmDash, [S0](../research/spikes/s0-emdash.md)).
**Test plan:** Unit tests with fixture manifests. A golden registry.
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** —

### E08-03 Commands: dispatch, permissions, exposure [SK]
**Description:** Named, permissioned writes, routed to the owner (native or WASM). Auto-exposed as REST (`POST /api/commands/<name>`), admin action, MCP tool and agent tool, all from the registry. Typed result and error.
**Acceptance criteria:**
- `events.rsvp@1` is reachable via REST and MCP with identical semantics.
- The `permission` attribute is enforced.
- Typed domain errors map to 4xx with a code.
**Test plan:** A contract test running one fixture call over all exposure paths.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —

### E08-04 Queries: dispatch and caching hook [SK]
**Description:** Named reads with the same exposure as commands, cacheable, with tags for E15 invalidation.
**Acceptance criteria:**
- `events.upcoming@1` is reachable via REST, MCP and section declarations.
- The cache key includes the role when the query is `per-role`.
**Test plan:** Integration tests.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —

### E08-05 Event outbox and dispatcher [SK]
**Description:** Domain writes insert into `event_outbox` in the same transaction. A dispatcher moves rows to jobs per subscriber. Delivery is at-least-once with an idempotency key (`event.id`). Failures are isolated per listener.
**Acceptance criteria:**
- A rolled-back transaction emits nothing.
- A committed write emits once per subscriber.
- One failing listener doesn't block the others.
- A duplicate delivery is detectable via `event.id`.
**Test plan:** Integration tests with a failing listener fixture.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —

### E08-06 Lifecycle phases [M2]
**Description:** install, migrate, start, stop and uninstall (with a data-retention choice) per module, invoked by the deployer.
**Acceptance criteria:**
- `start` runs once per release activation per node.
- Uninstall with "keep data" leaves the tables.
**Test plan:** Integration tests with a fixture module.
**Priority:** P1 · **Effort:** 1 d · **Milestone:** M2
**Deferred from the skeleton** (PLAN open decision 6, resolved 2026-10-13): the skeleton Event module needs no lifecycle hooks.
**Assumptions:** —

**Status:** done 2026-10-18 ([extension-api §2.6 as built](../extension-api.md#26-lifecycle-phases)). [V] `install` / `migrate` run in the deployer on the new set before the pointer moves (a failure swaps back and fails the release), `uninstall` with the outgoing code for removed modules (marked uninstalled with the pointer move; `purge` hard-deletes the module's rows and related core data only after that commits), `start` / `stop` read-only on every swap in every process; `module_installs` (0042) tracks versions and the retention choice (`cms module retention <id> keep|purge`). [V] Tests: `crates/cms-deploy/tests/deploy.rs` with the `phases` fixture: `start` runs once per activation per node (a following node too), and uninstall with keep leaves the table and rows. [V] Purges reach backups (2026-10-18): a ledger in `data/backups/purges.jsonl`, the `core.backup.scrub` job rewrites older backups and bundles (restic copies replaced), and a restore re-applies purges the snapshot predates; purge needs the module id typed when set and again at approval, and backups are rewritten only after a 7-day grace period in which `cms backup purge-cancel` keeps them as the way back ([backups §8](../ops/backups.md#8-module-purges-and-backups); test `a_purge_reaches_older_backups_and_a_restore_of_an_unreached_copy`). [I] Not yet: an `export` retention choice and an admin screen for it.

### E08-07 Interceptors inside transactions
**Description:** Sync, in-transaction (host-held tx handle), veto or enrich, 5 ms deadline. Wired into E03-09 before and after save.
**Acceptance criteria:**
- A veto returns a typed domain error and rolls back.
- Exceeding the deadline aborts with `interceptor_timeout`.
- Enrichment is persisted.
**Test plan:** Integration tests with fixture WASM interceptors.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M2
**Assumptions:** —

**Status:** done 2026-10-17 ([extension-api §2.2 as built](../extension-api.md#22-interceptor)). [V] Core contracts `content.before-save@1` (proceed, enrich `data`, veto; before validation) and `content.after-save@1` (proceed or veto) run inside every `objects::create_in`/`update_in`, in the registry's solved order (E08-09 now runs on real subscriptions), each before-save interceptor getting the previous one's payload. The guest's `tx` is the caller's own connection (`TxRes::Lent`, cms-host), so its reads and writes join the save. [V] A veto is a 422 with the module's code and rolls everything back (the row, its revision and audit, and the interceptor's own writes); the 5 ms deadline aborts with `interceptor_timeout` (504); a trap, a non-veto `Err` or changing a system field fails closed (`interceptor_failed`); nesting stops at 3 (`interceptor_depth`). [V] Registry build: subscriptions must name their `types`, each covered by a write grant (`rw` or `publish`) for both contracts (fixed 2026-10-17 for before-save and 2026-10-18 for after-save, which can block every save with a veto); `fail_closed` on an interceptor and unknown contracts are errors. SDK: `#[cms::interceptor]`, `Intercept<T>`, `BeforeSave`/`AfterSave`, `export! { interceptors: [...] }`. Tests: `crates/cms-host/tests/intercept.rs` (7 tests on the `examples/modules/guard` fixture: veto on create and update, enrichment persisted and chained across two subscribers, timeout, fail-closed, after-save veto rolling back the interceptor's writes, depth limit, unsubscribed types), registry unit tests (`interceptors_and_filters_are_solved_in_order`, `bad_interceptor_subscriptions_fail`, `an_interceptor_cycle_fails_the_build_with_its_path`). [V] A user's create/edit permission is checked before any interceptor runs (fixed 2026-10-17; before, an update ran interceptors ahead of the ownership check). [I] Modules can't declare their own interceptor contracts yet; interceptors don't run on `delete_in` (no `before-delete` contract).

### E08-08 Filters
**Description:** A pure transform with the same input and output schema. Only declared read queries. 10 ms wall-clock deadline (2 ms originally; raised after S6). A trap means skip + warn, or fail-closed if configured. Memoised per request.
**Acceptance criteria:**
- A trapping filter is skipped and the page still renders.
- In fail-closed mode the request fails.
- An identical input in the same request runs once.
**Test plan:** Integration tests.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M2
**Assumptions:** —

**Status:** done 2026-10-18 ([extension-api §2.3 as built](../extension-api.md#23-filter)). [V] `extension::filter::apply` runs subscribers in solved order on a read-only snapshot under a 10 ms deadline; a trap, `Err`, deadline or output failing the contract check is skipped with a warning and a count, or fails the request (`filter_failed`) with `fail_closed = true`. [V] Per-request memo (`filter::with_memo`, around every page render). [V] Filter points `navigation.items.transform@1` (E04-09) and `seo.meta.transform@1` (E04-11) in `cms-theme`, with strict output checks (no unsafe links, SEO image unchanged). SDK `#[cms::filter]`, `export! { filters }`, `contracts::{NavItem, SeoMeta}`. Tests: `crates/cms-host/tests/filter.rs` (5 tests on the `shaper` fixture). Fixed on the way: filter outputs and interceptor enrichments encoded a JSON `null` as an empty array. [V] Subscribing needs `filter:<contract>`, and `fail_closed` needs `filter:<contract>:fail-closed`, both shown at approval; SEO `canonical` must stay on the page's origin (security review 2026-10-18). [I] Not yet: limiting reads to declared queries; `render.content.transform@1`.

### E08-09 Ordering solver
**Description:** Topological sort of interceptors and filters by `before`/`after` module ids, then module id. Cycles or conflicts fail the build with a readable explanation.
**Acceptance criteria:**
- A fixture cycle fails with the cycle path printed.
- The order is deterministic across builds.
**Test plan:** Unit tests + proptest on random DAGs [I].
**Priority:** P0 · **Effort:** 1 d · **Milestone:** M2
**Assumptions:** —


**Status:** solver done 2026-10-16 (`extension::registry::{order_subscribers, topo_order}`); it runs on real subscriptions once E08-07/E08-08 add the first interceptor and filter contracts (until then, every such subscription is an unknown contract). [V] Kahn's algorithm over `before`/`after` with a sorted ready set, so ties break by module id; `before = ["*"]` means first, and two modules claiming it fail; constraints naming modules that don't subscribe are ignored. [V] A cycle fails with the path, starting at its smallest module id (`subscribers of x.y@1 have an ordering cycle: a → b → c → a`); modules that only depend on the cycle aren't named. The same message is used for `requires.modules` cycles. [V] Tests: unit tests plus proptests (`ordering_props`): on random DAGs of up to 12 modules every edge is respected and the order is the same whatever the input order; with a back edge added, the error is a real cycle (every step an edge).

### E08-10 Contract versioning and `cms contracts diff`
**Description:** `name@major`. A minor may only add optional fields. Deprecations get ≥ 2 core minors. The diff tool runs in CI and in the checks gate.
**Acceptance criteria:**
- Adding a required field in a minor fails.
- Removing a contract without deprecation fails.
**Test plan:** Golden diff fixtures.
**Priority:** P1 · **Effort:** 1 d · **Milestone:** M2
**Assumptions:** —
**Status:** done 2026-10-18 ([extension-api §7 as built](../extension-api.md#7-contract-versioning-and-deprecation)). [V] `minor` and `deprecated` per contract in `module.toml` (commands, queries, and a new `[events."…"]` table), shown in `registry.json` with the earliest removal version; `contracts::diff` and `cms contracts diff`; the checks gate's `contracts` step against `main`. [V] Tests: 15 golden fixtures (`crates/cms-core/tests/contracts.rs`), among them a required field added in a minor and a contract removed without (or too soon after) a deprecation, which fail; a gate unit test (`the_gate_fails_a_breaking_contract_change`). [I] Not yet: field schemas for named payload structs and events (only command input fields are compared), `#[deprecated]` in `site-types`, the admin Contracts page.

### E08-11 Per-invocation tracing and module log attribution [M2]
**Description:** Tracing spans per invocation (module, contract, release, duration, outcome). Structured logs per module via the `log` import.
**Acceptance criteria:** Every guest call produces a span with module and release attributes, and the logs filter by module.
**Test plan:** A test subscriber asserting the span fields.
**Priority:** P1 · **Effort:** 1 d · **Milestone:** M2
**Deferred from the skeleton** (PLAN open decision 6, resolved 2026-10-13): default per-request tracing is enough for the skeleton.
**Assumptions:** OpenTelemetry export is post-MVP.
**Status:** done 2026-10-18 ([extension-api §9 as built](../extension-api.md#9-observability)). [V] A `cms.invoke` span on every guest call (module, version, contract, primitive, release, request, duration, outcome, attempts, peak memory); guest log lines with structured fields (`ctx.log_with`) and a per-module rate limit; the admin log view attributes events inside a call to its module. Test: `crates/cms-host/tests/trace.rs`. [I] Not yet: child spans for host calls, metrics histograms.
