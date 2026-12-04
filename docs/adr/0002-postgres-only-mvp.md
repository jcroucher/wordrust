# ADR-002: Postgres only for the MVP

- **Status:** Accepted, 2026-10-13
- **Related:** [PLAN §1 C12](../PLAN.md), [ADR-003](0003-hybrid-per-type-tables.md), [ADR-009](0009-releases.md)

## Context

The brief asks for SQLite **and** Postgres from day one. Supporting two databases doubles the work on the DDL generator, the query compiler, the migration classifier and CI, and the developer is working solo. The performance priorities (high traffic, dynamic pages, [PLAN §7](../PLAN.md)) and the release model (expand-only migrations, journalled steps, crash recovery) rely on database features that SQLite lacks or implements differently.

## Decision

**PostgreSQL 17/18 only for the MVP**, accessed through sqlx 0.9.0 [V]. SQLite stays a post-MVP option for tiny installs, again through sqlx (M10).

Postgres features we depend on:

- **Transactional DDL.** A migration applies or rolls back as a whole (§6.3).
- **JSONB/GIN** for the `ext jsonb` long tail.
- **FTS** through generated `tsvector` columns (tantivy later).
- **`SKIP LOCKED`** for our own job queue (~150 lines).
- **`LISTEN/NOTIFY`** for cache and registry invalidation.
- **Read replicas** for scale-out.

## Options considered

| Option | Verdict |
|---|---|
| **Postgres only** | **Chosen** |
| SQLite + Postgres from day one | Rejected for the MVP: two dialects in codegen, migrations and CI; SQLite has no `SKIP LOCKED` or `LISTEN/NOTIFY` equivalent [I] |
| SQLite only | Rejected: weaker write concurrency for the high-traffic goals [I]; no replicas |

## Consequences

**Positive**

- One SQL dialect for the DDL generator, the query compiler and the `EXPLAIN` query-plan gate.
- Cache invalidation and the job queue run on the database we already have, with no Valkey needed on a single node.

**Negative**

- The `lite` install still needs a Postgres process. Footprint target: 1 GB [I].
- No single-file "download and run" database. EmDash supports D1, SQLite, Turso and Postgres [V], so it covers tiny installs better.

**Mitigations**

- Compose ships Postgres pinned to one major version. Major upgrades go through `cms upgrade --postgres` (ADR-013).
- The data layer goes through sqlx and a small query builder (`sea-query` [I]), which keeps a later SQLite port possible.

## Verification / revisit triggers

- The S6 baseline shows the `lite` install over its 1 GB target.
- There is clear user demand for tiny or edge installs. Revisit SQLite in M10, with Litestream as a reference point [V].

## References

- [research/rust-ecosystem.md](../research/rust-ecosystem.md): sqlx, job queues
- [research/competitors.md](../research/competitors.md): EmDash database support, Litestream
- sqlx: https://crates.io/api/v1/crates/sqlx
