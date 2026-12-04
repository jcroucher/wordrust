# S2 verdict: TOML schemas → DDL, expand-only classifier, codegen (E00-06, E00-07)

- **Date:** 2026-10-13.
- **Code:** [`spikes/s2-schema/`](../../../spikes/s2-schema/). It's throwaway, about 1,950 lines of Rust. `./run.sh test` reproduces everything below.
- **Stack:** Rust 1.98.0, toml 1.1.8 (with `preserve_order`), jsonschema 0.58.6, serde_json 1.0.154, insta 1.49.0, postgres 0.19.14, minicbor-serde 0.7.1.
- **Database:** PostgreSQL 17.11 on the local socket, in database `wordrust_spike_s2`. Each test uses its own schema.

## Verdict

**Pass.** The design in [data-model.md](../../data-model.md) works as specified, with five corrections (below). All of the following are automated, and 8 tests pass:
- A TOML schema file is validated by JSON Schema plus semantic checks.
- It generates per-type DDL that applies cleanly on Postgres 17.
- It diffs into expand-only migrations: the classifier gets 21 of 21 fixture cases right, and every allowed migration applies to a populated table.
- It generates a `site-types` crate that builds natively and for `wasm32-wasip2`.

## Criteria

| Card | Criterion | Result |
|---|---|---|
| E00-06 | JSON Schema for type TOML | Yes. `schema/cms-object-type.schema.json` (draft 2020-12) covers 16 field types: text, slug, richtext, int, bool, date, datetime, enum, email, url, uuid, ref, refs, user, terms, json. Each type allows only its own options (`additionalProperties: false` per type branch) |
| E00-06 | Loader with path-qualified errors | Yes, as `file: /json/pointer: message`. Six invalid-schema cases are tested. Examples: `x.toml: /fields/when/type: "datetimez" is not one of "text", "slug" or 14 other candidates`; `events/a.toml: /fields/venue/to: unknown type \`events.nope\``; `x.toml: /fields/ends/rules/0: rule \`gte:start\` names unknown field \`start\`` |
| E00-06 | DDL generator: system columns, scalars, FKs, join tables, generated `search tsvector`, `ext jsonb` | Yes. Insta snapshots for `events.event`, `events.venue`, `events.rsvp` (record class) and `core.tag` (taxonomy) |
| E00-06 | The PLAN §6.1 `events.event` DDL applies cleanly on Postgres 17 | Yes, together with `events.venue`, `events.rsvp` and `core.tag`. The test also checks that Postgres enforces all 8 declared constraints: the `gte` rule, `min`, `max`, the slug pattern, enum options, URL schemes, `on_delete = restrict`, and `UNIQUE (locale, slug)`. Full-text search over the generated `search` column returns the row |
| E00-07 | Diff v1 → v2 plus classifier over the fixture matrix (add field, add index, rename, change type, drop, add FK) | **21 of 21 cases classified as expected.** The six required cases plus 15 more: required with and without a default, composite index, rename without `renamed_from`, deprecate, `on_delete` change, widen and narrow, make required and optional, add unique, pii, terms, json, class change |
| E00-07 | Destructive changes rejected | Yes. Every destructive change carries a reason naming the expand-only alternative. Example: "fields are never removed in the MVP; set `deprecated = true, hidden = true` on `ends_at` instead" |
| E00-07 | Generated crate compiles natively and for `wasm32-wasip2` | Yes. Its CBOR round-trip and typed-filter test passes natively, and `clippy -D warnings` is clean. Cold builds: native test 23.2 s, wasm build 19.4 s, clippy 8.0 s. Warm builds: 1.1 s, 0.3 s and 0.8 s |
| extra | Each allowed migration applies to a populated table | Yes. All 15 non-destructive cases run against a 500-row `obj_events_event`. The rename's batched, resumable backfill copied all 500 rows |

## Findings that change the docs

