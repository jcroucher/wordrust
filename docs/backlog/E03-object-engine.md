# E03 Object engine

- **Goal.** Hybrid per-type tables driven by TOML schemas (ADR-003, PLAN §6). Includes:
  - schema loading and validation
  - DDL generation
  - codegen (`site-types`, TS types)
  - a typed query compiler with permission predicates and batching
  - revisions, audit, routes and FTS
- **Milestones.**
  - M0.5: loader, DDL, codegen, query compiler, permission predicates, audit, routes (minimal).
  - M1: revisions, terms, FTS, batching hardening.
- **Dependencies.**
  - E01.
  - E00-06/07 prototypes.
  - E02-05 (`can()`) for predicates.
- **Effort.** 4–6 wk (PLAN §16). Task sum 22–23 d (≈ 4.4–4.6 wk).

---

### E03-01 Shared system tables [SK]
**Description:** Core migrations for `object_types`, `revisions`, `audit_log`, `routes`, `terms`, `term_assignments`, `settings`, `jobs`, `event_outbox`, `releases`, `migration_runs`, `change_requests`, `agent_runs`, `ai_usage`, `mcp_tokens`, `secrets` (PLAN §6.2). Each table has only the columns its first consumer needs [I].
**Acceptance criteria:**
- All tables exist after `cms migrate`.
- `audit_log` rejects UPDATE and DELETE (trigger or revoked grants).
**Test plan:** A migration test. An append-only test on `audit_log`.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** `oauth_*` tables come with M4.

### E03-02 TOML schema loader + JSON Schema validation [SK]
**Description:** Productionise E00-06. Load `schemas/*.toml` and `modules/*/schemas/*.toml`. Validate against a published JSON Schema with path-qualified errors. Field types: text, slug, int, decimal, bool, datetime, ref, terms, richtext, json, media [I: media].
**Acceptance criteria:**
- The PLAN §6.1 example loads.
- Each invalid fixture (≥ 10 [I]) yields the expected error path.
- The JSON Schema is published at `.cms/schema/object-type.schema.json` [I].
**Test plan:** Table-driven fixtures. A snapshot of the error messages.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —
**Notes:** S2 covers the JSON Schema, the semantic checks and path-qualified errors ([S2 verdict](../research/spikes/s2-schema.md)). Still to add: version monotonicity against the content hash, and type id namespace equals the owning module id.

### E03-03 DDL generator for per-type tables [SK]
**Description:** Generate `obj_<module>_<type>`: system columns (`id uuid v7`, status, locale, `translation_group`, `author_id`, timestamps, `version`), scalar columns, FK columns with `on_delete`, many-to-many join tables, generated `search tsvector`, `ext jsonb`, declared indexes.
**Acceptance criteria:**
- The generated DDL applies in one transaction.
- Indexes declared `index = true` exist.
- A `ref` with `on_delete = "restrict"` blocks deleting the parent.
**Test plan:** Snapshot DDL. Apply + constraint tests in Postgres.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** Business-class types skip the status/publish columns (§6 class 2) [I].
**Notes:** S2 hand-writes the DDL generator; sea-query isn't used for DDL ([S2 verdict](../research/spikes/s2-schema.md)). The `decimal`, `money`, `media` and `list` field types aren't implemented yet.

### E03-04 Schema diff + expand-only classifier [SK]
**Description:** Diff the schema files against `object_types` (applied version + hash). Emit a migration plan classed as additive, backfill or destructive. Destructive is rejected in the MVP. Rename = add + backfill + alias. Drop = deprecate and hide.
**Acceptance criteria:**
- The E00-07 fixture matrix classifies 100% correctly.
- A destructive change returns a typed error with a "deprecate instead" hint.
- The migration file is written under `modules/<id>/migrations/` and committed.
**Test plan:** A table-driven test. A golden migration file.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** Backfill execution belongs to E10.

### E03-05 `cms codegen`: `site-types` Rust crate [SK]
**Description:** Generate `crates/site-types/` (structs with serde, field enums, query-builder helpers like `rsvp::event_id.eq(..)`) from all schemas. Committed output (PLAN §9).
**Acceptance criteria:**
- The generated crate compiles natively and for `wasm32-wasip2`.
- Codegen is deterministic (re-run produces no diff).
- The PLAN §8.3 guest snippet compiles against it.
**Test plan:** CI: codegen → `git diff --exit-code` → build both targets.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** Codec derive matches the E00-04 decision.

**Status:** done 2026-10-14 (`cms_schema::codegen`, `cms codegen --site <dir> --sdk <path>`). The crate depends on the real `cms-sdk` and re-exports `cms_sdk::types` as `sdk`; `examples/site-types` is byte-for-byte its output for the example schemas (test `examples_site_types_is_the_codegen_output`, the `git diff --exit-code` check). The snapshot test builds the generated crate natively and for wasm32-wasip2, runs a CBOR round trip and typed filters, and passes clippy `-D warnings` and rustfmt. In a site repo the builder regenerates `site-types/` from the checkout's schemas after `schema_propose` and before every sandbox run, so committed generated code always matches the schemas; the agent can't edit it. Core types (`core.*`) aren't emitted: `core.user` is `sdk::User`, other core references are untyped ids [I]. Site path `site-types/` rather than `crates/site-types/`.

