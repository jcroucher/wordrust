# ADR-003: Hybrid data model with generated per-type tables

- **Status:** Accepted, 2026-10-13
- **Related:** [PLAN §1 C9](../PLAN.md), [PLAN §6](../PLAN.md), [ADR-002](0002-postgres-only-mvp.md), [ADR-009](0009-releases.md)

## Context

WordPress stores everything in one overloaded `wp_posts` table: revisions, menus, templates, global styles, fonts, changesets and the oEmbed cache. Fields go in EAV meta tables (`meta_value longtext` with only a `meta_key(191)` prefix index), often as PHP-serialized arrays [V]. The brief suggests a generic objects table. Both approaches lose typed columns, foreign keys and real indexes. Those are what business records (orders, bookings) and uncached query performance depend on. EmDash, the closest competitor, also gives each collection a real SQL table [V].

## Decision

Each object type is defined in **TOML in Git** (data, not code) and validated against a JSON Schema. `cms codegen` turns it into:

- **one Postgres table per type** (`obj_<module>_<type>`): `id uuid` (v7); status, locale and translation group; timestamps; `version int` for optimistic locking; a generated `search tsvector`; one column per scalar field; FK columns; generated join tables for many-to-many
- an **`ext jsonb`** column for the long tail
- a `site-types` Rust crate for guests, and TypeScript types for the admin

**Shared system tables** cover cross-type concerns: `revisions`, `audit_log`, `routes`, `terms`, `media`, `users`, `jobs`, `event_outbox`, `releases`, `migration_runs`, `change_requests`, `secrets` and others ([PLAN §6.2](../PLAN.md)).

There are three classes of data:

- **Editorial content:** workflow, revisions, routes.
- **Business records:** no publish workflow; append-only audit, strict FKs, idempotency keys, PII flags.
- **System configuration:** Git for schemas and code; the DB for environment settings and encrypted secrets.

**Schema evolution is expand-only in the MVP.** Changes are classified as additive, backfill (a resumable job) or destructive (not allowed). A rename is add + backfill + alias. A drop is deprecate and hide. So code rollback never requires DB rollback.

The typed query API compiles to parameterised SQL, has permission predicates injected by core, and is batched per request.

## Options considered

| Option | Verdict |
|---|---|
| **Generated per-type tables + jsonb tail + shared system tables** | **Chosen** |
| Generic `objects` table + EAV / jsonb | Rejected: no real FKs or constraints, weak indexing, repeats the WordPress meta problem |
| Pure jsonb document per type | Rejected: weaker constraints and planner statistics for business records [I] |

## Consequences

**Positive**

- Real constraints and indexes, generated from the schema.
- The CI query-plan gate (`EXPLAIN`, no sequential scans on large tables) has something to enforce.
- Business records are first-class objects.
- Simple features need no code: TOML schema → admin CRUD → template (C16).

**Negative**

- Runtime DDL. Every schema change is a migration that must be classified, dry-run and journalled.
- Dynamic SQL over generated tables needs a query builder.
- Physical cleanup of dropped fields is deferred and manual.

**Mitigations**

- Transactional DDL (ADR-002). `CREATE INDEX CONCURRENTLY` runs outside the transaction.
- Every migration dry-runs against preview data. Steps are journalled in `migration_runs`, and the deployer resumes or rolls back at startup.
- Cleanup is an admin action. It is allowed only when no release in the rollback window references the field, and it takes a snapshot first.

## Verification / revisit triggers

- Spike S2: TOML schema → DDL + expand-only classifier + codegen.
- M2: a killed backfill resumes.
- Revisit if the classifier can't express the common renames and type changes without destructive steps.

## References

- [PLAN §6](../PLAN.md)
- [research/wordpress-audit.md](../research/wordpress-audit.md): `schema.php`, EAV meta, the capability map
- [research/competitors.md](../research/competitors.md): EmDash per-collection tables
- WordPress source: https://github.com/WordPress/wordpress-develop