1. **The documented JSON Schema rejects PLAN §6.1's own example.** `indexes` and `unique` items reference `fieldName`, which excludes system columns, yet the example indexes `["starts_at", "status"]`. Fix: add an `indexColumn` definition, i.e. `fieldName` or one of `status`, `locale`, `created_at`, `updated_at`, `published_at`, `author_id`.
2. **Uniqueness on soft-delete types must be a partial unique index.** data-model §5.3 gives `obj_events_rsvp` a plain `UNIQUE (event_id, user_id)` alongside `deleted_at`. With that, a cancelled (soft-deleted) RSVP blocks the same user from RSVPing again. The spike generates `CREATE UNIQUE INDEX … WHERE deleted_at IS NULL` for every unique on a soft-delete type, and the test re-RSVPs after a soft delete.
3. **Migrations need four phases, not two.** PLAN §6.3 and data-model §12.3 have transactional steps plus `CONCURRENTLY` steps. "Add unique on an existing field" is `CREATE UNIQUE INDEX CONCURRENTLY` followed by `ADD CONSTRAINT … UNIQUE USING INDEX`, and the second step must run after the first. The spike first ran it in the opening transaction, and it failed. The phases are now:
   1. `Tx`: one transaction
   2. `Concurrent`: each step alone
   3. `Post`: one transaction
   4. `Backfill`: batched jobs

   `migration_runs.kind` needs a matching value [I].
4. **Slugs with `from` are `NOT NULL`, and codegen must agree.** data-model §5.2 shows `slug text NOT NULL`, but the §3.1 field isn't `required`. The rule is: a `slug` with `from` is filled by core on create, so it's `NOT NULL` in the DDL and a non-`Option` in `site-types`. The spike's first draft generated `Option<Slug>` over a `NOT NULL` column.
5. **JSON Schema `not` gives unreadable errors.** Errors for the reserved-name list and the record-only keys (`routes`, `revisions`, `taxonomy`) dump the schema fragment, e.g. `{"enum":[…]} is not allowed for "status"`. Those two checks move to the loader's semantic checks, which give plain messages such as "`status` is a system column; choose another field name". Keep `not` out of the shipped schema.

## Smaller findings and decisions [I]

- **Field order.** `toml` sorts keys unless the `preserve_order` feature is on. Field order drives column order and the default search weight, so the feature is required.
- **Taxonomy syntax.** A schema with `taxonomy = { hierarchical = bool }` becomes a row in `taxonomies` and gets **no** `obj_` table. `terms` fields must point at such a type, and `ref` fields must not (both checked). This resolves data-model §14's taxonomy-syntax item for the MVP.
- **sea-query isn't used.** The DDL needs named `CHECK` constraints, a stored generated `tsvector`, `COMMENT ON`, partial unique indexes and `NOT VALID` / `VALIDATE` pairs, and it has to read like reviewed SQL in a change request. Hand-written generation took about 400 lines. sea-query 1.0.2 may still suit the *query* compiler (E03-07); that wasn't evaluated here.
- **Search.** `to_tsvector('simple'::regconfig, …)` keeps the generated column immutable. Rich-text fields contribute only through core-maintained `search_text`. Changing a field's `searchable` flag is classed destructive in the spike, because a generated column can't be altered in place. The proper fix is add new column → swap → deprecate. That's a classifier rule to add, and it's still open.
- **Redundant index.** On `events.rsvp`, the `(event_id, user_id)` unique index already serves `event_id` lookups, so the extra FK index on `event_id` is redundant. The generator should skip an FK index when a unique or composite index starts with that column.
- **Add FK.** For a new `ref` field the column is added first, then the FK as `NOT VALID`, then `VALIDATE`, then the index `CONCURRENTLY`. This avoids a long `SHARE ROW EXCLUSIVE` lock on the referenced table.
- **Widening a bound** adds the new `CHECK` (`NOT VALID` + `VALIDATE`), then drops the old one. Dropping a `CHECK` relaxes rather than destroys, so it's allowed in an expand migration.
- **Codegen.** `cms-sdk` doesn't exist yet, so the generated crate carries an `sdk` stand-in: `Ref<T>`, `Field<T, V>`, `Status`, and the CBOR codec. Typed filters (`event::starts_at.gte(..)`) type-check. `DateTime` is Unix milliseconds, a placeholder until E09-08 decides.

## Open

- **Trashed editorial rows keep their slug.** `UNIQUE (locale, slug)` then blocks reusing it. WordPress renames trashed slugs to `__trashed`. Decide between the same approach and a partial unique index that excludes `status = 'trash'`.
- **Changing `searchable`.** The migration rule (rebuild the generated column) is still to be written.
- **Fields the spike didn't implement** (data-model §3.3): `decimal`, `money`, `media`, `list`. They need DDL and codegen in E03-03 and E03-05.
- **Semantic checks deferred to E03-02:** monotonic `version` against the content hash, and the namespace matching the owning module's `provides.object_types`.
- **Dual-write vs a trigger for renames** on multi-node deployments with mixed releases (data-model §14). Not exercised.