### E03-06 `cms codegen`: TypeScript types for admin [M1]
**Description:** Emit TS types and field metadata (labels, widgets, rules) for the generated admin forms.
**Acceptance criteria:**
- The admin type-checks against the generated types.
- Adding a field changes the generated file deterministically.
**Test plan:** CI typecheck. A snapshot test.
**Priority:** P0 · **Effort:** 1 d · **Milestone:** M1
**Deferred from the skeleton** (PLAN open decision 6, resolved 2026-10-13): the skeleton admin reads the runtime schema JSON from the API.
**Assumptions:** —

**Status:** done 2026-10-14 (`cms_schema::admin`, `cms codegen-ts --out <file> [--site <dir>]`). [V] One function (`admin::describe`) now produces both the `GET /api/v1/types` document and the generated file, so they can't drift; field metadata gained `widget` (text, textarea for `max` > 300, select, checkbox, media, …), `rules`, `help` and `min`. The output has a `<Type>Fields` interface per type (value types as the REST API reads and writes them: ids as strings, terms as string arrays, rich text as `RichTextDoc`), a `TypeFields` map, `TypeId`, and `TYPES: TypeMeta[]`, sorted by id. [V] `admin/src/generated/types.ts` is the committed output for the core schemas; `DEFAULT_TYPES` in the admin store is that constant, and `admin/tests/generated.test.ts` type-checks the metadata against `TypeInfo`/`FieldDef` and sample records against the interfaces (`npm run typecheck`). [V] Rust tests (`crates/cms-schema/tests/admin_ts.rs`): the committed file equals the generator output (the `git diff --exit-code` check), an insta snapshot for core + the example events module, load-order independence, and adding a field adds exactly its interface line and metadata entry. [I] Site module types still reach the admin only at runtime through `GET /types` (one admin build serves every site); `codegen-ts --site` exists for a site that wants a typed client. Not done: the admin forms don't yet switch on `widget` beyond the textarea case (they still switch on `type`).

### E03-07 Typed query compiler [SK]
**Description:** A query AST (filters, sort, cursor pagination, projections, includes for refs) compiled to parameterised SQL via sea-query. No raw SQL anywhere in the public API.
**Acceptance criteria:**
- The ops eq, ne, lt, lte, gt, gte, in, contains, and `search` compile.
- Cursor pagination is stable under inserts.
- An injection fixture (`'; DROP`) is treated as a value.
- SQL is built with sqlx `QueryBuilder` (or an audited builder); sqlx 0.9 rejects dynamic SQL strings unless wrapped in `AssertSqlSafe`, which is allowed only inside the builder ([S3](../research/spikes/s3-agent.md)).
- Generated SQL table-qualifies every `ORDER BY` and `WHERE` column, and output aliases never shadow table columns ([S6](../research/spikes/s6-perf.md): an alias made the sort ignore its index, 0.16 → 22 ms).
**Test plan:** Unit tests on SQL snapshots. Integration tests on seeded data. A proptest of random ASTs → valid SQL [I].
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —

### E03-08 Permission predicates injected into queries [SK]
**Description:** Core injects predicates from the schema `permissions` (e.g. `public:published`) and the user's grants into every compiled query. Covers reads and writes.
**Acceptance criteria:**
- An anonymous user sees only published rows.
- An author sees only their own drafts.
- No API path returns rows the predicate excludes (route-level test).
**Test plan:** A role × status matrix test. A fuzz test that random queries never return forbidden rows [I].
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** E02-05 `can()` is available.

### E03-09 Object CRUD service with optimistic locking and audit [SK]
**Description:** Create, read, update and soft-delete through one service. `version` check (409 on mismatch). Each write records an `audit_log` entry. Generated declarative `rules` validation (e.g. `gte:starts_at`). An interceptor hook point for E08.
**Acceptance criteria:**
- A stale `expected_version` gets a 409.
- A rule violation gets a 422 with field errors.
- Every write produces 1 audit row with the actor.
**Test plan:** Integration tests. A rule-engine unit test.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —

### E03-10 Routes table and compiled radix lookup [SK]
**Description:** Routes are generated from schema `routes.public` and stored in `routes`. An in-memory radix trie is refreshed on `LISTEN/NOTIFY`. 404 handling.
**Acceptance criteria:**
- `/events/{slug}` resolves to the object.
- A slug change updates the route within 1 s across the node [I].
- An unknown path returns 404.
**Test plan:** Integration test with a NOTIFY round-trip. A lookup micro-bench (p99 ≤ 5 µs [I]).
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** The trie crate is `matchit` or our own [I].

