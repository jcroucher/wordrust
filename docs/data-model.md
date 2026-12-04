# Data model

> Expands [PLAN §6](PLAN.md#6-data-architecture), ADR-002 (Postgres only) and ADR-003 (hybrid per-type tables). ADR index: [adr/README.md](adr/README.md).
>
> Evidence tags follow the plan: **[V]** verified against a primary source, **[S]** secondary source, **[I]** inference or detail added here that a spike (mostly **S2**) must confirm. Anything not in PLAN.md is tagged **[I]**.

Related: [extension-api.md](extension-api.md) (how modules read and write objects), [module-theme-formats.md](module-theme-formats.md) (where schema files live), [security/threat-model.md](security/threat-model.md) (permission predicates, PII), [research/wordpress-audit.md](research/wordpress-audit.md) §3–4 (what we are replacing).

---

## 1. Why this design

WordPress keeps almost everything in one overloaded `wp_posts` table plus EAV meta tables. `meta_value` is untyped `longtext` with only a `meta_key(191)` prefix index, so querying by value needs full scans and casts, and `meta_query` becomes a chain of self-JOINs. Types, taxonomies and meta exist only at runtime (`register_post_type`, `register_meta`), so a deactivated plugin leaves orphaned rows [V, [wordpress-audit §3](research/wordpress-audit.md#3-data-model-srcwp-adminincludesschemaphp-v)].

Our model (C9, ADR-003):

- Object types are **declared data** (TOML in Git), validated against a JSON Schema.
- Each type gets a **generated table** with real columns, FKs, constraints and indexes.
- A `jsonb` tail (`ext`) holds the long tail (imported meta that has no field yet, `json` fields).
- **Shared system tables** hold cross-cutting concerns: revisions, routes, terms, audit, jobs, releases.
- Migrations are **expand-only** in the MVP, so a code rollback never needs a DB rollback.

---

## 2. Three classes of data

Every object type declares `class`. The class decides which system columns, workflows and tables the type gets.

| | `editorial` | `record` (business records) | system configuration |
|---|---|---|---|
| Examples | article, page, event, venue, product description | order, booking, RSVP, form submission, customer | schemas, modules, themes, templates, tokens, enabled modules, roles; env settings, secrets |
| Declared as | `class = "editorial"` | `class = "record"` [I: the literal value; PLAN calls the class "business records"] | not an object type |
| Lives in | `obj_<ns>_<name>` table | `obj_<ns>_<name>` table | **Git** (`site/`) for code-like config; **DB** (`settings`, `secrets`) for environment settings and encrypted secrets |
| Publish workflow | statuses `draft`, `scheduled`, `published`, `archived`, `trash` | none | release lifecycle (ADR-009) |
| History | `revisions` (full snapshots), autosave, preview tokens | append-only `audit_log` with field diffs | Git history |
| Localisation | `locale` + `translation_group` | no (records are locale-neutral; a `locale` field may be declared as plain data [I]) | `site.toml` locales |
| Routes | optional `routes.public` pattern | none by default (records are not public pages) [I] | — |
| Integrity | FKs, `unique`, `rules` | **strict** FKs and constraints, `idempotency_key`, `soft_delete`, `retention`, `pii` flags | JSON Schema validation, signed releases |
| Deleted how | `trash` status, then purge | per-type soft delete (`deleted_at`) or hard delete; `retention` drives purge [I mechanics] | Git revert |

Rules [I, consistent with PLAN §6]:

- A `record` type cannot declare `routes`, `status` workflow or revisions. Use a `query` plus a section to display records.
- An `editorial` type may declare `pii` fields (author email on a submission-like page is rare but possible). PII rules apply equally to both classes.
- System configuration is never edited through the object engine. It changes by commit + release (Git side) or by an admin settings action that is audited (DB side).

---

## 3. Schema file format (TOML)

Schema files live in `schemas/*.toml` (site-level types) or `modules/<id>/schemas/*.toml` (module-owned types). One type per file. File name = `<name>.toml`, and `id` must equal `<namespace>.<name>` where namespace is the module id (or `site` for site-level types [I]).

### 3.1 Full example

```toml
# modules/events/schemas/event.toml
id = "events.event"
version = 3                      # bump on every change; builder enforces monotonic increase [I]
class = "editorial"
label = { one = "Event", many = "Events" }
description = "A public event with a venue and capacity."   # [I] shown in admin + registry
permissions = { read = "public:published", write = "events.manage" }
routes = { public = "/events/{slug}" }
indexes = [["starts_at", "status"]]

[fields]
title     = { type = "text", required = true, max = 200, searchable = true }
slug      = { type = "slug", from = "title", unique = true }
starts_at = { type = "datetime", required = true, index = true }
ends_at   = { type = "datetime", rules = ["gte:starts_at"] }
venue     = { type = "ref", to = "events.venue", on_delete = "restrict" }
capacity  = { type = "int", min = 0, pii = false }
body      = { type = "richtext" }
tags      = { type = "terms", taxonomy = "core.tag" }
extra     = { type = "json" }   # stored in the jsonb tail

[admin]                          # [I] presentation hints for generated CRUD
list_columns = ["title", "starts_at", "venue", "status"]
groups = [
  { label = "When", fields = ["starts_at", "ends_at"] },
  { label = "Where", fields = ["venue", "capacity"] },
]
```

The `[fields]` block through `extra` is verbatim from PLAN §6.1. `description` and `[admin]` are [I] (PLAN §8.4 maps `add_meta_box` to "schema field groups", which `[admin].groups` implements).

### 3.2 Top-level keys

| Key | Type | Required | Meaning |
|---|---|---|---|
| `id` | string `ns.name`, `[a-z][a-z0-9_]*` segments | yes | Stable type id. Never changes. Table name derives from it: `events.event` → `obj_events_event`. |
| `version` | int ≥ 1 | yes | Schema version. Compared with `object_types.version` to detect drift. |
| `class` | `"editorial"` \| `"record"` | yes | §2. |
| `label` | `{ one, many }` | yes | Admin labels. Localisable via theme/module `locales/` [I]. |
| `description` | string | no [I] | Registry and admin help text. |
| `permissions` | table | yes | §7. |
| `routes` | table | no (editorial only) | §3.6. |
| `indexes` | array of arrays of field names | no | Composite btree indexes, §10. |
| `unique` | array of arrays | no [I] | Composite unique constraints. Single-field uniqueness uses the field option. |
| `retention` | table | no (record only) | `{ keep = "7y", then = "purge" \| "anonymise" }` [I]. |
| `soft_delete` | bool | no (record only, default `true` [I]) | Adds `deleted_at`; deletes become updates. |
| `idempotency` | bool | no (record only, default `true` [I]) | Adds `idempotency_key text UNIQUE`. |
| `revisions` | table | no (editorial only) | `{ keep = 50 }` [I]. Default from site settings. |
| `search` | table | no | `{ config = "simple" \| "english" \| … }` Postgres text-search config [I]. |
| `admin` | table | no [I] | `list_columns`, `groups`, `default_sort`, `hidden` (hide the type from nav). |
| `aliases` | table | no | Field rename aliases, written by the builder during a rename (§13.2). Not hand-edited [I]. |
| `deprecated` | bool \| string | no | Deprecates the whole type (hidden from admin, writes refused, reads allowed) [I]. |

### 3.3 Field types

Every field is `name = { type = "...", ...options }`. Field names are `[a-z][a-z0-9_]*`, ≤ 48 chars [I], and must not collide with system columns (§4.1).

PLAN §6.1 names `text`, `slug`, `datetime`, `ref`, `int`, `richtext`, `terms`, `json`. The others below are [I] (needed for WordPress/ACF parity and commerce) and are confirmed in S2.

| `type` | Postgres column | Type-specific options | Notes |
|---|---|---|---|
| `text` | `text` + `CHECK (char_length(col) <= max)` | `max` (default 255 [I]), `min`, `multiline` (admin textarea) [I], `pattern` | Single-line by default. |
| `slug` | `text` | `from` (source field), `unique` (scoped to `locale`) | Lowercase, `[a-z0-9-]`, auto-generated from `from` on create; editable; changes create a 301 in `routes` [I]. |
| `richtext` | `jsonb` (Tiptap/ProseMirror AST) | `marks`, `nodes` (allow-lists) [I], `max_bytes` [I] | Rendered by `cms-richtext`; HTML cached per field + version (cache tier 3, [PLAN §7](PLAN.md#7-performance-architecture-high-traffic-and-dynamic-pages)). |
| `int` | `integer` (or `bigint` when `big = true` [I]) | `min`, `max` | |
| `decimal` [I] | `numeric(p,s)` | `precision`, `scale`, `min`, `max` | |
| `money` [I] | `bigint` minor units + `text` currency column `<name>_currency` | `currency` (fixed ISO 4217) or `currency_field` | Integer minor units ([PLAN §12.5](PLAN.md#125-commerce-m9)). Never float. |
| `bool` [I] | `boolean NOT NULL DEFAULT false` | `default` | |
| `date` [I] | `date` | `min`, `max` | |
| `datetime` | `timestamptz` | `min`, `max`, `default = "now"` [I] | Always stored UTC. Display tz from site settings. |
| `enum` [I] | `text` + `CHECK (col IN (...))` | `options = ["a","b"]` or `[{ value, label }]` | Adding an option is additive; removing one is deprecate-only (§12). |
| `email` [I] | `text` (or `citext` if `unique`) | `unique` | Validated; usually `pii = true`. |
| `url` [I] | `text` | `schemes = ["https"]` | Validated, ≤ 2048. |
| `uuid` [I] | `uuid` | — | For external ids. |
| `ref` | `uuid` FK column `<name>_id` | `to` (type id), `on_delete = "restrict" \| "cascade" \| "set_null"`, `required` | Real FK. Indexed automatically. Cross-class refs allowed (record → editorial), §6. |
| `refs` [I] | generated join table `rel_<type>__<field>` | `to`, `ordered` (adds `position`), `max` | m:n, §6.2. |
| `media` [I] | `uuid` FK → `media(id)` | `accept = ["image/*"]`, `on_delete = "set_null"` | Sugar for `ref` to the media table. `multiple = true` → join table. |
| `terms` | none on the type table; rows in `term_assignments` | `taxonomy` (type id of a taxonomy), `max` [I] | §6.3. |
| `json` | key in `ext jsonb` | `schema` (inline JSON Schema) [I] | "Stored in the jsonb tail." Not indexed unless declared (§10). |
| `list` [I] | key in `ext jsonb` | `item = { …field def… }`, `max` | Repeater (ACF repeaters import here). Items validated against `item`. Promote to a child `record` type when it needs querying. |
| `user` [I] | `uuid` FK → `users(id)` | `on_delete` | Sugar for `ref` to users. |

### 3.4 Common field options

| Option | Applies to | Effect |
|---|---|---|
| `required` | all | `NOT NULL` (for new columns, see §12 on safe `NOT NULL`). For `terms`/`refs`: at least one row (app-level). |
| `default` | scalars | Column `DEFAULT`; constant only (volatile defaults → backfill job) [I]. |
| `unique` | scalars | `UNIQUE (locale, col)` for editorial, `UNIQUE (col)` for record [I]. |
| `index` | scalars, `ref` | btree index on the column. |
| `searchable` | `text`, `richtext`, `enum` | Contributes to the generated `search tsvector` (§10.2). `weight = "A".."D"` [I]. |
| `min`, `max` | numeric, text, list | `CHECK` constraints where expressible; always app-validated. |
| `rules` | all | Declarative cross-field rules, §3.5. |
| `pii` | all | `true` marks personal data: masked in previews, excluded from LLM context, included in privacy export/erase, redacted in logs and audit diffs ([PLAN §11](PLAN.md#11-security-architecture-and-threat-model-docssecuritythreat-modelmd)). Default `false`; `email` and `user` fields default to `true` [I]. |
| `label`, `help` | all | Admin UI text [I]. |
| `read`, `write` | all | Field-level permission override [I], §7.3. |
| `hidden` | all | Not shown in admin; still readable by code [I]. Used by deprecation. |
| `deprecated` | all | Deprecate-and-hide, §13.3. |
| `translatable` | editorial fields | `false` → value is shared across a translation group (copied on write) [I]. Default `true`. |

### 3.5 `rules` grammar [I]

`rules` is a list of strings `name[:arg[,arg…]]`. Rules compile to a `CHECK` constraint when the expression is row-local and immutable, and are always also checked by the core validator, which returns a typed field error (`validation_failed`, `{field, rule}`).

| Rule | Example | Compiles to CHECK? |
|---|---|---|
| `gte:<field>` / `gt:` / `lte:` / `lt:` | `gte:starts_at` | yes: `ends_at IS NULL OR ends_at >= starts_at` |
| `ne:<field>` | `ne:billing_email` | yes |
| `regex:<pattern>` | `regex:^[A-Z]{3}$` | yes (`~`) |
| `required_if:<field>=<value>` | `required_if:kind=paid` | yes |
| `required_with:<field>` | `required_with:ends_at` | yes |
| `in:<a>,<b>` | `in:small,large` | yes (prefer `enum`) |
| `future` / `past` | `future` | no (time-dependent), app-only |
| `unique_with:<field>` | `unique_with:venue` | becomes a composite `UNIQUE` |
| `exists_where:<query>` | — | **not supported**; use an interceptor ([extension-api.md §2.2](extension-api.md#22-interceptor)) |

Complex validation (anything needing a query, an external call or business logic) goes in a `content.before-save@1` or type-specific interceptor (PLAN §6.1).

### 3.6 Routes

```toml
routes = { public = "/events/{slug}", archive = "/events" }   # archive is [I]
```

- Placeholders: any `slug`, `text` or `datetime`-part field: `{slug}`, `{starts_at:yyyy}/{starts_at:mm}` [I].
- On publish (and on slug change) core writes `routes` rows: `(path, locale, target_type, target_id, kind = 'object', status_code = 200)`. The old path gets `kind = 'redirect'`, `status_code = 301` [I].
- Locale prefixing (`/fr/...`) comes from `site.toml` locales [I].
- The in-memory radix trie is rebuilt from `routes` on `NOTIFY` (PLAN §7).
- WordPress permalink structures import as route patterns plus explicit 301 rows ([PLAN §12.1](PLAN.md#121-site-migration-pipeline)).

### 3.7 `pii` and `class` summary

- `class` is immutable after first apply. Changing it is a new type plus a backfill [I].
- `pii` can be turned on at any time (additive). Turning it off requires approval with step-up, because it widens LLM exposure [I; consistent with the §10.7 "always human" column for permissions].

---

## 4. JSON Schema for schema files (outline)

The loader parses TOML, converts to JSON and validates against `schemas/cms-object-type.schema.json` (shipped with core, versioned with the contract) [I file name]. Outline (draft 2020-12):

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://cms.example/schema/object-type/1.json",
  "type": "object",
  "required": ["id", "version", "class", "label", "permissions", "fields"],
  "additionalProperties": false,
  "properties": {
    "id":      { "type": "string", "pattern": "^[a-z][a-z0-9_]*\\.[a-z][a-z0-9_]*$" },
    "version": { "type": "integer", "minimum": 1 },
    "class":   { "enum": ["editorial", "record"] },
    "label":   { "type": "object", "required": ["one", "many"],
                 "properties": { "one": {"type": "string"}, "many": {"type": "string"} } },
    "description": { "type": "string", "maxLength": 500 },
    "permissions": { "$ref": "#/$defs/permissions" },
    "routes":  { "type": "object", "additionalProperties": { "type": "string", "pattern": "^/" } },
    "indexes": { "type": "array", "items": { "type": "array", "items": { "$ref": "#/$defs/indexColumn" }, "minItems": 1 } },
    "unique":  { "$ref": "#/properties/indexes" },
    "retention":   { "type": "object", "properties": { "keep": {"type":"string","pattern":"^[0-9]+[dmy]$"}, "then": {"enum":["purge","anonymise"]} } },
    "soft_delete": { "type": "boolean" },
    "idempotency": { "type": "boolean" },
    "revisions":   { "type": "object", "properties": { "keep": { "type": "integer", "minimum": 0 } } },
    "search":  { "type": "object", "properties": { "config": { "type": "string" } } },
    "taxonomy": { "type": "object", "additionalProperties": false, "properties": { "hierarchical": { "type": "boolean" } } },
    "admin":   { "type": "object" },
    "aliases": { "type": "object", "additionalProperties": { "$ref": "#/$defs/fieldName" } },
    "deprecated": { "type": ["boolean", "string"] },
    "fields":  { "type": "object", "minProperties": 1,
                 "propertyNames": { "$ref": "#/$defs/fieldName" },
                 "additionalProperties": { "$ref": "#/$defs/field" } }
  },
  "$defs": {
    "fieldName": { "type": "string", "pattern": "^[a-z][a-z0-9_]{0,47}$" },
    "indexColumn": { "anyOf": [ { "$ref": "#/$defs/fieldName" },
                                { "enum": ["status","locale","created_at","updated_at","published_at","author_id"] } ] },
    "permissions": { "type": "object", "required": ["read", "write"],
                     "properties": { "read": {"type":"string"}, "write": {"type":"string"}, "create": {"type":"string"},
                                     "update": {"type":"string"}, "delete": {"type":"string"}, "publish": {"type":"string"} } },
    "common": { "type": "object", "properties": {
        "required": {"type":"boolean"}, "unique": {"type":"boolean"}, "index": {"type":"boolean"},
        "searchable": {"type":"boolean"}, "pii": {"type":"boolean"}, "hidden": {"type":"boolean"},
        "deprecated": {"type":["boolean","string"]}, "label": {"type":"string"}, "help": {"type":"string"},
        "rules": { "type": "array", "items": { "type": "string", "pattern": "^[a-z_]+(:.+)?$" } },
        "read": {"type":"string"}, "write": {"type":"string"}, "translatable": {"type":"boolean"} } },
    "field": { "type": "object", "required": ["type"], "oneOf": [
        { "allOf": [ { "$ref": "#/$defs/common" }, { "properties": { "type": {"const":"text"},
            "max": {"type":"integer","minimum":1,"maximum":65535}, "min": {"type":"integer"}, "multiline": {"type":"boolean"}, "pattern": {"type":"string"} } } ] },
        { "allOf": [ { "$ref": "#/$defs/common" }, { "properties": { "type": {"const":"slug"}, "from": { "$ref": "#/$defs/fieldName" } } } ] },
        { "allOf": [ { "$ref": "#/$defs/common" }, { "properties": { "type": {"const":"ref"},
            "to": { "type":"string" }, "on_delete": { "enum": ["restrict","cascade","set_null"] } }, "required": ["to"] } ] },
        { "allOf": [ { "$ref": "#/$defs/common" }, { "properties": { "type": {"const":"terms"}, "taxonomy": {"type":"string"} }, "required": ["taxonomy"] } ] },
        { "allOf": [ { "$ref": "#/$defs/common" }, { "properties": { "type": {"const":"enum"},
            "options": { "type": "array", "minItems": 1 } }, "required": ["options"] } ] },
        { "$comment": "…one branch per type in §3.3: richtext, int, decimal, money, bool, date, datetime, email, url, uuid, refs, media, json, list, user" }
    ] }
  }
}
```

Semantic checks the JSON Schema cannot express, or expresses badly, run in the loader [I]:

- A field name is not a system column (`id`, `status`, `locale`, `translation_group`, `author_id`, `created_at`, `updated_at`, `published_at`, `version`, `search`, `search_text`, `ext`, `deleted_at`, `idempotency_key`).
- `routes`, `revisions` and `taxonomy` appear only on editorial types.
- Both checks were a JSON Schema `not` clause. `not` gives unreadable errors (it dumps the schema fragment), so the loader does them and gives plain messages instead [V S2].
- `ref.to` / `refs.to` / `terms.taxonomy` resolve to a known type (across modules, respecting `requires`).
- `slug.from`, `rules` field arguments and `routes` placeholders name existing fields. `indexes` and `unique` entries name existing fields or an allowed system column (`indexColumn`).
- `version` increased by exactly one if the content hash changed (§12).
- The type id namespace equals the owning module id (or `site`).
- The owning module's `provides.object_types` lists the type ([extension-api.md §5](extension-api.md#5-moduletoml-manifest-reference)).

---

## 5. Physical model (Postgres)

### 5.1 System columns

| Column | editorial | record | Notes |
|---|---|---|---|
| `id uuid PRIMARY KEY` | ✓ | ✓ | UUIDv7, generated by core (time-ordered, index-friendly). |
| `status text` | ✓ | — | `draft \| scheduled \| published \| archived \| trash`. |
| `locale text` | ✓ | — | BCP 47 tag from `site.toml`. |
| `translation_group uuid` | ✓ | — | Same value across translations; defaults to `id`. |
| `author_id uuid` | ✓ | ✓ [I: "created_by" semantics for records] | FK → `users(id) ON DELETE SET NULL`. |
| `created_at`, `updated_at timestamptz` | ✓ | ✓ | |
| `published_at timestamptz` | ✓ | — | For `scheduled`, the future publish time; the scheduler job flips status [I]. |
| `version int` | ✓ | ✓ | Optimistic lock: every update sends `expected-version` and does `WHERE version = $n`, then `version + 1`. A mismatch returns `conflict`. |
| `search tsvector` | if any field `searchable` | if any field `searchable` | Generated, §10.2. |
| `search_text text` [I] | as above | as above | Core-maintained plain text of `richtext` searchable fields (AST text nodes only). |
| `ext jsonb` | ✓ | ✓ | Long tail + `json`/`list` fields. `NOT NULL DEFAULT '{}'`. |
| `deleted_at timestamptz` | — | if `soft_delete` | |
| `idempotency_key text UNIQUE` | — | if `idempotency` | |

### 5.2 DDL example: `events.event`

Generated by `cms-migrate` from the schema in §3.1 [I exact output; S2 confirms]:

```sql
-- migration: modules/events/migrations/0003_event_v3.sql  (class: additive)
CREATE TABLE obj_events_event (
  id                 uuid        PRIMARY KEY,
  status             text        NOT NULL DEFAULT 'draft'
                     CHECK (status IN ('draft','scheduled','published','archived','trash')),
  locale             text        NOT NULL DEFAULT 'en',
  translation_group  uuid        NOT NULL,
  author_id          uuid        REFERENCES users(id) ON DELETE SET NULL,
  created_at         timestamptz NOT NULL DEFAULT now(),
  updated_at         timestamptz NOT NULL DEFAULT now(),
  published_at       timestamptz,
  version            integer     NOT NULL DEFAULT 1,

  -- fields
  title              text        NOT NULL CHECK (char_length(title) <= 200),
  slug               text        NOT NULL CHECK (slug ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
  starts_at          timestamptz NOT NULL,
  ends_at            timestamptz,
  venue_id           uuid        REFERENCES obj_events_venue(id) ON DELETE RESTRICT,
  capacity           integer     CHECK (capacity >= 0),
  body               jsonb,
  -- tags: rows in term_assignments (no column)
  -- extra: ext->'extra'

  ext                jsonb       NOT NULL DEFAULT '{}'::jsonb,
  search_text        text        NOT NULL DEFAULT '',
  search             tsvector    GENERATED ALWAYS AS (
                       setweight(to_tsvector('simple', coalesce(title, '')), 'A') ||
                       setweight(to_tsvector('simple', search_text), 'B')
                     ) STORED,

  CONSTRAINT obj_events_event_ends_at_gte_starts_at
    CHECK (ends_at IS NULL OR ends_at >= starts_at),           -- rules = ["gte:starts_at"]
  CONSTRAINT obj_events_event_locale_slug_key UNIQUE (locale, slug)
);

CREATE INDEX obj_events_event_starts_at_idx         ON obj_events_event (starts_at);           -- index = true
CREATE INDEX obj_events_event_starts_at_status_idx  ON obj_events_event (starts_at, status);   -- indexes
CREATE INDEX obj_events_event_venue_id_idx          ON obj_events_event (venue_id);            -- FK
CREATE INDEX obj_events_event_translation_group_idx ON obj_events_event (translation_group);
CREATE INDEX obj_events_event_search_idx            ON obj_events_event USING gin (search);

COMMENT ON TABLE obj_events_event IS 'cms:type=events.event version=3';
```

Notes:

- A brand-new table is created inside the migration transaction, so plain `CREATE INDEX` is fine. On an **existing** table, indexes use `CREATE INDEX CONCURRENTLY` in a separate, non-transactional step (PLAN §6.3).
- Generated names follow `obj_<ns>_<name>_<cols>_{idx,key,fk,check}`, truncated with a hash suffix at 63 bytes [I].
- `to_tsvector('simple', …)` is used so the generated column is immutable. The per-type `search.config` swaps `'simple'` for a language config [I].
- A `slug` with `from` is `NOT NULL` even when the field isn't `required`. Core fills it on create, so codegen emits a non-`Option` type in `site-types` [V S2].

### 5.3 Record-class example (for contrast)

```sql
CREATE TABLE obj_events_rsvp (                         -- class = "record" [I example]
  id              uuid        PRIMARY KEY,
  author_id       uuid        REFERENCES users(id) ON DELETE SET NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now(),
  version         integer     NOT NULL DEFAULT 1,
  event_id        uuid        NOT NULL REFERENCES obj_events_event(id) ON DELETE RESTRICT,
  user_id         uuid        NOT NULL REFERENCES users(id) ON DELETE CASCADE,   -- pii = true
  ext             jsonb       NOT NULL DEFAULT '{}'::jsonb,
  deleted_at      timestamptz,
  idempotency_key text        UNIQUE
);
CREATE UNIQUE INDEX obj_events_rsvp_event_id_user_id_key
  ON obj_events_rsvp (event_id, user_id) WHERE deleted_at IS NULL;      -- unique = [["event_id","user_id"]]
CREATE INDEX obj_events_rsvp_event_id_idx ON obj_events_rsvp (event_id) WHERE deleted_at IS NULL;
```

On a `soft_delete` type, every `unique` becomes a partial unique index (`CREATE UNIQUE INDEX … WHERE deleted_at IS NULL`), not a table constraint. A plain `UNIQUE (event_id, user_id)` would let a cancelled (soft-deleted) RSVP block the same user from RSVPing again [V S2]. The FK index on `event_id` is redundant here, because the unique index starts with that column (§14).

### 5.3a Transaction isolation

Module commands and interceptors run in `SERIALIZABLE` transactions; the host retries the whole invocation on `40001`/`40P01` ([extension-api §2.4](extension-api.md#24-command), [S3](research/spikes/s3-agent.md)). Core's own CRUD writes stay at READ COMMITTED with optimistic `version` checks. Reads (queries, page renders) use READ COMMITTED snapshots.

**JSON values and the codec.** Payloads cross the WIT boundary as CBOR (`minicbor-serde`). Never encode a `serde_json::Value` with plain `encode`: `Value::Null` becomes an empty CBOR array, and an `Option` field then fails to decode. Hosts use the `encode_json` helper, which maps JSON null to CBOR null [V, S3].

### 5.4 Shared tables

Key columns only; full DDL is generated by core migrations [I column lists; table names are from PLAN §6.2].

**Schema and content history**

| Table | Key columns | Notes |
|---|---|---|
| `object_types` | `id text PK`, `version int`, `hash bytea` (sha256 of canonical schema JSON), `class`, `table_name`, `schema jsonb`, `aliases jsonb`, `applied_release uuid`, `applied_at`, `deprecated_at` | Source of truth for "what is applied". Builder diffs Git against this. |
| `revisions` | `type text`, `object_id uuid`, `rev int`, `data jsonb`, `author uuid`, `created_at`; PK `(type, object_id, rev)`; `kind text` (`revision \| autosave`) [I] | Editorial only. `data` is the full field snapshot including `ext`; PII fields included (they are site data) but masked in previews. |
| `preview_tokens` [I] | `token_hash bytea PK`, `type`, `object_id`, `rev`, `expires_at`, `created_by` | Preview links (PLAN §6 class 1 "preview tokens"). |
| `audit_log` | `id bigint identity PK`, `at timestamptz`, `actor_kind` (`user \| agent \| mcp \| system \| module`), `actor_id`, `action`, `target_type`, `target_id`, `change_request`, `release_id`, `ip inet`, `request_id`, `data jsonb` (PII-redacted diff) | Append-only, §8. |

**Routing and taxonomy**

| Table | Key columns | Notes |
|---|---|---|
| `routes` | `path text`, `locale text`, `target_type text`, `target_id uuid`, `kind text` (`object \| archive \| redirect \| gone \| legacy` [I]), `status_code smallint`, `target_url text` [I]; PK `(locale, path)` | `legacy` = strangler pass-through to the old WordPress site during cutover [I]. |
| `taxonomies` [I] | `id text PK` (e.g. `core.tag`), `hierarchical bool`, `label jsonb`, `schema jsonb` | Declared in schemas; see §6.3. |
| `terms` | `id uuid PK`, `taxonomy text FK`, `slug`, `name`, `parent_id uuid`, `locale`, `translation_group`, `position int`, `ext jsonb`; UNIQUE `(taxonomy, locale, slug)` | Terms are typed objects ([PLAN §3](PLAN.md#capability-map)); extra term fields live in `ext`, validated by the taxonomy schema [I]. |
| `term_assignments` | `term_id uuid FK`, `type text`, `object_id uuid`, `field text`, `position int`; PK `(term_id, type, object_id, field)`; index `(type, object_id)` | Polymorphic by `(type, object_id)`: no FK to object tables; core deletes assignments when the object is purged [I]. |

**Media, identity and settings**

| Table | Key columns | Notes |
|---|---|---|
| `media` | `id uuid PK`, `sha256 bytea UNIQUE`, `storage_key`, `mime`, `bytes`, `width`, `height`, `alt jsonb` (per locale), `caption`, `private bool`, `uploaded_by`, `created_at`, `source_url` (import) | Originals are content-addressed in `data/uploads/originals/` (PLAN §14). Variants are not rows; they are regenerated on demand. |
| `users` | `id uuid PK`, `email citext UNIQUE`, `password_hash text` (argon2id, or imported `$wp$`/`$P$`/`$2y$` until rehash), `display_name`, `status`, `email_verified_at`, `created_at`, `ext jsonb` | Users are a core type; site-added profile fields use `ext` or a `site.user_profile` record type [I]. |
| `sessions` | `id_hash bytea PK`, `user_id`, `created_at`, `last_seen_at`, `expires_at`, `step_up_at`, `ip`, `user_agent`, `csrf_secret` | DB sessions (ADR, PLAN §3 "DB sessions"). `step_up_at` gates approvals. |
| `roles` | `id text PK`, `label`, `permissions text[]`, `source_hash` | A **projection** of the roles in `site.toml` (Git is the source of truth, PLAN §6 class 3). Rebuilt on release [I]. |
| `grants` | `id uuid PK`, `principal_kind` (`user \| role \| token`), `principal_id`, `permission text`, `scope_type text NULL`, `scope_id uuid NULL`, `created_by`, `created_at` | Resource-scoped grants: `scope_*` NULL = site-wide. |
| `settings` | `key text PK` (`<module>.<name>`), `value jsonb`, `updated_by`, `updated_at` | Environment settings. Typed by the module's settings schema [I]. |

**Jobs, releases and migrations**

| Table | Key columns | Notes |
|---|---|---|
| `jobs` | `id uuid PK`, `queue`, `name`, `payload bytea`, `run_at`, `status`, `attempts`, `max_attempts`, `locked_by`, `locked_until`, `last_error`, `release_id`, `idempotency_key UNIQUE NULL`, `cron text NULL` | `SELECT … FOR UPDATE SKIP LOCKED` (PLAN §4). Dead-letter = `status = 'dead'`. |
| `event_outbox` | `id uuid PK` (= `event.id`), `name` (`content.article.published@1`), `payload bytea`, `created_at`, `release_id`, `dispatched_at` | Written in the same transaction as the change. A dispatcher turns rows into one `jobs` row per listener. |
| `event_receipts` [I] | `event_id`, `listener` (module id + handler); PK both | Lets listener effects commit atomically with the receipt (see [extension-api.md §2.1](extension-api.md#21-event)). |
| `releases` | `id uuid PK`, `git_sha`, `artifact_hash`, `status` (`building \| shadow \| active \| retired \| failed \| rolled_back`), `approval_token_id`, `approved_by`, `activated_at`, `previous_id`; one row with `is_current` [I] | Pointer swap happens in a DB transaction (PLAN §14). |
| `migration_runs` | `id`, `release_id`, `module`, `step int`, `kind` (`ddl \| ddl_concurrent \| post \| backfill \| data_step`), `sql_hash`, `status`, `started_at`, `finished_at`, `progress jsonb` (cursor, rows done), `error` | Journal for resume/rollback at startup. |

**AI, MCP and secrets**

| Table | Key columns | Notes |
|---|---|---|
| `change_requests` | `id` (`cr_…` ULID), `title`, `status`, `requested_by`, `plan jsonb`, `branch`, `base_sha`, `head_sha`, `migration_class`, `capability_diff jsonb`, `budget_micros`, `spent_micros`, `approved_plan_at`, `approval_token_id`, `release_id` | See [ai-agent.md](ai-agent.md). |
| `agent_runs` | `id`, `change_request`, `step`, `state jsonb` (resumable), `model`, `iteration`, `started_at`, `finished_at` | Resumed by the builder after restart (PLAN §14). |
| `ai_usage` | `id`, `change_request NULL`, `agent_run NULL`, `provider`, `model`, `role` (`planner \| coder \| reader \| chat`), `input_tokens`, `output_tokens`, `cache_tokens`, `cost_micros`, `at` | Cost meter. |
| `mcp_tokens` | `id`, `user_id`, `token_hash`, `name`, `scopes text[]`, `expires_at`, `last_used_at`, `revoked_at` | PATs (ADR-010). |
| `oauth_*` | `oauth_clients`, `oauth_codes`, `oauth_tokens`, `oauth_consents` [I names] | Stage 2 (M4). |
| `secrets` | `name text PK`, `ciphertext bytea`, `wrapped_dek bytea`, `key_id`, `created_at`, `rotated_at` | Envelope-encrypted; master key in `data/secrets/` (PLAN §14). |
| `approval_tokens` [I] | `id`, `change_request`, `commit_sha`, `artifact_hash`, `minted_by`, `session_id`, `expires_at`, `used_at` | Single use; bound to commit + artifact hash ([security/threat-model.md](security/threat-model.md)). |

---

## 6. Relationships

### 6.1 `ref` (many-to-one)

- Physical: `<field>_id uuid REFERENCES obj_<target>(id) ON DELETE <policy>`, always indexed.
- `on_delete`: `restrict` (default [I]), `cascade`, `set_null` (requires the field to be optional).
- Editorial targets: a ref points at the **row** (one locale). Templates resolve "same translation group, current locale" through the query API option `localize = true` [I].
- Records referencing editorial rows (RSVP → event) should use `restrict` so trashing an event with RSVPs is refused, not silently cascaded [I guidance].
- Business-record FKs are never `cascade` from editorial content [I rule; the classifier warns].

### 6.2 `refs` (many-to-many)

Generated join table per field [I naming]:

```sql
CREATE TABLE rel_events_event__speakers (
  event_id   uuid NOT NULL REFERENCES obj_events_event(id)   ON DELETE CASCADE,
  target_id  uuid NOT NULL REFERENCES obj_people_person(id)  ON DELETE CASCADE,
  position   integer NOT NULL DEFAULT 0,          -- when ordered = true
  PRIMARY KEY (event_id, target_id)
);
CREATE INDEX rel_events_event__speakers_target_idx ON rel_events_event__speakers (target_id);
```

- Join rows are part of the owning object's revision snapshot (as an ordered id list in `data`) [I].
- The reverse direction is available to queries as `people.person.speakers_of` without a second table [I].

### 6.3 `terms`

- A taxonomy is declared as a schema with `class = "editorial"` and `taxonomy = { hierarchical = true }` [I syntax], or it's a core taxonomy (`core.tag`, `core.category`).
- Rows live in the shared `terms` table; assignments in `term_assignments` with `field` so one type can have two term fields on the same taxonomy.
- WordPress import: `term_taxonomy` + `terms` collapse into `terms`; `term_relationships` → `term_assignments` with ID remap; `term_group` is dropped ([PLAN §3](PLAN.md#capability-map), deferred).

---

## 7. Permissions model

### 7.1 Vocabulary

- **Permission**: a string `<module>.<verb>` (`events.manage`, `content.publish`, `users.read`) declared by modules and core [I naming].
- **Role**: a named set of permissions, declared in `site.toml` (Git). Defaults mirror WordPress: `administrator`, `editor`, `author`, `contributor`, `subscriber` ([wordpress-audit §4](research/wordpress-audit.md#4-roles-and-capabilities-v)).
- **Grant**: `(principal, permission, scope?)` row. Scope narrows a permission to one object or one type [I semantics of "resource-scoped grants"].
- **Token scopes**: PATs carry a subset of the owning user's permissions. Effective = user ∩ token scopes.

```toml
# site.toml (excerpt) [I syntax]
[roles.editor]
label = "Editor"
permissions = ["content.*", "media.upload", "events.manage", "menus.manage"]

[roles.event_host]
label = "Event host"
permissions = ["events.event.update:own", "events.rsvp.read:own"]
```

### 7.2 Type-level expressions

| Expression | Meaning | Injected predicate (anonymous / insufficient caller) |
|---|---|---|
| `public` | anyone | none |
| `public:published` | anyone may read published rows; others need `write` | `status = 'published' AND published_at <= now()` |
| `authenticated` | any logged-in user | caller must have a session |
| `<permission>` | holders of the permission (site-wide grant or role) | rows visible only if caller has it; scoped grants add `id = ANY($scoped_ids)` |
| `<permission>:own` [I] | holders, only on rows they authored | `author_id = $caller` |

`write` is the default for `create`, `update`, `delete`, `publish`; each may be overridden separately [I].

### 7.3 Field-level

- `read`/`write` on a field override the type-level permission for that column [I].
- `pii = true` fields additionally require `pii.read` for REST/MCP output, and are **never** sent to LLM context regardless of permission (PLAN §11).

### 7.4 Enforcement

- Every query compiled by core gets the permission predicate injected; there is no API that returns rows without it except the internal system context used by migrations and jobs running as `system` [I].
- Commands check the command's declared permission *and* the object write permission (defence in depth).
- Guest modules act with the **intersection** of the caller's permissions (for commands/queries) and the module's manifest capabilities; event/job handlers run as the module principal with only capability limits [I; see [extension-api.md §4](extension-api.md#4-capabilities)].

---

## 8. Revisions vs audit

| | `revisions` | `audit_log` |
|---|---|---|
| Purpose | Editorial history the **user** browses, diffs and restores | Security and accountability record of **who did what** |
| Scope | Editorial types only | Everything: auth, approvals, releases, migrations, MCP calls, agent tool calls, record writes, settings, grants (PLAN §11) |
| Content | Full snapshot of fields (`data jsonb`) | Action metadata + PII-redacted field diff |
| Mutability | Pruned by retention (`revisions.keep`), autosaves overwrite | Append-only. `cms` DB role has `INSERT` only (no `UPDATE`/`DELETE`) on `audit_log` [I]; hash chaining is post-MVP (PLAN §15) |
| Restore | Yes (creates a new revision) | Never |
| Written by | Core on every editorial save | Core, in the same transaction as the action where possible |

Business records have no revisions: their history *is* the audit trail (PLAN §6 class 2).

---

## 9. Query API

One query model, three surfaces: Rust (`site-types` in guests and native modules), JSON (REST, MCP, declared section queries) and the admin.

### 9.1 Rust (guest) form

```rust
use site_types::events::{event, Event, EventStatus};

let upcoming: Page<Event> = ctx.objects::<Event>()
    .filter(event::status.eq(EventStatus::Published))
    .filter(event::starts_at.gte(ctx.now()))
    .include(event::venue)                    // batched ref load
    .order_by(event::starts_at.asc())
    .limit(20)
    .after(cursor)                            // Option<Cursor>
    .fetch()?;
```

The SDK serialises this to the same JSON AST below and calls `tx.find` ([extension-api.md §3](extension-api.md#3-wit-contract-cmshost100)).

### 9.2 JSON form [I shape]

```json
{
  "type": "events.event",
  "filter": { "and": [
    { "field": "status",    "op": "eq",  "value": "published" },
    { "field": "starts_at", "op": "gte", "value": "2026-10-13T00:00:00Z" },
    { "field": "tags",      "op": "has", "value": "music" }
  ]},
  "search": "jazz",
  "include": ["venue"],
  "order": [{ "field": "starts_at", "dir": "asc" }],
  "limit": 20,
  "after": "eyJzIjpbIjIwMjYtMTAtMjAiXSwiaWQiOiIwMTk..."
}
```

- Ops: `eq ne lt lte gt gte in nin is_null has (terms/refs) prefix contains (text, uses trigram only if indexed [I])`.
- Filters on `ext` paths: `{ "field": "ext.extra.color", … }` allowed only when the path is declared indexed (§10.3); otherwise rejected for public surfaces, allowed in admin with a warning [I].
- `limit` max 100 (public), 500 (admin) [I].
- **Cursor pagination only** on public surfaces. Cursor = base64 of `(order key values…, id)`; the compiled SQL uses a row-value comparison `(starts_at, id) > ($1, $2)`. `offset` is admin-only [I].

### 9.3 Compilation

1. Validate against the type's field registry (unknown field → `bad_query`).
2. Resolve aliases (renamed fields, §13.2).
3. Inject the permission predicate (§7.4) and, for soft-delete records, `deleted_at IS NULL`.
4. Build parameterised SQL with sea-query [I, PLAN §4]. No string interpolation of values, ever; identifiers come only from the registry.
5. `include` refs are batched dataloader-style: one `WHERE id = ANY($1)` per included field per request, deduplicated across sections.
6. Declared section queries for one page are planned together and executed in one or two round-trips (PLAN §7).
7. Results are cached in the query-result cache tagged `type:<id>` and `obj:<id>`; writes `NOTIFY` the tags.

### 9.4 Writes

`create`, `update(id, patch, expected_version)`, `delete`, plus SDK conveniences (`delete_where`, `count`). All writes:

- validate fields and `rules`;
- run interceptors in the same transaction;
- write the revision (editorial) or audit diff (record);
- write `event_outbox` rows;
- bump `version`.

---

## 10. Indexing strategy

### 10.1 Generated automatically

| Source | Index |
|---|---|
| `id` | PK |
| `slug` + `unique` | `UNIQUE (locale, slug)` |
| `unique = true` | `UNIQUE` (per locale for editorial) |
| `index = true` | btree on the column |
| `indexes = [[…]]` | composite btree in declared order |
| `ref` / `media` / `user` | btree on `<field>_id` |
| `refs` join table | PK + reverse index on `target_id` |
| `searchable` | GIN on `search` |
| editorial | btree `(translation_group)`; `(status, published_at)` [I] for listing and the scheduler |
| record with `soft_delete` | indexes become partial `WHERE deleted_at IS NULL`; unique indexes become partial unique indexes, so a soft-deleted row doesn't block a new one [V S2] |

### 10.2 Full-text search

- `search` is a stored generated `tsvector` over searchable scalar fields (weight from field order or `weight`) plus `search_text`, which core fills from `richtext` text nodes on write [I].
- Queries use `websearch_to_tsquery` and rank with `ts_rank_cd` [I]. **As built (E03-13):** the tsquery is written inline in the SQL (not cross-joined) so the planner folds it and uses the GIN index; results are ordered `(rank, id)` with a keyset cursor; the public `/search` page searches every publicly readable type at once.
- tantivy replaces this post-MVP behind the same query `search` key (PLAN §4).

### 10.3 `ext` (jsonb tail)

- No GIN on `ext` by default (write amplification).
- A schema may declare `ext_indexes = ["extra.color"]` [I] → expression index `((ext #>> '{extra,color}'))`.
- The builder suggests promoting frequently-queried `ext` keys to real fields (a rename-like add + backfill, §13.2).

### 10.4 CI query-plan gate

`EXPLAIN (FORMAT JSON)` runs on every generated and declared query against seed data (10k articles + 1k events, PLAN §7). A `Seq Scan` on a table over a size threshold fails the checks gate [I threshold: 10k rows].

---

## 11. Codegen outputs (`cms codegen`)

Run by the builder after any schema change (in the sandbox, because it is part of the build [I]). Outputs are committed.

### 11.1 `crates/site-types` (Rust)

```
crates/site-types/
  Cargo.toml            # depends on cms-sdk (pinned), serde
  src/lib.rs            # pub mod per namespace
  src/events.rs         # Event, EventPatch, EventStatus, Venue, Rsvp, field modules
  src/core.rs           # User, Media, Term, …
  src/contracts.rs      # payload structs for every contract in the registry
```

```rust
// generated: crates/site-types/src/events.rs (excerpt) [I shape]
#[derive(Debug, Clone, Default, Serialize, Deserialize, cms_sdk::Object)]
#[cms(type_id = "events.event", version = 3, class = "editorial")]
pub struct Event {
    pub id: ObjectId,
    pub status: EventStatus,
    pub locale: Locale,
    pub version: u32,
    pub title: String,
    pub slug: Slug,
    pub starts_at: DateTime,
    pub ends_at: Option<DateTime>,
    pub venue: Option<Ref<Venue>>,
    pub capacity: Option<i32>,
    pub body: Option<RichText>,
    pub tags: Vec<TermRef>,
    pub extra: Option<serde_json::Value>,
}

/// Partial update; only `Some` fields are written.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EventPatch { pub title: Option<String>, /* … */ }

pub mod event {
    use cms_sdk::query::Field;
    pub const status:    Field<super::Event, super::EventStatus> = Field::new("status");
    pub const starts_at: Field<super::Event, cms_sdk::DateTime>  = Field::new("starts_at");
    pub const venue:     Field<super::Event, cms_sdk::Ref<super::Venue>> = Field::new("venue");
    // …
}
```

- Field constants give compile-time-checked filters (`event::starts_at.gte(..)`), which is the compiler feedback the agent relies on (ADR-001).
- Deprecated fields are emitted with `#[deprecated]`, so new code using them warns and `clippy -D warnings` fails the gate [I].
- Aliased (renamed) fields emit only the new name.

### 11.2 TypeScript types

- Emitted to `.cms/types/site.d.ts` [I path] for the Vue admin's generated forms, island JS and (post-MVP) custom admin components.
- **As built (E03-06, 2026-10-14):** `cms codegen-ts --out <file> [--site <dir>]` emits `<Type>Fields` interfaces (schema fields only; system columns stay in the admin's `ObjectRecord`), a `TypeFields` map and `TYPES: TypeMeta[]`, the same field metadata as `GET /api/v1/types` (label, help, widget, rules, min/max, options). The admin commits the core-schema output as `admin/src/generated/types.ts`; site module types reach the admin at runtime [V].
- The admin's REST client is generated separately from the utoipa OpenAPI document (PLAN §4); the site types refine its generic object payloads.

```ts
// generated (excerpt) [I]
export interface EventsEvent {
  id: string; status: "draft" | "scheduled" | "published" | "archived" | "trash";
  locale: string; version: number;
  title: string; slug: string; starts_at: string; ends_at?: string | null;
  venue?: string | null; capacity?: number | null; body?: TiptapDoc | null;
  tags: string[]; extra?: unknown;
}
```

### 11.3 Other outputs

- `.cms/registry.json` object-type section ([extension-api.md §8](extension-api.md#8-registryjson)).
- Admin CRUD screen definitions are derived at runtime from `object_types.schema`, not generated files [I].

---

## 12. Schema evolution

### 12.1 Flow

1. The agent (via `schema.propose`) or a human edits a schema file and bumps `version`.
2. The builder diffs the new schema against `object_types` (applied version + hash) and the previous Git version.
3. The **classifier** labels each change and the whole migration (the strictest label wins).
4. `cms-migrate` generates `modules/<id>/migrations/NNNN_<type>_v<version>.sql` plus an optional data step (Rust/WASM, runs as a job). Committed with the change.
5. Dry run against the preview DB (always) and, for backfills, a builder-run dry run against a production clone that returns only counts, timings and errors (PLAN §10.2).
6. The change request shows the migration badge (additive / backfill) and the SQL.
7. At release the deployer runs expand steps, journals each step in `migration_runs`, and activates the release only when all non-backfill steps are done.

### 12.2 Classifier

| Change | Class | Generated steps |
|---|---|---|
| New type | additive | `CREATE TABLE` + indexes (transactional) |
| New optional field | additive | `ADD COLUMN` (nullable or constant default; metadata-only in PG 11+ [S]) |
| New required field **with constant default** | additive | `ADD COLUMN … NOT NULL DEFAULT <const>` |
| New required field without default | **rejected** → must be expressed as add optional + backfill + require (below) [I] | — |
| Make optional field required | backfill | `ADD CONSTRAINT … CHECK (col IS NOT NULL) NOT VALID` → backfill → `VALIDATE CONSTRAINT` [I] |
| New index / composite index | additive | `CREATE INDEX CONCURRENTLY` (non-transactional step) |
| New unique constraint | backfill (may fail on existing data; dry run reports duplicates) | `CREATE UNIQUE INDEX CONCURRENTLY` → `ADD CONSTRAINT … USING INDEX` |
| Widen (`max` up, new enum option, relax `min`) | additive | replace `CHECK` (`NOT VALID` + `VALIDATE`) |
| Narrow (`max` down, remove enum option) | destructive → **not allowed** | use deprecate + new field |
| Make required field optional | additive with warning (N-1 code may assume non-null) [I] | `DROP NOT NULL` |
| Rename field | backfill (add + backfill + alias) | §13.2 |
| Change field type | destructive → **not allowed**; expressed as new field + backfill + alias [I] | as rename |
| Remove field | deprecate and hide | §13.3 |
| Remove type | deprecate and hide | type hidden, writes refused |
| Change `ref.on_delete` | backfill [I] | add new FK `NOT VALID` → validate → drop old FK **deferred to physical cleanup** |
| Turn on `pii` | additive (metadata only) | none (registry change) |
| Turn off `pii` | additive, but **step-up approval** [I] | none |
| Physical `DROP COLUMN` / `DROP TABLE` | destructive | **separate admin action only** (§13.3) |

- **Additive** is allowed once the plan is approved; **backfill** runs as a resumable, idempotent job; **destructive** is not allowed in the MVP (PLAN §6.3). Every migration still needs merge/deploy approval (PLAN §10.7 "any migration").
- Because migrations are expand-only, the previous release (N-1) still works against the new schema, so **code rollback never requires DB rollback** and the UI says so.

### 12.3 Mechanics

- Each migration is a list of steps, run in four phases (PLAN §6.3) [V S2]:
  1. **Tx**: transactional DDL steps, grouped in one transaction.
  2. **Concurrent**: each step alone, outside a transaction (e.g. `CREATE INDEX CONCURRENTLY`).
  3. **Post**: one transaction for steps that depend on a concurrent step (e.g. `ADD CONSTRAINT … UNIQUE USING INDEX` after `CREATE UNIQUE INDEX CONCURRENTLY`).
  4. **Backfill**: resumable batched jobs.
- Backfills run in batches (default 1000 rows [I]) keyed on `id > $last` and record the cursor in `migration_runs.progress`, so a killed backfill resumes (M2 DoD).
- `lock_timeout = '2s'` and `statement_timeout` are set for DDL steps; a lock timeout retries with backoff rather than queueing behind long transactions [I].
- At startup the deployer inspects `migration_runs`: it resumes an interrupted backfill, re-runs an idempotent DDL step, or marks the release `failed` and keeps the previous release active. It never activates an incomplete release.
- **As built (E10-08, 2026-10-17).** `migration_runs` gained `backfill` (the steps, journalled in the transaction that records the new schema) and `progress` (`step`, `last_id`, `rows`, `batches`). Batched steps take `$1` (checkpoint) and `$2` (batch size, `CMS_BACKFILL_BATCH`, default 1000) and return the ids they updated; one batch and its checkpoint commit together. Idempotent DDL isn't re-run: an interrupted DDL step fails the release (expand-only, so it's harmless), and only a release stopped mid-backfill is resumed. The rename's "dual write" is a trigger rather than core code, so writes by any release keep both columns equal (§13.2). Code: `cms_core::backfill`.

---

## 13. Migration examples

All three apply to `events.event` (v3 → v4 / v5 / v6).

### 13.1 Add a field (additive)

Schema change:

```toml
version = 4
# [fields]
ticket_url = { type = "url", schemes = ["https"], label = "Ticket link" }
```

Generated:

```sql
-- modules/events/migrations/0004_event_v4.sql
-- class: additive   steps: 1 (transactional)
BEGIN;
SET LOCAL lock_timeout = '2s';
ALTER TABLE obj_events_event
  ADD COLUMN ticket_url text
  CONSTRAINT obj_events_event_ticket_url_check
    CHECK (ticket_url IS NULL OR (char_length(ticket_url) <= 2048 AND ticket_url ~ '^https://'));
UPDATE object_types SET version = 4, hash = $hash, schema = $schema, applied_release = $release
 WHERE id = 'events.event';
COMMIT;
```

Notes: no table rewrite; N-1 code ignores the column; `site-types` gains `ticket_url: Option<Url>`.

### 13.2 Rename (add + backfill + alias)

Rename `capacity` → `max_attendees`.

Schema change (the builder writes `aliases`):

```toml
version = 5
aliases = { capacity = "max_attendees" }
# [fields]
max_attendees = { type = "int", min = 0, renamed_from = "capacity" }   # renamed_from is [I]
# capacity removed from [fields]
```

Generated:

```sql
-- modules/events/migrations/0005_event_v5.sql
-- class: backfill   steps: 3

-- step 1 (transactional, at release)
BEGIN;
SET LOCAL lock_timeout = '2s';
ALTER TABLE obj_events_event ADD COLUMN max_attendees integer
  CONSTRAINT obj_events_event_max_attendees_check CHECK (max_attendees >= 0);
COMMENT ON COLUMN obj_events_event.capacity IS 'cms:deprecated alias-of=max_attendees since=v5';
UPDATE object_types
   SET version = 5, hash = $hash, schema = $schema,
       aliases = aliases || '{"capacity":"max_attendees"}'
 WHERE id = 'events.event';
COMMIT;

-- step 2 (backfill job, resumable; repeated until 0 rows)
UPDATE obj_events_event AS t
   SET max_attendees = t.capacity
  FROM (SELECT id FROM obj_events_event
         WHERE id > $last_id AND max_attendees IS NULL AND capacity IS NOT NULL
         ORDER BY id LIMIT 1000) AS b
 WHERE t.id = b.id
RETURNING t.id;          -- max(id) stored as progress.last_id in migration_runs

-- step 3 (verification, then mark complete)
SELECT count(*) FROM obj_events_event
 WHERE capacity IS DISTINCT FROM max_attendees AND capacity IS NOT NULL;   -- must be 0
```

Runtime behaviour during and after [I mechanics; "alias in the registry" is PLAN]:

- **Dual write.** While any release in the rollback window still references `capacity`, core writes both columns on every update (it is the only SQL writer; guests go through `tx.update`). So rolling back to N-1 sees current data.
- **Alias reads.** Queries and payloads that use `capacity` are rewritten to `max_attendees`; the registry marks the alias deprecated, and the SDK emits `#[deprecated]`.
- Revisions taken before v5 contain `capacity`; restore maps it through `aliases`.
- `capacity` is physically dropped only through the cleanup action in §13.3.

### 13.3 "Drop" = deprecate and hide

Remove `extra` (a `json` field) and the column-backed `ends_at`.

Schema change:

```toml
version = 6
# [fields]
ends_at = { type = "datetime", rules = ["gte:starts_at"], deprecated = "Use duration_minutes", hidden = true }
extra   = { type = "json", deprecated = true, hidden = true }
```

Generated:

```sql
-- modules/events/migrations/0006_event_v6.sql
-- class: additive (deprecation)   steps: 1
BEGIN;
SET LOCAL lock_timeout = '2s';
-- only relax constraints so new code can stop writing the field
ALTER TABLE obj_events_event ALTER COLUMN ends_at DROP NOT NULL;   -- no-op here (already nullable); emitted when required
COMMENT ON COLUMN obj_events_event.ends_at IS 'cms:deprecated since=v6';
UPDATE object_types SET version = 6, hash = $hash, schema = $schema, deprecated_at = now()
 WHERE id = 'events.event';
COMMIT;
-- ext->'extra' is left in place; no SQL.
```

Effect: hidden in admin forms and lists, removed from REST/MCP output schemas for new clients, excluded from `site-types` default constructors, `#[deprecated]` in Rust, still readable by N-1 code.

**Physical cleanup** (separate admin action, not a migration; "always human + step-up", PLAN §10.7):

1. Preconditions: no release in the rollback window (`releases` last N) has a registry that references the field; a fresh snapshot (`pg_dump` of the table + backup verify) succeeds.
2. Admin confirms with step-up; an audit entry is written.
3. Generated SQL:

```sql
-- cleanup: events.event.ends_at, events.event.capacity, ext.extra   (class: destructive, manual)
BEGIN;
SET LOCAL lock_timeout = '2s';
ALTER TABLE obj_events_event DROP CONSTRAINT obj_events_event_ends_at_gte_starts_at;
ALTER TABLE obj_events_event DROP COLUMN ends_at;
ALTER TABLE obj_events_event DROP COLUMN capacity;
UPDATE obj_events_event SET ext = ext - 'extra' WHERE ext ? 'extra';   -- batched as a job if large [I]
UPDATE object_types SET aliases = aliases - 'capacity' WHERE id = 'events.event';
COMMIT;
```

---

## 14. Open items for spike S2 [I]

- Exact `search_text` extraction and whether a generated column over `jsonb_to_tsvector` is acceptable instead.
- Whether `money` needs its own currency column or a site-wide currency suffices for MVP.
- Dual-write vs trigger for renames on multi-node deployments with mixed releases.
- Composite index naming/truncation scheme.
- ~~Taxonomy schema syntax~~ Resolved by S2: `taxonomy = { hierarchical = bool }` creates a `taxonomies` row and no `obj_` table. Whether terms need per-taxonomy tables when term fields grow is still open.
- A trashed editorial row keeps its slug, so `UNIQUE (locale, slug)` blocks reusing it. Choose between renaming trashed slugs (as WordPress does with `__trashed`) and a partial unique index that excludes `status = 'trash'`.
- Changing a field's `searchable` flag needs a classifier rule: rebuild the generated `search` column (add new column → swap → deprecate). S2 classes it destructive for now.
- The DDL generator should skip the FK index when a unique or composite index already starts with that column.