### E03-11 Revisions and autosave
**Description:** Write `revisions (type, object_id, rev, data jsonb, author)` on each editorial save. Autosave goes to a per-user draft revision. Restore any revision.
**Acceptance criteria:**
- N saves give N revisions.
- Restore creates a new revision (it doesn't rewrite history).
- Autosave doesn't change the published row.
**Test plan:** Integration tests.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M1
**Assumptions:** Revision retention is unlimited in MVP [I].

**Status:** done 2026-10-14 ([content-features.md](../content-features.md)). [V] Every editorial save writes a revision; restore saves the old values as a new version and a new revision with `restored_from` (history isn't rewritten); autosave is a per-user draft revision and never touches the live row; authors can't restore or autosave other people's posts. Tests: `crates/cms-core/tests/content.rs` (`revisions_list_restore_and_autosave`, `authors_cant_restore_or_autosave_others_posts`). [I] Retention is unlimited.

### E03-12 Terms and taxonomies
**Description:** `terms` (hierarchical + flat) and `term_assignments`. `terms` field type. Core `core.category` and `core.tag` [I] taxonomies. Term meta via `ext jsonb`.
**Acceptance criteria:**
- Hierarchical parent cycles are rejected.
- Querying "posts in category X including children" works.
**Test plan:** Integration tests.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-14 ([content-features.md](../content-features.md#terms-e03-12-e04-08)). [V] Hierarchical and flat taxonomies (`core.category`, `core.tag`); a parent that is the term itself or a descendant is a 422; deleting a term moves its children up; public lists can include child terms (`PublicListQuery::term_children`). Tests: `crates/cms-core/tests/content.rs` `terms_update_delete_reject_cycles_and_include_children`, `crates/cms-theme/tests/render.rs` `category_archives_include_child_categories`.

### E03-13 Postgres FTS via `search` column
**Description:** Generated `tsvector` from `searchable` fields, a GIN index, and a `search` operator with ranking.
**Acceptance criteria:**
- A seeded 10k-article search returns ranked results with p95 ≤ 20 ms on the reference box [I].
- `EXPLAIN` shows a GIN index scan.
**Test plan:** Integration test plus the E15 query-plan gate.
**Priority:** P1 · **Effort:** 1 d · **Milestone:** M1
**Assumptions:** tantivy is post-MVP.

**Status:** done 2026-10-14 (`objects::rest`, the content API's `search`, `/search` in the default theme). The generated `search tsvector` + GIN index already existed (E03-03); this card adds ranking and public search. [V] `GET /api/v1/content/{type}?search=` (websearch syntax) returns best match first by `ts_rank_cd` over the weighted vector (title A over body B), each item with `search_rank`, keyset-paginated on `(rank, id)` with the rank carried as text so the cursor is exact; the tsquery is inlined (an immutable call the planner folds) rather than cross-joined, which is what makes the planner pick the GIN index. [V] `objects::rest::search_public` searches every publicly readable type with searchable fields in one `UNION ALL` query; `/search?q=` (and WordPress's `/?s=`) renders it through the new `content.search@1` declared query and `search-results` section in the default theme: labelled search form, results with type and date, pagination, "nothing matched" message, `noindex`; a theme without a `search` template falls back to its 404 layout. [V] Tests: `crates/cms-core/tests/search.rs` (ranking order, websearch exclusions, drafts hidden from visitors, rank-cursor walk, cross-type public search) and `crates/cms-theme/tests/search_page.rs` (page output, escaping of the echoed query, pagination). [V] 10k seeded articles: `EXPLAIN` of the exact generated SQL shows `Bitmap Index Scan` on `obj_core_article_search_idx` and no seq scan; for a term in 2,000 rows, the database time of the ranked 20-row query has p95 13.6 ms on this 4-core cloud VM (the test asserts ≤ 20 ms; the request in the debug build was 14.8 ms) [S: not the reference box]. [I] `/search` is reserved: a page with the path `/search` is shadowed by the search page. Not done: the admin list's `q` (in `objects/read.rs`, left alone for the parallel session) still filters without ranking and always uses the `simple` config; no snippets/highlighting (`ts_headline`); the E15 query-plan gate can call `rest::explain_list` once it exists.

### E03-14 Per-request query batching (dataloader)
**Description:** Batch declared queries and ref includes per request into 1–2 round-trips (§7 step 4).
**Acceptance criteria:**
- A 5-section page with 2 declared queries plus ref includes makes ≤ 2 SQL round-trips.
- No N+1 queries on list + ref include.
**Test plan:** An integration test counting queries via sqlx logging.
**Priority:** P0 · **Effort:** 1.5–2 d · **Milestone:** M1 (a basic version is in [SK] via E06-03)
**Assumptions:** —

**Status:** done 2026-10-16 (`objects::batch`, `cms_theme::queries::execute_all`). [V] A page's declared queries go as one statement per phase (`SELECT to_jsonb(ARRAY[(q1), …])`, list order kept with `ARRAY(SELECT … ORDER BY …)`): phase 1 lists, searches and menus, phase 2 every menu's targets or the fallback list. Test `cms-theme/tests/query_batch.rs` counts sqlx statements: 4 distinct queries incl. a 10-item menu over two types and a taxonomy take 2 round trips (no N+1), with results equal to running them singly; the home page request is 4 statements uncached. [I] There are no ref includes yet; menu targets are the include-like case covered. Shared edits: `objects/read.rs`, `objects/rest.rs`, `menus.rs` (builders extracted, `collect`/`build` public).
