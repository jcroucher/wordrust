# Extension API

> Expands [PLAN §8](PLAN.md#8-extension-api-specification-adr-004-adr-012), ADR-004 (typed extension contract) and ADR-012 (WIT versioning). ADR index: [adr/README.md](adr/README.md).
>
> Evidence tags: **[V]** verified, **[S]** secondary, **[I]** inference or detail added here (mostly to be confirmed in spike **S1**, Wasmtime host, and **S3**, agent writes a module). Everything not stated in PLAN.md is tagged **[I]**.

Related: [data-model.md](data-model.md) (objects, query API), [module-theme-formats.md](module-theme-formats.md) (module layout), [ai-agent.md](ai-agent.md) (how the agent uses the registry), [security/threat-model.md](security/threat-model.md) (boundary 2: host ↔ guests), [research/wasm-runtime.md](research/wasm-runtime.md), [research/wordpress-audit.md §2](research/wordpress-audit.md#2-hooks-v) (WordPress hooks).

---

## 1. Design goals

WordPress hooks are untyped, ordered by magic priority numbers, global and mutable, mix pure transforms with side effects, often `echo`, use dynamic names, and don't record which plugin owns a callback ([wordpress-audit §2](research/wordpress-audit.md#pain-points-analysis)). The brief asks for a typed, discoverable, namespaced contract with explicit kinds, deterministic ordering, declared capabilities and a deprecation policy.

Our contract:

1. **Five primitives** with distinct semantics: event, interceptor, filter, command, query.
2. **Typed payloads**: every contract has a schema (generated into `site-types`), and every call crosses a WIT boundary.
3. **Versioned names** `domain.noun.verb@major`.
4. **Declared participation**: a module may only handle contracts it lists in `module.toml`; ordering is declared with `before`/`after` module ids, never numbers.
5. **Declared capabilities**: the linker only provides what the manifest declares (§4).
6. **One registry** (`.cms/registry.json`) describes everything for the agent, MCP, REST and the admin (§8).

First-party modules (native Rust in the core binary) implement the same contracts through a native trait instead of WIT, with the same registry entries, ordering and capability checks [I: native modules are trusted code, so capability checks are a correctness aid for them, not a security boundary].

---

## 2. The five primitives

| Primitive | Semantics | Ordering | Errors | Deadline (default) | Example |
|---|---|---|---|---|---|
| **Event** | fact delivered after commit via outbox → job queue; at-least-once; idempotent (`event.id`) | unordered; retries with backoff; dead-letter | isolated per listener | 30 s [I] | `content.article.published@1`, `commerce.order.created@1`, `user.registered@1` |
| **Interceptor** | sync, in the transaction (host-held handle), veto or enrich | explicit `before/after` by module id, topologically sorted; cycles or conflicts fail the build | veto → typed domain error | **5 ms** | `commerce.order.validate@1`, `content.before-save@1` |
| **Filter** | pure transform `(input) → output` of the same schema; only declared read queries | before/after, then module id | trap → skip + warn with a metric (configurable fail-closed) | **10 ms** wall-clock ([S6](research/spikes/s6-perf.md)) | `navigation.items.transform@1`, `render.content.transform@1` (AST), `seo.meta.transform@1` |
| **Command** | named, permissioned write; auto-exposed as REST, admin action, MCP tool and agent tool | single owner | typed result/error | 2 s [I] | `commerce.order.refund@1` |
| **Query** | named read; cacheable; same exposure as commands | single owner | typed error [I] | 200 ms [I] | `events.upcoming@1` |

Rows other than the deadline column are verbatim from PLAN §8.1. Filter and interceptor deadlines are from PLAN §7–8.

### 2.1 Event

**Semantics**

- An event records something that **has happened**. It cannot change the outcome.
- Producers write an `event_outbox` row in the **same transaction** as the change. If the transaction rolls back, the event never existed.
- After commit, the dispatcher fans the outbox row out into one `jobs` row per subscribed listener (subscriptions come from the active release's registry).
- Delivery is **at-least-once**. Each delivery carries `event.id` (the outbox id) so handlers can be idempotent.
- [I] The host opens a write transaction for the handler and inserts `(event_id, listener)` into `event_receipts` in that same transaction. If the receipt already exists, the delivery is acknowledged without calling the guest. So **database effects** of a handler are effectively-once; external effects (`http-egress`, email) remain at-least-once and must use idempotency keys.
- Payload: a snapshot of the relevant object (or ids plus the changed fields for large types [I]), the actor, `occurred_at`, and `release_id`.

**Ordering**

- None between listeners, and none between events (two events on the same object may be processed out of order). Handlers that need order compare `version` from the payload with the current row [I guidance].
- Jobs record their `release_id` and run against it; N and N-1 releases stay loaded (PLAN §14), so an event produced under N-1 is handled by N-1 code if N-1 is still loaded, otherwise by the current release [I].

**Errors**

- `Err` or trap → retry with exponential backoff (default: 5 attempts, 10 s × 4ⁿ, jittered [I]) → `dead` (dead-letter) visible in Developer → Logs and to the agent's `jobs.inspect` tool.
- One failing listener never affects other listeners or the producer.
- A deadline hit is a trap (retryable).

**Naming** [I]: `content.<type>.<verb>@N` where `<type>` is the type id with the `core.` namespace dropped (`content.article.published@1`, `content.events.event.published@1`). Verbs: `created`, `saved`, `published`, `unpublished`, `trashed`, `deleted`, `restored`. Domain events: `user.registered@1`, `user.deleted@1`, `commerce.order.created@1`, `media.uploaded@1`.

### 2.2 Interceptor

**Semantics**

- Runs **synchronously inside the write transaction** that is about to commit, with a host-held `tx` handle.
- It can **veto** (abort the whole operation with a typed domain error), **enrich** (return a replacement payload of the same schema, e.g. set a computed field), or **proceed**.
- It may read and write through `tx` (writes become part of the same transaction), within the module's capabilities.
- It inherits the caller's transaction, which for commands is `SERIALIZABLE` with host retry (§2.4). A retry re-runs the interceptors too, so they must be deterministic.
- It may **not** call `http-egress` (refused with `forbidden`) [I], because it holds row locks and has a 5 ms budget. Email and jobs enqueued from an interceptor are deferred until commit (they ride the outbox) [I].

**Ordering**

- Each subscription may declare `before = [module ids]` and `after = [module ids]`.
- The registry builder topologically sorts all subscribers per contract. Ties break by module id (lexicographic), so order is deterministic.
- A cycle, a reference to an unknown module that is `requires`d, or two modules that both claim "first" (`before = ["*"]`) **fail the build** with an error naming the modules [I for `*`].
- Enrichment chains: interceptor *k* receives the payload produced by *k-1*.

**Errors**

- `veto(error)` → the transaction rolls back; the caller receives the error as-is (`code` like `event_full`, `validation_failed`), mapped to HTTP 422 / MCP tool error [I].
- `Err` from the guest that isn't a veto, a trap or a deadline → treated as `internal` and **fails closed** (the write is aborted) [I; failing open would let invalid business data commit]. The incident is logged with module attribution.

**As built (E08-07, 2026-10-17).**

- Core provides two interceptor contracts, run by `cms_core::objects::{create_in, update_in}` (so every write path: REST, the admin, the importer and module code) inside the write's own transaction:
  - `content.before-save@1`: payload `{type, op: "create"|"update", id, data}`, `data` being the write's input (an update's patch only). It runs before validation, so enriched data is validated like any input. Enrichment may change `data` only: changing `type`, `op`, `id` or a system field (`status`, `published_at`, `author_id`, `version`, `locale`) fails closed.
  - `content.after-save@1`: payload `{type, op, id, object}` (the object as saved, after routes, revision and audit). It can proceed or veto, not enrich.
- A subscription must list the object `types` it intercepts, and the module needs **write** access (`objects:<type>:rw` or `publish`) to each of them, for both contracts: `content.before-save@1` can change the data, and `content.after-save@1` can veto, which blocks every save of the type (2026-10-18; read was accepted for after-save before). `fail_closed` is refused on interceptors (they always fail closed). All are registry-build errors.
- A user's create or edit permission is checked **before** any interceptor runs, so a module never sees or acts on a write the user isn't allowed to make (2026-10-17).
- A veto is a 422 with the module's code and message. A trap, a guest `Err` that isn't a veto (the SDK sends it as `internal`) or bad output is `interceptor_failed` (500); the deadline (5 ms by default, `WasmRuntime::with_interceptor_deadline`) is `interceptor_timeout` (504). A serialization failure inside an interceptor makes the enclosing command re-run.
- The guest gets the caller's connection as its `tx` (`TxRes::Lent` in cms-host): its reads and writes join the save's transaction, and its own writes are intercepted too, up to 3 levels deep (`interceptor_depth`).
- [I] Only core-provided interceptor contracts exist; a module can't declare its own yet (that needs a host import for running another module's interceptors).

### 2.3 Filter

**Semantics**

- A **pure** transform: input and output have the same schema (`navigation.items.transform@1` takes and returns a `NavItems` list).
- No write access (the guest gets only `objects.read-only()`), no `email`, no `jobs`, no `http-egress` (all refused) [I]. Reads are limited to **declared** queries: the subscription lists the queries it uses, and core prefetches them [I mechanism for "only declared read queries"].
- Because they are pure, results may be **memoised per request** (PLAN §7) keyed by input hash.

**Ordering**: `before`/`after`, then module id. Each filter receives the previous filter's output.

**Errors**

- Default: trap, `Err` or deadline → **skip** this filter (its input passes through unchanged) and emit a warning span.
- `fail_closed = true` on the contract or subscription → the error propagates (request fails 500 / the operation errors) [I key name].
- Output that fails schema validation is treated like an error [I].

**As built (E08-08, 2026-10-18).**

- `cms_core::extension::filter::apply(state, contract, input, valid)` runs a contract's subscribers in solved order, each on the previous output. A trap, a guest `Err`, the deadline (10 ms, `WasmRuntime::with_filter_deadline`) or output that fails the contract's check skips that filter with a warning and a count (`filter::skipped()`); with `fail_closed = true` on the subscription it is `filter_failed` (500) instead. With no subscribers it returns the input untouched, with no encoding.
- The guest runs like a query: a `REPEATABLE READ, READ ONLY` snapshot, always rolled back, so writes, email, jobs and egress are refused. No permission and no caller: a filter sees only its input and public reads.
- Subscribing needs the `filter:<contract>` capability, and `fail_closed = true` needs `filter:<contract>:fail-closed` (a registry-build error otherwise), so the approver sees in the capability diff that a module changes what every visitor sees, and separately that its failure can fail pages (2026-10-18, from a security review).
- Per-request memo: the theme renderer wraps each page render in `filter::with_memo`, so the same contract and input (by CBOR hash) run once, e.g. a header and a footer showing the same menu.
- Core filter points (all in `cms-theme`):
  - `navigation.items.transform@1`: the items of every `navigation.menu@1` query (an assigned menu, or the theme's fallback page links), a list of `{title, path, children}`. Checked by `menus::valid_nav_items`: those keys only, a non-empty title up to 200 characters, a safe link (site path, `#…`, http(s), `mailto:`; never `javascript:` or `//host`), at most 3 levels and 200 items.
  - `render.content.transform@1` (E16c-13): an item's body before it renders, `{type, field, doc}` (a rich-text document). Checked by `context::valid_content`: `type` and `field` unchanged, `doc` a document, at most twice the input plus 256 KB. A changed document is rendered once and cached under its hash beside the item's own render. Headings may carry an `id` (an anchor) and legacy HTML keeps `id` attributes, both only as plain identifiers (`cms_richtext::anchor_id`). The reference conversion of Table of Contents Plus (`examples/modules/toc-plus`) passes that plugin's oracle goldens.
  - `seo.meta.transform@1`: a page's `{title, description, canonical, noindex, type, image}` after the context is built. Checked by `cms_theme::valid_seo`: the same six keys, a non-empty title (≤ 300 chars), description ≤ 320, `canonical` null or an http(s) URL on the same origin as the page's own (a page without one can't gain one), `type` `website` or `article`, `image` unchanged.
- SDK: `#[cms::filter("…")]` on `fn(T, &Ctx) -> Result<T>`, `export! { filters: [...] }`, payload types `cms_sdk::contracts::{NavItem, SeoMeta, ContentDoc}`. Filter outputs and interceptor enrichments are encoded through `serde_json` (`__private::encode_payload`), because minicbor-serde writes a JSON `null` as an empty array.
- Tests: `crates/cms-host/tests/filter.rs` with the `examples/modules/shaper` fixture (navigation and SEO shaped on a rendered page; trap, deadline, `Err`, bad output and an attempted write each skipped with the page still rendering; `fail_closed` fails the render; the same input runs once per request; the output checks).
- [I] Not yet: "only **declared** read queries". A filter can read any object type its grants allow, through the read-only snapshot; prefetching declared queries needs a query-declaration format for filters. Filter reads aren't tagged for cache invalidation: a filtered value is cached with the page or query result it belongs to and refreshed when that is invalidated or a release changes (`*`).

**`render.page.before`** (from the brief) is route middleware, never an echo (PLAN §8.1). [I] It is modelled as a filter over a `PageDirectives` record (`redirect`, `status`, `headers`, `cache_tags`, `body_classes`, `noindex`), so it stays within the five primitives and keeps the pure-transform rules.

### 2.4 Command

**Semantics**

- A named, permissioned **write** with a single owning module.
- Declares `permission` (checked by core before the guest runs) and input/output schemas.
- The host opens a write transaction, calls the guest with a `tx` handle, and commits if the result is `Ok`, rolls back if `Err` [I; the SDK's `ctx.tx(|tx| …)` uses this host transaction; a nested `ctx.tx` is a savepoint].
- **The transaction is `SERIALIZABLE`, and the host re-runs the whole invocation (fresh store, fresh transaction) on a serialization failure or deadlock (`40001` / `40P01`)**, with jittered exponential backoff (capped at 100 ms) for up to 2 s after the first attempt, at most 64 attempts, then `503 busy` (`cms-host` `invoke::RETRY_FOR`; 5 attempts without jitter ran out under 50 concurrent RSVPs, and a fixed 10 did on a 2-vCPU CI runner). Without this, the obvious count-then-insert RSVP handler overbooks: in [S3](research/spikes/s3-agent.md), READ COMMITTED gave 11 RSVPs against capacity 10 in 7 of 10 runs, and SERIALIZABLE with retry was exact in 10 of 10 (4–23% extra attempts) [V]. Re-running is safe because handlers are deterministic and their email/jobs side effects are transactional (outbox).
- Commands run the normal write pipeline: interceptors fire for the object writes they perform, events go to the outbox.
- Commands accept an optional `idempotency_key` (REST header `Idempotency-Key`, MCP param); a repeat with the same key and same input returns the stored result [I].
- **Automatic exposure** from the registry: REST `POST /api/commands/<name>` [I path], an admin action button (on the type the command targets), an MCP tool (annotated `destructiveHint` when declared `destructive = true`), and an agent tool.

**Ordering**: single owner; no ordering. Other modules participate through interceptors/events.

**Errors**: typed `error { code, message }`. Codes are declared in the contract (`errors = ["event_full", "not_found"]`) [I], so REST, MCP and the admin can show them meaningfully.

### 2.5 Query

**Semantics**

- A named **read** with a single owner, input/output schemas, and a declared `permission` (often `public`).
- Runs with `objects.read-only()`; may not write, send email, enqueue jobs or use egress [I].
- **Cacheable**: declares `cache = { ttl = "60s", tags = ["type:events.event"] }` [I]; results go to the query-result cache with tag invalidation (PLAN §7).
- Same exposure as commands (REST `GET`, MCP tool with `readOnlyHint`, agent tool), and usable as a **declared query** from theme sections.

**Errors**: typed error; deadline → `timeout`.

### 2.6 Lifecycle phases

| Phase | When | Tx | Typical use |
|---|---|---|---|
| `install` | first activation of the module in a release | write | seed settings, default terms |
| `migrate` | after the module's SQL migrations, when `from_version` differs | write | data steps that need code (also expressible as backfill jobs) |
| `start` | each release activation, per node [I] | read-only | warm caches, validate settings |
| `stop` | before a release is retired | read-only | flush |
| `uninstall` | admin uninstall, with a data-retention choice (keep / export / purge) | write | cleanup; tables are only dropped by the physical-cleanup action ([data-model §13.3](data-model.md#133-drop--deprecate-and-hide)) |

`init` / `plugins_loaded` map to `start` (§10).

**As built (E08-06, 2026-10-18).** `cms_core::extension::lifecycle`; the host calls the guest's `lifecycle` export (`InvocationKind::Lifecycle`, the phase as the name, the old version as the key for `migrate`).

- `module_installs` (migration 0042) records each module's installed version, status and data-retention choice.
- **Deploy order:** after verification, the new set goes live **in the deploying process only**; `install` (no row, or uninstalled) or `migrate` (version changed; `from` = the old version) runs on it in a write transaction (10 s), so the module sees its own new types. Then, for each module the outgoing release has and the new one doesn't, the old set is briefly put back and its `uninstall` hook runs with its own code and types. Then the pointer moves, and the removed modules are marked uninstalled **in that same transaction**; other nodes follow. Only after that commits does the retention choice apply. An install or migrate failure swaps the old set back and fails the release before any `uninstall` runs; a failed pointer update swaps back too and marks and purges nothing. A crash right after the commit leaves the module uninstalled with its data kept (the purge isn't retried).
- **`start` / `stop`** run read-only (the module's command deadline) on every swap of the live set in a process: deploy, rollback, the rollback window, startup recovery, and following another node's release. So `start` runs once per activation per node (`AppState::lifecycle_runs`). Failures are logged; lifecycle calls aren't counted in the release's health metrics (they aren't traffic).
- **Uninstall and retention:** `cms module retention <id> keep|purge` (default `keep`) is read at the release that removes the module. `keep` leaves its tables and items. `purge` erases for good, in one transaction (`lifecycle::purge`, hard deletes, not trash): every row of its own types (`<id>.*`, including trashed and soft-deleted ones), their revisions, autosaves, term links and routes, the module's jobs and email (payloads and addresses), events it emitted or about its types, stored command responses, and its settings (`module.<id>.*`). The audit log keeps a record of the uninstall with counts, not the data. Tables stay (only the physical-cleanup action drops them). Setting `purge` asks for the module id to be typed, and so does approving the release that removes it (`purge_confirmation_required` otherwise). The purge is written to a ledger and, after a grace period (`CMS_PURGE_GRACE_DAYS`, default 7, during which `cms backup purge-cancel` keeps the backups as a way back), the backups and export bundles taken before it are scrubbed of the same data, off-host restic copies replaced, and a restore of an older copy re-applies it ([backups §8](ops/backups.md#8-module-purges-and-backups)). A failing `uninstall` hook is logged, keeps the data, and doesn't block the release. `cms module list` shows what's installed.
- SDK: `#[cms::lifecycle("install" | "migrate" | "start" | "stop" | "uninstall")]` on `fn(from: Option<String>, ctx: &Ctx) -> Result<()>`, listed in `export! { lifecycle: [...] }`; a phase a module doesn't handle is a no-op.
- Tests: `crates/cms-deploy/tests/deploy.rs` with the `examples/modules/phases` fixture (install seeds, a second build runs neither install nor migrate, a new version migrates from the old one, `start`'s write is refused, a following node starts once and installs nothing; uninstall with `keep` leaves table and rows and a later re-add installs again; `purge` leaves zero rows, including soft-deleted ones, removes the module's settings, jobs and email but not another module's, and keeps the table; a crash right after the pointer moves marks the module uninstalled and purges nothing).
- [I] Not yet: an `export` retention choice (whole-site `cms export` covers it), an admin screen for retention, and lifecycle on a rollback to a release with a module the current one removed (it starts, but `install` doesn't re-run).

### 2.7 Error model (all primitives)

| `code` | Meaning | REST | MCP |
|---|---|---|---|
| `not_found` | object or contract missing | 404 | tool error |
| `forbidden` | permission or capability denied | 403 | tool error |
| `conflict` | optimistic-lock version mismatch | 409 | tool error |
| `validation_failed` | field or rule failure (`details` lists fields) | 422 | tool error |
| `<domain>` (e.g. `event_full`) | declared domain error / veto | 422 | tool error |
| `timeout` | deadline exceeded | 504 | tool error |
| `rate_limited` | host rate limit | 429 | tool error |
| `internal` | trap or undeclared error | 500 (details hidden) | tool error |

[I] codes are snake_case; domain codes must be declared in the contract.

---

## 3. WIT contract (`cms:host@1.0.0`)

Two packages [I split]: `cms:host` (interfaces the host implements) and `cms:guest` (what a module exports, plus the `module` world). PLAN §8.2 drafts the world inside `cms:host` while exporting `cms:guest/handlers`; because `cms:guest` must `use` types from `cms:host`, keeping the world in `cms:host` would make the two packages depend on each other, so the world lives in `cms:guest` here.

Payloads are `list<u8>` encoded with the `site-types` serde structs (**CBOR via `minicbor-serde`**, decided in S1: postcard can't read records written before an optional field was added; see the [S1 verdict](research/spikes/s1-wasmtime-host.md)), so the WIT stays stable while site schemas evolve (PLAN §8.2).

### 3.1 Host package

```wit
// wit/cms-host/v1/host.wit
package cms:host@1.0.0;

/// Shared types.
interface types {
  /// Encoded payload (codec fixed per core release; see S1). Shape is defined by site-types.
  type payload = list<u8>;

  /// UUIDv7, canonical lowercase text form.
  type object-id = string;

  /// Opaque pagination cursor.
  type cursor = string;

  record error {
    /// Stable machine code: not-found, forbidden, conflict, validation-failed, timeout, or a declared domain code.
    code: string,
    /// Human-readable, safe to show to the caller.
    message: string,
    /// Optional structured details (e.g. failing fields). [I]
    details: option<payload>,
  }

  enum principal-kind { anonymous, user, token, module, system }

  /// Per-invocation context, passed to every handler. [I]
  record invocation {
    request-id: string,
    trace-id: string,
    release-id: string,
    principal: principal-kind,
    user-id: option<object-id>,
    locale: string,
    /// Unix epoch milliseconds, fixed for the whole invocation (deterministic filters).
    now-ms: u64,
  }
}

/// Typed object access. Every call is checked against the module's object grants
/// and, for user-initiated invocations, the caller's permissions.
interface objects {
  use types.{error, payload, object-id};

  /// A host-held database transaction or read snapshot. The guest only holds a handle;
  /// commit/rollback is decided by the host from the handler's result.
  resource tx {
    /// Fetch one object by id. `none` if missing or not visible.
    get: func(type-id: string, id: object-id) -> result<option<payload>, error>;
    /// Run a query AST (see data-model.md §9.2); returns an encoded page { items, next-cursor }.
    find: func(type-id: string, query: payload) -> result<payload, error>;
    /// Count rows matching a filter. [I]
    count: func(type-id: string, filter: payload) -> result<u64, error>;
    /// Create; returns the new id. Runs validation, interceptors, revision/audit, outbox.
    create: func(type-id: string, data: payload) -> result<object-id, error>;
    /// Partial update with optimistic locking.
    update: func(type-id: string, id: object-id, patch: payload, expected-version: u32) -> result<_, error>;
    /// Delete (trash for editorial, soft delete for records with soft_delete). [I]
    delete: func(type-id: string, id: object-id) -> result<_, error>;
    /// Bounded bulk delete; fails with `too-many` above the host limit. Returns rows affected. [I]
    delete-where: func(type-id: string, filter: payload) -> result<u64, error>;
    /// True for snapshots returned by `read-only` and for filter/query invocations. [I]
    is-read-only: func() -> bool;
  }

  /// A read-only snapshot for code that runs without a host-opened transaction
  /// (filters, queries). Limited to declared reads for filters.
  read-only: func() -> tx;
}

/// Transactional email. Inside a write transaction the send is deferred until commit.
interface email {
  use types.{error, payload};
  /// `template` is a module- or theme-provided email template id; `data` its encoded context.
  send: func(template: string, to: string, data: payload) -> result<_, error>;
}

/// Background jobs (Postgres SKIP LOCKED queue). Enqueue inside a write tx is transactional.
interface jobs {
  use types.{error, payload};

  record enqueue-options {             // [I]
    run-at-ms: option<u64>,
    idempotency-key: option<string>,
    max-attempts: option<u32>,
    queue: option<string>,
  }

  /// PLAN §8.2 signature.
  enqueue: func(name: string, payload: payload, run-at: option<u64>) -> result<_, error>;
  /// Extended form; returns the job id. [I]
  enqueue-with: func(name: string, payload: payload, opts: enqueue-options) -> result<string, error>;
}

/// Outbound HTTP to allow-listed hosts only. Refused inside interceptors and filters. [I]
interface http-egress {
  use types.{error, payload};
  /// `req` encodes HttpRequest { method, url, headers, body, timeout-ms, auth-secret? };
  /// returns HttpResponse { status, headers, body }. Host checks the allow-list;
  /// the egress proxy enforces it again.
  fetch: func(req: payload) -> result<payload, error>;
}

/// Typed module settings (own module's keys, plus keys granted by `settings:<module>:r`).
interface settings {
  use types.{payload};
  get: func(key: string) -> option<payload>;
}

/// Structured logging, attributed to the module by the host.
interface log {
  use types.{payload};
  /// level: 0 trace, 1 debug, 2 info, 3 warn, 4 error. `fields` is an encoded map.
  emit: func(level: u8, msg: string, fields: payload);
}

/// Permission checks for the current invocation's caller. [I]
interface context {
  use types.{object-id};
  /// Does the caller hold `permission` (optionally on a specific object)?
  can: func(permission: string, scope: option<object-id>) -> bool;
}
```

### 3.2 Guest package and world

```wit
// wit/cms-guest/v1/guest.wit
package cms:guest@1.0.0;

interface handlers {
  use cms:host/types@1.0.0.{error, payload, invocation};
  use cms:host/objects@1.0.0.{tx};

  enum lifecycle-phase { install, migrate, start, stop, uninstall }

  variant interceptor-outcome {
    /// Continue with the payload unchanged.
    proceed,
    /// Continue with a replacement payload of the same schema.
    enrich(payload),
    /// Abort the transaction with a typed domain error.
    veto(error),
  }

  /// Static self-description (contract names + versions handled). The registry builder
  /// cross-checks it against module.toml. [I]
  describe: func() -> payload;

  /// Event delivery (at-least-once). `tx` is a host-opened write transaction.
  on-event: func(inv: invocation, name: string, event-id: string, event: payload, tx: borrow<tx>) -> result<_, error>;

  /// Interceptor inside the caller's transaction.
  run-interceptor: func(inv: invocation, name: string, input: payload, tx: borrow<tx>) -> interceptor-outcome;

  /// Pure filter. Reads only via objects.read-only().
  run-filter: func(inv: invocation, name: string, input: payload) -> result<payload, error>;

  /// Command; host commits on ok, rolls back on err.
  run-command: func(inv: invocation, name: string, input: payload, tx: borrow<tx>) -> result<payload, error>;

  /// Query; reads only via objects.read-only().
  run-query: func(inv: invocation, name: string, input: payload) -> result<payload, error>;

  /// Background job handler (jobs enqueued by this module, and cron jobs from module.toml). [I]
  run-job: func(inv: invocation, name: string, job-id: string, attempt: u32, job: payload, tx: borrow<tx>) -> result<_, error>;

  /// Lifecycle phase. `tx` is write for install/migrate/uninstall, read-only for start/stop.
  lifecycle: func(inv: invocation, phase: lifecycle-phase, from-version: option<string>, tx: borrow<tx>) -> result<_, error>;
}

/// The world every module targets. wit-component drops imports a guest never calls,
/// so no per-module narrowed world is needed (S1); the deployer diffs actual imports
/// against capabilities (§4.3).
world module {
  import cms:host/types@1.0.0;
  import cms:host/objects@1.0.0;
  import cms:host/email@1.0.0;
  import cms:host/jobs@1.0.0;
  import cms:host/http-egress@1.0.0;
  import cms:host/settings@1.0.0;
  import cms:host/log@1.0.0;
  import cms:host/context@1.0.0;

  // WASI: not declared here. Rust std on wasm32-wasip2 adds its own imports
  // (io, clocks, cli stdio/env/exit/terminal; S1 measured). The host links them with
  // an empty WasiCtx and refuses filesystem/sockets at link time.

  export handlers;
}
```

`run-job`, `context`, `count`, `delete`, `delete-where`, `describe`, `enqueue-with` and `error.details` are additions to the PLAN §8.2 draft [I]. They are needed by the PLAN §8.3 guest example (`count`, `delete_where`, `ctx.user_id()`, and a job named `events.send-confirmation` that something must handle).

### 3.3 Host-side runtime rules (from PLAN; values marked [I] are defaults to be tuned in S1)

- **One `Store` per invocation**, created from a pre-linked `InstancePre` with the pooling allocator and CoW heap images (µs-level instantiation [V, wasm-runtime §1]).
- **Epoch interruption** for deadlines (2–3× cheaper than fuel [V]); epoch tick 1 ms [I].
- **Memory cap** per instance: 64 MiB default, manifest may lower, raise only to 256 MiB with approval [I].
- **Async host, sync guest**: host functions are `func_wrap_async`; the guest runs on a fiber and blocks [V]. `async_stack_size` 2 MiB vs `max_wasm_stack` 512 KiB kept apart; `async_stack_zeroing` on [V].
- **WASI**: only clocks and random are linked. No filesystem, sockets, environment or stdin. `stdout`/`stderr`, if imported, are redirected to `log` at debug level [I].
- **Compile**: the deployer compiles `.wasm` with Cranelift itself and caches `.cwasm` in a host-only directory with an HMAC; it never accepts `.cwasm` from outside (`Module::deserialize` is `unsafe` [V]).
- **Payload size**: input/output payloads capped at 1 MiB per crossing [I]; large data goes by id through `objects`.

---

## 4. Capabilities

### 4.1 Grammar

Capabilities are strings in `module.toml` `capabilities = [...]`. [I] ABNF (PLAN gives examples, not a grammar):

```abnf
capability    = objects-cap / email-cap / jobs-cap / http-cap / settings-cap / secret-cap
objects-cap   = "objects:" type-pattern ":" access
type-pattern  = namespace "." ( name / "*" )
access        = "r" / "rw"
email-cap     = "email:send"
jobs-cap      = "jobs"
http-cap      = "http:" hostname [ ":" port ]          ; exact host; no wildcards, no IP literals
settings-cap  = "settings:" module-id ":r"             ; read another module's settings
secret-cap    = "secret:" secret-name                  ; let http-egress inject a named secret
namespace     = ident
name          = ident
module-id     = ident
secret-name   = ident *( "." ident )
ident         = ALPHA *( ALPHA / DIGIT / "_" / "-" )
hostname      = label *( "." label )
```

Examples (from PLAN §8.3): `objects:events.*:rw`, `objects:core.user:r`, `email:send`, `jobs`, `http:api.mapbox.com`.

Always granted, never declared: own settings (`settings.get` on own keys), `log`, `context`, WASI clocks and random [I].

Never grantable, by design: raw SQL, filesystem, sockets, process/env, other modules' secrets, `.cwasm`, core internals (PLAN §11 "no raw-SQL capability").

### 4.2 Validation rules (registry build) [I]

- Wildcards (`ns.*`) are allowed only for the module's **own** namespace. Foreign types must be named exactly.
- `objects:core.user:rw`, `objects:core.role:*`, grants, sessions and secrets tables are **not** exposed as object types at all; user writes go through core commands [I].
- `http:` hosts must be in the site's egress allow-list. Adding a host is a "new egress domain" and needs approval (PLAN §10.7).
- Any change to a module's capability set produces a **capability diff** on the change request, shown prominently at approval (PLAN §10.6).
- A capability for a host interface the module never uses is a warning (least privilege).

### 4.3 Linker enforcement

Two layers:

1. **Compile time** (**required**, [S3](research/spikes/s3-agent.md)): every capability-bearing SDK API (`ctx.email()`, `ctx.http()`, `ctx.jobs()`, …) sits behind an SDK Cargo feature, and the module's `[features]` are generated from `module.toml`. This isn't optional: wit-component keeps every import the SDK itself references, so without features every module built with the SDK imports `cms:host/jobs` and would need the `jobs` capability [V, S3]. Calling an undeclared API is then a compile error the agent sees in `cargo check`.
2. **Link time** (PLAN §8.2, the security layer): the deployer builds a `Linker` per module that defines **only** the interfaces its capabilities allow. If the component imports an interface that wasn't defined, `InstancePre` creation fails and the release is rejected. Instantiation of a module that imports `email` without declaring it fails (task card E9-03). **Verified in S1:** "component imports instance `cms:host/email@1.0.0`, but a matching implementation was not found in the linker". Unused world imports never reach the component, so the deployer first diffs the component's actual imports against `module.toml` and reports any gap in plain words before linking. See the [S1 verdict](research/spikes/s1-wasmtime-host.md).
3. **Call time** (PLAN §8.2):
   - `objects`: every `tx` method checks the type-level grant (`r` for get/find/count, `rw` for create/update/delete/delete-where) and returns `forbidden` otherwise. For user-initiated invocations (command, query) core also applies the caller's permission predicates, so the effective right is caller ∩ module [I].
   - `http-egress`: the host checks the URL host against the module's `http:` capabilities; the egress proxy (Smokescreen [I]) enforces the site allow-list again and blocks private ranges (SSRF).
   - **As built (E11-10, 2026-10-19)** (`cms_core::egress`): there is no separate proxy service; the host enforces it all. Only a host and port a capability names (443/80 unless it gives a port), only `https` (plain `http` only to `CMS_EGRESS_PRIVATE_HOSTS`, for development), no credentials in the URL. The host resolves the name once, refuses it if any address isn't public (loopback, private, link-local and cloud metadata, CGNAT, multicast, documentation, ULA, IPv4-mapped and 6to4 forms), and connects to exactly those addresses, so a DNS answer can't change between the check and the connection. Redirects aren't followed (the module sees the 3xx). At most 10 s, 1 MiB each way, 50 headers; `host`, hop-by-hop, `proxy-*` and `cookie` headers are dropped, `set-cookie` never comes back. `auth_secret` adds the module's own sealed setting as `authorization: Bearer …` when the module holds `secret:<name>`. Filters and interceptors get `forbidden`. `CMS_EGRESS_PROXY` sends everything through a forward proxy where the network requires one; `CMS_EGRESS_RESOLVE` pins names for development. SDK: `ctx.http()` (feature `http`), `MemSite::respond`. Tests: `crates/cms-core/src/egress.rs` (allow-list, address classes, a name resolving to the metadata address), `crates/cms-host/tests/egress.rs` (the `hostile` fixture through the real host: declared host only, the module's `host` header ignored, secret injection, redirect not followed, size cap, private addresses).
   - `secret:` [I]: `fetch` may name a secret to inject as a header; the host injects it after the allow-list check. The guest never sees the secret value.
   - Phase rules: `http-egress` refused in interceptors and filters; writes refused on read-only `tx`; email/jobs refused in filters and queries [I].

| Capability | WIT interfaces linked | Per-call check |
|---|---|---|
| `objects:<t>:r` | `objects` | read methods on `<t>` |
| `objects:<t>:rw` | `objects` | all methods on `<t>` |
| `email:send` | `email` | template belongs to the module or theme [I]; recipient rate limit |
| `jobs` | `jobs` | job name must be declared in the module's `[jobs]` or `subscribes` [I] |
| `http:<host>` | `http-egress` | host allow-list (twice) |
| `settings:<m>:r` | `settings` (always linked) | key namespace |
| `secret:<name>` | — (used via `http-egress`) | secret exists and is bound to this module |
| `objects:<t>:publish` (from [S0](research/spikes/s0-emdash.md)) | `objects` | status transitions to published/unpublished on `<t>`; `rw` alone can't publish |
| `schema:r` (S0) | — (registry read) | read type schemas through the registry |
| `media:r` / `media:rw` / `media:bytes:r` (S0) | `objects` (media handles) [I] | metadata vs original-file bytes (private media, PII) |
| `routes:r` / `routes:rw` (S0) | `objects` (routes) [I] | redirects and route entries |
| `render:inject` (S0) | theme slot contributions | injects scripts/styles into rendered pages; shown prominently in the capability diff (CSP, PCI script integrity) |
| `filter:<contract>` (E08-08) | `[[subscribes.filters]]` for that contract | reshapes a value every visitor sees (navigation, SEO meta); a failure is skipped |
| `filter:<contract>:fail-closed` (E08-08) | the same with `fail_closed = true` | a failure fails the request: a bug can take every public page down, so it's a separate, explicit grant |

There is never an unrestricted network capability: every `http:` host is listed and approved (S0 rejects EmDash's `network:request:unrestricted`). Every capability carries a human-readable label and description in the registry (E08-02) for the approval UI.

Target overhead of all checks: p99 ≤ 5 µs per call (E9-03).

---

## 5. `module.toml` manifest reference

### 5.1 Example

```toml
# modules/events/module.toml
id = "events"
version = "1.4.0"
contract = "cms@1"
license = "Apache-2.0"
description = "Events with venues, RSVPs and capacity checks."   # [I]
language = "rust"                                                # [I] "rust" | "ts" (fallback, §11 of ai-agent.md)
requires = { core = "^1.2", modules = { media = "^1" } }
capabilities = ["objects:events.*:rw", "objects:core.user:r", "email:send", "jobs", "http:api.mapbox.com"]
provides = { object_types = ["events.event", "events.venue", "events.rsvp"],
             commands = ["events.rsvp@1"], queries = ["events.upcoming@1"] }
subscribes = { events = ["user.deleted@1"],
               filters = [{ name = "navigation.items.transform@1", after = ["core.menus"] }],
               interceptors = [{ name = "content.before-save@1", types = ["events.event"] }] }   # interceptors key is [I]
admin = { nav = [{ label = "Events", object_type = "events.event" }] }
theme = { sections = ["sections/upcoming-events.jinja"] }
origin = { kind = "ai", change_request = "cr_01J…" }

[commands."events.rsvp@1"]                 # [I] per-contract details
permission = "authenticated"
input = "RsvpInput"                         # site-types struct names
output = "RsvpOutput"
errors = ["not_found", "event_full", "already_registered"]
destructive = false

[queries."events.upcoming@1"]
permission = "public"
input = "UpcomingInput"
output = "Page<Event>"
cache = { ttl = "60s", tags = ["type:events.event"] }

[jobs]                                       # [I]
"events.send-confirmation" = { max_attempts = 5 }
"events.reminders"         = { cron = "0 9 * * *" }   # cron syntax (PLAN §8.4 wp_schedule_event row)

[settings]                                   # [I] typed settings schema, editable in admin
reminder_hours = { type = "int", default = 24, min = 1 }
mapbox_style   = { type = "text", default = "streets-v12" }

[limits]                                     # [I] may only tighten defaults without approval
memory_mib = 32
command_deadline_ms = 1000
```

`events.rsvp` is added to `provides.object_types` here because the PLAN §8.3 guest code creates `Rsvp` objects; the PLAN example manifest omits it.

### 5.2 Keys

| Key | Required | Meaning |
|---|---|---|
| `id` | yes | Module id; also the namespace for its types and contracts. `[a-z][a-z0-9_]*`. `core.*`, `commerce`, `forms`, `seo`, `email` are reserved for first-party modules. |
| `version` | yes | SemVer of the module. |
| `contract` | yes | Host contract major the module targets: `"cms@1"` (ADR-012). Selects the WIT world. |
| `license` | yes | SPDX id. WordPress-derived conversions must be `GPL-2.0-or-later` (ADR-007). |
| `description`, `language` | no [I] | |
| `requires.core` | yes | SemVer range of core. |
| `requires.modules` | no | Module dependencies (id → range). Cycles fail the build. |
| `capabilities` | yes (may be empty) | §4. |
| `provides.object_types` | if any | Types this module owns (schema files under `schemas/`). |
| `provides.commands`, `provides.queries` | if any | Contracts this module owns (single owner per contract). |
| `provides.events` | if any [I] | Domain events this module emits (registry docs + payload schema). |
| `subscribes.events` | no | Event contracts handled. |
| `subscribes.interceptors`, `subscribes.filters` | no | `{ name, before?, after?, types?, fail_closed? }`. |
| `admin.nav` | no | Admin navigation entries. |
| `theme.sections` | no | Sections the module contributes to themes. |
| `assets` | no [I] | Declarative CSS/JS for public pages (maps `wp_enqueue_scripts`); JS is island JS and needs review. |
| `commands."<name>".label`, `commands."<name>".fields` | no | The command's admin action (E07-04): its name and input form, in field order. Field `type` is one of `text`, `textarea`, `int`, `bool`, `date`, `datetime`, `enum` (needs `options`), `email`, `url`, `uuid`, `ref` (needs `to`); plus `required`, `label`, `help`, `min`, `max`. A `ref` field puts the action on its target type's list and edit screens (prefilled with the item on the edit screen); without one, the action shows on the module's own types. The fields also become the MCP tool's input schema. Validated at registry build. |
| `commands."<name>".minor`, `queries."<name>".minor`, `events."<name>".minor` | no | Additions since the contract's major (E08-10, §7): each added optional field bumps it. |
| `…".deprecated` | no | `{ since = "<core MAJOR.MINOR>", replacement?, note? }`: removable from core `since` + 2 minors, with a major version of the module (§7). |
| `jobs`, `settings`, `limits` | no [I] | Above. |
| `origin` | yes for AI changes | `{ kind = "ai" \| "human" \| "import" \| "eject", change_request?, source? }` (provenance; `source` holds the WordPress plugin slug + licence for conversions [I]). |

---

## 6. Guest code (Rust, `cms-sdk`)

Guests are plain **synchronous** Rust compiled with `cargo build --target wasm32-wasip2` (no cargo-component, which is stalled [V]). `cms-sdk` wraps the pinned wit-bindgen so the agent never writes WIT glue (post-cutoff APIs, RustEvo² 56% → 32.5% [S]).

### 6.1 Macros [I names beyond PLAN's `#[cms::on]` and `#[cms::command]`]

| Macro | Primitive | Signature shape |
|---|---|---|
| `#[cms::on("event@N")]` | event | `fn(E, &Ctx) -> Result<()>` |
| `#[cms::interceptor("name@N")]` | interceptor | `fn(I, &Ctx) -> Result<Intercept<I>>` (`Proceed`, `Enrich(I)`, `Veto(err)`; an `Err` fails closed as `internal`) [as built, E08-07] |
| `#[cms::filter("name@N")]` | filter | `fn(T, &Ctx) -> Result<T>` |
| `#[cms::command("name@N", permission = "...")]` | command | `fn(In, &Ctx) -> Result<Out>` |
| `#[cms::query("name@N")]` | query | `fn(In, &Ctx) -> Result<Out>` |
| `#[cms::job("name")]` | job | `fn(P, &Ctx) -> Result<()>` |
| `#[cms::lifecycle("install" \| "migrate" \| "start" \| "stop" \| "uninstall")]` | lifecycle | `fn(from: Option<String>, ctx: &Ctx) -> Result<()>` |

The macros register handlers in a static table; `cms_sdk::export!()` (generated in `lib.rs` by the module template) implements the `handlers` interface by dispatching on `name`, decoding/encoding payloads with the S1 codec, and mapping `cms_sdk::Error` to WIT `error`.

### 6.2 Example module

```rust
// modules/events/src/lib.rs
use cms_sdk::prelude::*;
use site_types::events::{event, rsvp, Event, EventStatus, Rsvp, RsvpInput, RsvpOutput, UpcomingInput};
use site_types::core::{UserDeleted, NavItems, BeforeSave};

cms_sdk::export!();

// Event (PLAN §8.3)
#[cms::on("user.deleted@1")]
fn on_user_deleted(e: UserDeleted, ctx: &Ctx) -> Result<()> {
    ctx.objects::<Rsvp>().delete_where(rsvp::user_id.eq(e.user_id))?;
    Ok(())
}

// Command (PLAN §8.3)
#[cms::command("events.rsvp@1", permission = "authenticated")]
fn rsvp(input: RsvpInput, ctx: &Ctx) -> Result<RsvpOutput> {
    ctx.tx(|tx| {
        let ev: Event = tx.get(input.event_id)?.ok_or(err!("not_found"))?;
        let taken = tx.count::<Rsvp>(rsvp::event_id.eq(ev.id))?;
        ensure!(ev.capacity.map_or(true, |c| taken < c as u64), "event_full");
        let id = tx.create(Rsvp { event_id: ev.id, user_id: ctx.user_id()?, ..Default::default() })?;
        ctx.jobs().enqueue("events.send-confirmation", &id)?;
        Ok(RsvpOutput { id })
    })
}

// Job handler for the job enqueued above [I]
#[cms::job("events.send-confirmation")]
fn send_confirmation(rsvp_id: ObjectId, ctx: &Ctx) -> Result<()> {
    let r: Rsvp = ctx.objects().get(rsvp_id)?.ok_or(err!("not_found"))?;
    let ev: Event = ctx.objects().get(r.event_id)?.ok_or(err!("not_found"))?;
    ctx.email().send("events/rsvp-confirmation", &r.user_email()?, &ev)?;   // template in modules/events/emails/
    Ok(())
}

// Interceptor: content rule that needs a query [I]
#[cms::interceptor("content.before-save@1")]
fn venue_must_be_open(mut input: BeforeSave<Event>, ctx: &Ctx) -> Outcome<BeforeSave<Event>> {
    if let Some(venue) = &input.record.venue {
        let v = match ctx.tx_current().get(venue.id) { Ok(Some(v)) => v, Ok(None) => return Outcome::veto("venue_missing"), Err(e) => return Outcome::err(e) };
        if v.closed { return Outcome::veto("venue_closed"); }
    }
    if input.record.ends_at.is_none() {
        input.record.ends_at = Some(input.record.starts_at + Duration::hours(2));   // enrich
        return Outcome::Enrich(input);
    }
    Outcome::Proceed
}

// Filter: pure transform of navigation items
#[cms::filter("navigation.items.transform@1")]
fn add_events_link(mut items: NavItems, _ctx: &Ctx) -> Result<NavItems> {
    if !items.iter().any(|i| i.url == "/events") {
        items.push(NavItem::link("Events", "/events"));
    }
    Ok(items)
}

// Query, also used as a declared section query
#[cms::query("events.upcoming@1")]
fn upcoming(input: UpcomingInput, ctx: &Ctx) -> Result<Page<Event>> {
    ctx.objects::<Event>()
        .filter(event::status.eq(EventStatus::Published))
        .filter(event::starts_at.gte(ctx.now()))
        .include(event::venue)
        .order_by(event::starts_at.asc())
        .limit(input.limit.unwrap_or(10).min(50))
        .after(input.cursor)
        .fetch()
}
```

### 6.3 Native unit tests

`cms-sdk` provides `cms_sdk::testing::TestCtx`, a native in-memory implementation of `Ctx` (objects store with rule validation, recorded jobs/emails/egress, permission and capability checks loaded from `module.toml`) [I API]. Tests run with plain `cargo test` in the sandbox: fast and debuggable (PLAN §8.3).

```rust
// modules/events/src/lib.rs (bottom) or tests/unit.rs
#[cfg(test)]
mod tests {
    use super::*;
    use cms_sdk::testing::{TestCtx, fixtures};

    fn ctx() -> TestCtx { TestCtx::from_manifest(include_str!("../module.toml")).as_user("u_alice") }

    #[test]
    fn rsvp_creates_and_enqueues_confirmation() {
        let ctx = ctx();
        let ev = ctx.seed(Event { capacity: Some(2), ..fixtures::published_event() });
        let out = rsvp(RsvpInput { event_id: ev.id }, &ctx).unwrap();
        assert!(ctx.store().exists::<Rsvp>(out.id));
        assert_eq!(ctx.jobs().enqueued_names(), ["events.send-confirmation"]);
    }

    #[test]
    fn rsvp_rejects_when_full_and_rolls_back() {
        let ctx = ctx();
        let ev = ctx.seed(Event { capacity: Some(1), ..fixtures::published_event() });
        ctx.seed(Rsvp { event_id: ev.id, user_id: "u_bob".into(), ..Default::default() });
        let err = rsvp(RsvpInput { event_id: ev.id }, &ctx).unwrap_err();
        assert_eq!(err.code(), "event_full");
        assert_eq!(ctx.store().count::<Rsvp>(), 1);           // tx rolled back
        assert!(ctx.jobs().enqueued().is_empty());             // enqueue rolled back too
    }

    #[test]
    fn anonymous_cannot_rsvp() {
        let ctx = TestCtx::from_manifest(include_str!("../module.toml")).anonymous();
        let ev = ctx.seed(fixtures::published_event());
        assert_eq!(ctx.invoke_command("events.rsvp@1", RsvpInput { event_id: ev.id }).unwrap_err().code(), "forbidden");
    }

    #[test]
    fn nav_filter_is_idempotent() {
        let ctx = ctx();
        let once = add_events_link(NavItems::default(), &ctx).unwrap();
        let twice = add_events_link(once.clone(), &ctx).unwrap();
        assert_eq!(once, twice);
    }

    #[test]
    fn undeclared_capability_is_refused() {
        let ctx = TestCtx::from_manifest(r#"id="t" version="0.1.0" contract="cms@1" license="MIT" requires={core="^1"} capabilities=[]"#);
        assert_eq!(ctx.http().fetch(HttpRequest::get("https://example.com")).unwrap_err().code(), "forbidden");
    }
}
```

**Integration tests** (`modules/<id>/tests/*.rs`) build the `.wasm` and run it in `cms test-host` against a preview Postgres DB in the sandbox, exercising the real WIT boundary, migrations, interceptors and the outbox. Contract tests check that payloads round-trip the registry schemas [I].

---

## 7. Contract versioning and deprecation

From PLAN §8.3 and ADR-012, with mechanics [I]:

- **Names** are `name@major`. Breaking changes need a new major (`events.rsvp@2`).
- **Minor** changes may only add **optional** fields (input and output). The registry records `minor` and `since` per field.
- **Host WIT** is packaged `cms:host@N.x`. Each core release supports the **current and previous** major (Zed-style `since_vN` directories: `wit/cms-host/v1/`, `wit/cms-host/v2/`). A module selects its world by `contract = "cms@N"`.
- **Pinning**: Wasmtime (an LTS line, 24-month support [V]) and wit-bindgen (0.62 [V]) are pinned per core release.
- **Cross-version CI**: fixture modules are compiled against every supported WIT and run in the test host.
  - *As built (E09-13, 2026-10-18):* `cms-host` keeps one bindings module per major and runs both in one process, picking by the manifest's `contract`; a component built against another major than its manifest names fails to load with a message saying so. The host functions are written once and compiled per major (while a major's interfaces match the previous one's), and calls into guests go through version-neutral types (`cms_host::world`), so a new major is a bindings module, an `impl_world!` line and one match arm per entry point. `cms@2` is simulated by `wit-preview-v2/` (every package renumbered `@2.0.0`) behind the `wit-v2-preview` feature of `cms-host`, `cms-sdk` and `cms-core`; production supports `cms@1` only. CI job `wit-versions` (a matrix with and without the feature) builds the `hostile` and `guard` fixtures against both majors and runs them on one host (`crates/cms-host/tests/versions.rs`: commands with transactions, guest errors, traps and an interceptor inside a core save). [I] Not yet: a real second major, and the `since_vN` directory layout (the preview sits beside `wit/` until then).
- **`cms contracts diff`** (CI and the checks gate) compares the new registry with the previous release's: removed contract, removed/renamed field, type change, new required field, or narrowed enum without a major bump → **fail**.
- **Deprecation**: a deprecated contract, field or host function keeps working for **at least two core minor releases** before it can be removed, and removal only happens in a major. During deprecation:
  - `site-types` and `cms-sdk` emit `#[deprecated]`, so `clippy -D warnings` flags new uses in the checks gate [I];
  - the registry and admin "Developer → Contracts" page show the replacement and the earliest removal version;
  - MCP tool descriptions carry a deprecation note [I].
- **Events across majors** [I]: during an overlap the producer emits both `x@1` and `x@2` (one outbox row each), so old and new listeners both work.
- **Module SemVer** follows contract changes: a module that bumps a provided contract major bumps its own major.

**As built (E08-10, 2026-10-18).**

- `module.toml` declares versioning per contract: `minor = N` and `deprecated = { since = "<core MAJOR.MINOR>", replacement = "x@2", note = "…" }` on `[commands."…"]` and `[queries."…"]`, and on a new `[events."…"]` table for emitted events (each key must be in `provides.events`). The registry checks `since` is a core version and `replacement` another contract name, and `registry.json` shows `minor` (when > 0) and `deprecated` with its earliest `removal` (`since` + 2 core minors).
- `cms_core::extension::contracts::diff(old, new)` compares two `registry.json` values. **Breaking**: a contract removed without a deprecation, before its removal version, or without a major version of its owning module; a kind change; `minor` going back; an `input`/`output` type name change; a command input field removed or renamed, retyped (`type`, `to`), made required, an enum option removed, or its `min`/`max` narrowed; a required field added; an optional field added without a minor bump; a deprecation backdated (earlier than the previous registry's core version) or its `since` changed. **Not breaking**: additions, a minor bump, owner or permission changes, a new deprecation, and a contract removed with its whole module (an uninstall, approved on its own) [I]. Interceptor and filter entries are subscriptions to core contracts, not compared.
- `cms contracts diff [--from <registry.json|dir>] [--to <registry.json|dir>]` (default: the active release against `data/site`) prints every finding and exits non-zero on a breaking one. A directory is read like a site checkout or a release (`modules/*/module.toml`, `schemas/`, `modules/*/schemas/`).
- The builder's checks gate runs it between `main` and the change request as the `contracts` step (with the migration dry-run's base checkout); a breaking finding fails the gate.
- Golden fixtures: `crates/cms-core/tests/fixtures/contracts/<case>/{old,new}.json` → `expected.txt` (`crates/cms-core/tests/contracts.rs`; `CMS_UPDATE_GOLDEN=1` rewrites them).
- [I] Not yet: field-level schemas for named `input`/`output` structs and event payloads (the registry only has their type names, so a change inside them isn't caught), per-field `since`, `#[deprecated]` in `site-types`/`cms-sdk`, the admin Contracts page, and core's own contracts (filters, interceptors, host WIT), which change with core releases.

---

## 8. `registry.json`

`.cms/registry.json` is generated at build time (PLAN §8.3) from all `module.toml` files, schemas, first-party modules and theme section schemas. It is the single source for the agent (`registry.lookup`), MCP tool/resource generation, REST/OpenAPI, and the admin Contracts page. Shipped inside each release (`releases/<sha>/registry.json`).

[I] format:

```json
{
  "format": 1,
  "generated_at": "2026-10-13T10:00:00Z",
  "core": { "version": "1.2.0", "contracts": ["cms@1", "cms@2"] },
  "git_sha": "3f2a…",
  "modules": {
    "events": {
      "version": "1.4.0", "contract": "cms@1", "license": "Apache-2.0", "first_party": false,
      "capabilities": ["objects:events.*:rw", "objects:core.user:r", "email:send", "jobs", "http:api.mapbox.com"],
      "requires": { "core": "^1.2", "modules": { "media": "^1" } },
      "origin": { "kind": "ai", "change_request": "cr_01J…" },
      "wasm": { "sha256": "9b1c…", "bytes": 412331 }
    }
  },
  "object_types": {
    "events.event": { "module": "events", "version": 3, "class": "editorial", "hash": "sha256:…",
                      "schema_ref": "#/schemas/events.event", "routes": { "public": "/events/{slug}" } }
  },
  "contracts": {
    "events.rsvp@1": {
      "kind": "command", "minor": 2, "owner": "events", "permission": "authenticated",
      "input":  { "$ref": "#/schemas/RsvpInput" },
      "output": { "$ref": "#/schemas/RsvpOutput" },
      "errors": ["not_found", "event_full", "already_registered"],
      "exposure": { "rest": "POST /api/commands/events.rsvp@1", "mcp": "events_rsvp_v1", "admin": "events.event" },
      "annotations": { "destructive": false, "idempotent": false },
      "docs": "Register the current user for an event. Fails with event_full when capacity is reached.",
      "deprecated": null
    },
    "navigation.items.transform@1": {
      "kind": "filter", "minor": 0, "owner": "core.menus",
      "schema": { "$ref": "#/schemas/NavItems" }, "deadline_ms": 2, "fail_closed": false,
      "subscribers": [
        { "module": "core.menus", "order": 0 },
        { "module": "events", "order": 1, "after": ["core.menus"] }
      ]
    },
    "user.deleted@1": {
      "kind": "event", "minor": 0, "owner": "core.users", "payload": { "$ref": "#/schemas/UserDeleted" },
      "subscribers": [ { "module": "events", "handler": "on_user_deleted" } ]
    }
  },
  "jobs": { "events.send-confirmation": { "module": "events", "max_attempts": 5 },
            "events.reminders": { "module": "events", "cron": "0 9 * * *" } },
  "sections": { "events/upcoming-events": { "module": "events", "cache": "public", "queries": ["events.upcoming@1"] } },
  "schemas": { "RsvpInput": { "type": "object", "required": ["event_id"], "properties": { "event_id": { "type": "string", "format": "uuid" } } } },
  "egress_allow_list": ["api.mapbox.com"]
}
```

Rules [I]: `order` is the solved, deterministic order; the agent's drift check compares this file with code (`describe()` output) and docs; `.cms/manifest.json` is the higher-level site map (modules, themes, routes) for context building ([ai-agent.md §3](ai-agent.md#3-context-retrieval)).

---

## 9. Observability

From PLAN §8.3, with details [I]:

- **Tracing**: one span per invocation, `cms.invoke`, attributes `module.id`, `module.version`, `contract`, `primitive`, `release.id`, `request.id`, `duration_us`, `outcome` (`ok | err:<code> | veto:<code> | trap | deadline`), `mem_peak_bytes`. Host calls (`objects.find`, `http-egress.fetch`) are child spans with SQL fingerprints (no values).
- **Metrics** [I]: per module and contract: invocation count, latency histogram, traps, deadline hits, vetoes, filter skips, retries, dead-letters. Feeds Developer → Health/Performance and the post-release monitor that triggers auto-rollback.
- **Logs**: `log.emit` → structured JSON log with module attribution; per-module rate limit (e.g. 100 lines/s, then sampled) [I]; PII-flagged fields are redacted by the host before writing [I].
- **Traps**: in the sandbox/test host, WASM **coredumps** on trap are captured for the agent and the human (`jobs.inspect`). In production only the backtrace and module/contract are recorded, because coredumps contain guest memory which may hold PII [I].
- **Hook inspector** (post-MVP): per-request view of which contracts fired, in what order, with timings. OpenTelemetry export is post-MVP (PLAN §15).

**As built (E08-11, 2026-10-18).**

- Every call into a module (commands, queries, events, jobs, filters, interceptors, lifecycle phases) runs in an INFO span `cms.invoke` (`cms_host::trace`) with `module.id`, `module.version`, `contract`, `primitive`, `release.id`, `request.id`, then `duration_us`, `outcome` (`ok`, `err:<code>`, `veto:<code>`, `trap`, `deadline`), `attempts` (serialization re-runs included) and `mem_peak_bytes` (the largest linear memory the store granted). A DEBUG `invocation` event repeats the result inside the span for pipelines that drop spans.
- Logs: the guest's `log.emit` lines carry `module` and, from `ctx.log_with(msg, &fields)`, a `fields` JSON map (at most 2 KiB). Each module gets 100 lines a second per process, then one in 100; the number dropped is logged when the second ends (plus the existing 200-line cap per invocation). The admin's log view attributes any event inside a `cms.invoke` span to its module (the host's own warnings, database errors), so its module filter covers them.
- Test: `crates/cms-host/tests/trace.rs` (a capturing subscriber: one span per call with every field, `ok`/`trap`/`deadline`/`err:` outcomes, the guest's structured line inside its span, the log view's module filter). [I] Not yet: host-call child spans with SQL fingerprints, per-contract metrics histograms, and the PII-field redaction for module logs (the log view's redaction applies).

**As built (E09-14, 2026-10-19): coredumps.**

- `EngineConfig::coredumps` (a directory, default `None`) turns on Wasmtime's `coredump_on_trap`. Only `test-host --coredumps <dir>` sets it; the production engine never captures one.
- A trapping command, query, event, job, filter, lifecycle phase or interceptor writes `<dir>/<module>-<name>-<id>.coredump` (a Wasm core dump per the tool-conventions format, readable by `wasmgdb` and similar), and its trap message ends with ` [coredump: <file>]` (`cms_host::coredump_in` reads it back). The dump's own listing of frames and memories stays out of the message.
- `test-host` lists a scenario's dumps in its JSON result (`coredumps`) and records a failed job's error on the job row (`last_error`), as the worker does.
- The checks gate passes each module's `test-host` run its own directory under the change request's target directory, then copies what it finds (at most 10 per module, 64 MiB each, regular files only, no symlinks) into the builder's store next to the artifacts, `<artifacts>/<cr>/<sha>/coredumps/`. The checks report lists them (`coredumps`: module, file, path, sha256, bytes); the step's diagnostics name the same files.
- Tests: `crates/cms-host/tests/host.rs` `a_trap_writes_a_coredump_only_when_asked_to`, `crates/builder/tests/flow.rs` `a_trap_in_a_host_scenario_leaves_its_coredump_in_the_report`.

---

## 10. WordPress hook mapping (full table)

Fidelity scale: **good** = same intent, usually mechanical conversion; **partial** = intent maps but the WordPress behaviour or calling style differs and code must be rewritten; **poor** = only a rough equivalent; **none** = see §11. Rows from PLAN §8.4 are kept verbatim; other native names are [I] unless they appear elsewhere in PLAN.

### 10.1 Core lifecycle and request

| WordPress | Native | Fidelity | Notes |
|---|---|---|---|
| `init`, `plugins_loaded` | module `start` lifecycle | good | (PLAN) No global state to mutate; registrations are declarative in `module.toml`/schemas, so most `init` code disappears. |
| `after_setup_theme` (`add_theme_support`, `register_nav_menus`) | `theme.toml` declarations (supports, menu locations, image variants) | good | Declarative; no code. |
| `wp_loaded` | `start` | poor | Anything relying on "everything else is registered" ordering is unmappable (§11). |
| `parse_request`, `query_vars`, `request` | route table + typed route params | partial | Routes are compiled from schemas and `routes` rows; custom URL vars become route placeholders or query params on a declared query. |
| `template_redirect` | route middleware (`render.page.before` filter → `PageDirectives.redirect`) | good | (PLAN) |
| `template_include` | JSON template selection by route `kind` / type | partial | Template choice is data (`templates/<type>.json`), not code; conditional selection becomes a `render.page.before` directive `template = "…"` [I]. |
| `send_headers`, `wp_headers` | `render.page.before` → `PageDirectives.headers` | good | |
| `shutdown` | jobs / events | poor | Post-response side effects become an event or a job; "run at shutdown" semantics are unmappable (§11). |
| `gettext`, `gettext_with_context`, `ngettext` | i18n catalogue overrides | partial | (PLAN) Static overrides only; computed translations are not supported. |

### 10.2 Content

| WordPress | Native | Fidelity | Notes |
|---|---|---|---|
| `save_post`, `save_post_{type}` | `content.<type>.saved@1` event, or the `content.before-save@1` interceptor | good (semantics chosen explicitly) | (PLAN) Converter must decide: side effect after commit → event; must affect the save → interceptor. |
| `wp_insert_post_data`, `wp_insert_post_empty_content` | `content.before-save@1` interceptor (enrich / veto) | good | Typed record instead of an array. |
| `transition_post_status`, `publish_post`, `{status}_{type}` | `content.<type>.published@1` (and `unpublished`, `trashed`) | good | (PLAN) Payload includes `from_status`. |
| `before_delete_post`, `delete_post`, `deleted_post` | `content.before-delete@1` interceptor; `content.<type>.deleted@1` event | good | |
| `wp_trash_post`, `trashed_post`, `untrashed_post` | `content.<type>.trashed@1`, `restored@1` | good | Trash is a status. |
| `the_content` | `render.content.transform@1` on the AST, or a custom node renderer | partial | (PLAN) HTML-regex filters must be rewritten as AST transforms. |
| `the_title` | `render.field.transform@1` filter (field name + value) [I contract] or a template filter | partial | Many `the_title` callbacks are context-sensitive (`in_the_loop`), which doesn't exist. |
| `the_excerpt`, `get_the_excerpt`, `excerpt_length`, `excerpt_more` | `excerpt` field (schema) + section settings (length, "more" text) | partial | Length/more become settings; arbitrary excerpt rewriting → `render.field.transform@1`. |
| `body_class`, `post_class` | `render.page.before` → `PageDirectives.body_classes`; section settings for per-item classes | good | |
| `pre_get_posts` | `content.query.scope@1` filter on a typed query AST | partial | (PLAN) By-reference mutation of `WP_Query` doesn't map. |
| `posts_where`, `posts_join`, `posts_clauses`, `query` | — | none | §11 (raw SQL mutation). |
| `wp_insert_post` (action) | `content.<type>.created@1` | good | |
| `add_meta_boxes` / `save_post` meta handling | schema field groups (`[admin].groups`) | good for CRUD | (PLAN: `add_meta_box`) |
| `register_post_type`, `register_taxonomy`, `register_meta` (in `init`) | schema TOML files | good | Persistent declarations instead of runtime registration. |
| `shortcode` (`add_shortcode`) | rich-text custom node + renderer, or a section/block | partial | Migration maps known shortcodes; unknown ones are flagged (PLAN §12.1). |

### 10.3 Theme, assets, menus, widgets

| WordPress | Native | Fidelity | Notes |
|---|---|---|---|
| `wp_enqueue_scripts` | declarative `assets` | good | (PLAN) JS is island JS, reviewed, under CSP. |
| `wp_head`, `wp_footer` | typed theme slot contributions | good | (PLAN) Slots `head` / `body_end` accept typed items (meta tags, link tags, JSON-LD, island mounts), never raw echoed HTML [I item types]. |
| `wp_nav_menu_items` | `navigation.items.transform@1` | partial | Native filter works on typed items, not an HTML `<li>` string; string-manipulating callbacks must be rewritten. |
| `wp_nav_menu_objects`, `wp_get_nav_menu_items` | `navigation.items.transform@1` | good | Typed item list. |
| `nav_menu_css_class`, `nav_menu_link_attributes` | item fields in `NavItems` (`classes`, `attrs`) via the same filter | good | |
| `widgets_init`, `register_sidebar`, `dynamic_sidebar` | sections in JSON templates / section groups | partial | Widgets are deferred (PLAN §3). Widget areas import as section groups; widget logic becomes sections. |
| `customize_register` | theme settings in `theme.toml` / section schemas, edited in the visual editor | poor | Customizer is deferred; settings map, live-preview JS does not. |
| `intermediate_image_sizes`, `add_image_size` | image variant declarations in `theme.toml` (on-demand variants) | good | |
| `wp_get_attachment_image_attributes`, `wp_calculate_image_srcset` | media renderer settings | partial | srcset is generated by core; overrides limited to declared settings. |

### 10.4 Admin

| WordPress | Native | Fidelity | Notes |
|---|---|---|---|
| `admin_menu` | manifest `admin.nav` | good for CRUD | (PLAN) |
| `admin_init` | `start` lifecycle / command | poor | Admin-only side effects become commands triggered by UI actions. |
| `admin_enqueue_scripts` | custom admin components (sandboxed iframe, post-MVP) | poor | MVP admin is generated from schemas; no arbitrary admin JS. |
| `admin_notices` | `admin.notices@1` query returning typed notices [I] | partial | |
| `manage_{type}_posts_columns`, `manage_{type}_posts_custom_column` | schema `[admin].list_columns` | good | Computed columns → a query field [I]. |
| `bulk_actions-{screen}`, `handle_bulk_actions-{screen}` | commands that accept a list of ids, shown as admin bulk actions | good | |
| `plugin_action_links` | — | none needed | Module settings page is generated from `[settings]`. |
| `register_activation_hook`, `register_deactivation_hook`, `register_uninstall_hook` | `install`, `stop`, `uninstall` lifecycle | good | `dbDelta` tables become schemas + migrations. |

### 10.5 REST and auth

| WordPress | Native | Fidelity | Notes |
|---|---|---|---|
| `rest_api_init` + `register_rest_route` | command / query (REST generated automatically) | good | (PLAN) Also become MCP tools. |
| `rest_prepare_{type}` | output schema + field visibility; computed fields via a query | partial | No per-response mutation hook; payloads are typed. |
| `rest_pre_dispatch`, `rest_authentication_errors` | auth-provider contract / route middleware | partial | |
| `authenticate` | auth-provider contract | partial | (PLAN) Auth is a first-party module; custom providers implement a contract, not a filter chain. |
| `wp_authenticate_user` | `auth.before-login@1` interceptor (veto: e.g. unverified account) [I] | good | |
| `wp_login` | `user.logged-in@1` event [I] | good | |
| `wp_logout` | `user.logged-out@1` event [I] | good | |
| `wp_login_failed` | `user.login-failed@1` event [I] | good | Also in the audit log by default. |
| `login_form`, `login_enqueue_scripts`, `login_head` | login page sections in the theme | partial | Extra login fields require an auth-provider contract. |
| `login_redirect`, `logout_redirect` | auth settings + `auth.login.redirect@1` filter [I] | good | |
| `user_register` | `user.registered@1` | good | (PLAN) |
| `profile_update` | `user.updated@1` event [I] | good | |
| `delete_user`, `deleted_user` | `user.deleted@1` | good | Event named in PLAN §8.3. |
| `retrieve_password`, `lostpassword_post`, `password_reset` | core reset flow + `user.password-reset@1` event [I] | partial | Flow itself is not overridable (security-critical, C3). |
| `wp_mail`, `wp_mail_from`, `phpmailer_init` | email subsystem settings + templates | partial | Pluggable `wp_mail` overrides are unmappable (§11). Transport is configured, not coded. |

### 10.6 Media

| WordPress | Native | Fidelity | Notes |
|---|---|---|---|
| `wp_handle_upload_prefilter` | `media.before-upload@1` interceptor (veto) [I] | good | |
| `add_attachment` | `media.uploaded@1` event | good | |
| `wp_generate_attachment_metadata` | `media.processed@1` event [I] | partial | Variants are on-demand, so there is no "all sizes generated" moment. |
| `upload_mimes` | media settings (allowed types) | good | SVG always sanitised. |

### 10.7 Cron

| WordPress | Native | Fidelity | Notes |
|---|---|---|---|
| `wp_schedule_event`, `cron_schedules` | `jobs` with cron syntax | good | (PLAN) Real queue with retries and dead-letter (WP-Cron has none [V]). |
| custom action fired by cron | `#[cms::job]` handler | good | |
| `wp_schedule_single_event` | `jobs.enqueue(name, payload, run-at)` | good | |

### 10.8 Comments (M10)

| WordPress | Native | Fidelity | Notes |
|---|---|---|---|
| `preprocess_comment` | `comments.before-create@1` interceptor [I] | good | |
| `pre_comment_approved` | `comments.moderate@1` filter returning a status [I] | good | |
| `comment_post`, `wp_insert_comment` | `comments.comment.created@1` event [I] | good | |
| `transition_comment_status`, `wp_set_comment_status` | `comments.comment.status-changed@1` [I] | good | |
| `comment_text` | `render.content.transform@1` (comment AST) | partial | Same HTML-regex caveat as `the_content`. |

### 10.9 Options and settings

| WordPress | Native | Fidelity | Notes |
|---|---|---|---|
| `update_option_{name}`, `updated_option` | `settings.changed@1` event [I] | good | |
| `option_{name}`, `pre_option_{name}` | — | none | §11. |

### 10.10 WooCommerce (M9; contracts owned by first-party `commerce`)

| WordPress / WooCommerce | Native | Fidelity | Notes |
|---|---|---|---|
| `woocommerce_before_calculate_totals`, `woocommerce_cart_calculate_fees` | steps in `commerce.pricing.pipeline@1` | partial | (PLAN) Ordered steps on a typed cart with integer minor units; mid-calculation mutation of the cart object doesn't map. Verified by golden totals. |
| `woocommerce_payment_gateways` | `commerce.payment-provider@1` | partial (hosted providers only) | (PLAN) |
| `woocommerce_add_to_cart_validation` | `commerce.cart.validate@1` interceptor [I] | good | |
| `woocommerce_checkout_process`, `woocommerce_after_checkout_validation` | `commerce.order.validate@1` interceptor | good | Contract named in PLAN §8.1. |
| `woocommerce_checkout_fields` | checkout field schema (extends the order record schema) [I] | partial | Field arrays become schema fields. |
| `woocommerce_checkout_order_processed`, `woocommerce_new_order` | `commerce.order.created@1` | good | |
| `woocommerce_order_status_changed`, `woocommerce_order_status_{status}` | `commerce.order.status-changed@1` [I] | good | |
| `woocommerce_payment_complete` | `commerce.order.paid@1` [I] | good | Driven by idempotent webhooks. |
| `woocommerce_order_refunded`, `woocommerce_create_refund` | `commerce.order.refund@1` command + `commerce.order.refunded@1` event [I] | good | |
| `woocommerce_product_get_price`, `woocommerce_get_price_html` | pricing pipeline step (price) + theme template (HTML) | partial | Price logic and price display are separated. |
| `woocommerce_package_rates`, `woocommerce_shipping_methods` | `commerce.shipping-provider@1` + rates filter [I] | partial | |
| `woocommerce_email_classes`, `woocommerce_email_*` | commerce email templates | partial | Templates map; PHP email classes do not. |
| `woocommerce_product_query` | `content.query.scope@1` on product queries | partial | Same as `pre_get_posts`. |
| Action Scheduler (`as_schedule_*`) | `jobs` | good | |

---

## 11. Hooks that cannot be mapped faithfully

| Hook / pattern | Why not |
|---|---|
| `all` | Fires for every hook with untyped arguments; there is no global hook bus to observe. **Replaced by tracing** (PLAN). |
| Pluggable function overrides (`wp_hash_password`, `wp_mail`, `wp_authenticate`, `wp_redirect`…) | They work because `pluggable.php` loads after plugins and checks `function_exists` ([wordpress-audit §1](research/wordpress-audit.md#1-bootstrap-and-request-lifecycle-v), line 624). Our core functions are compiled and security-critical (C3, C4); behaviour changes go through declared contracts or upstream. |
| `query`, `posts_where`, `posts_clauses`, `posts_join`, `posts_orderby`, `posts_request` | They mutate raw SQL strings. We have no raw-SQL capability (PLAN §11) and queries are compiled from a typed AST with injected permission predicates; string mutation would bypass both. Use `content.query.scope@1` on the AST. |
| `echo` / output buffering (`ob_start` tricks, actions that print HTML) | Rendering is template-driven and streaming; there is no output buffer to write into. Contributions must be typed slot items or sections. |
| Mutation of globals (`$post`, `$wp_query`, `$wp_rewrite`, `$wp_filter`) | No globals exist; each invocation gets its own `Store` and typed inputs. |
| Side effects in `shutdown` | The response may already be streamed and the process may be any node; work must be an event or a job with retries. |
| `option_{name}` / `pre_option_*` arbitrary overrides | Settings are typed and cached per release; letting code rewrite any setting at read time would make config non-deterministic and unauditable. Use a declared setting or a filter the owning module offers. |
| Tricks that depend on `wp_loaded` ordering (late `remove_action`, priority `PHP_INT_MAX` to "run last") | Ordering is declared (`before`/`after`) and solved at build time; there is no runtime "last". |
| Hook names computed at runtime without bound (`do_action("my_plugin_{$anything}")`) | Every contract must exist in the registry with a schema. Bounded families (`save_post_{type}`) map to parameterised contracts; unbounded ones can't be typed. |
| `remove_action` / `remove_filter` targeting another plugin's callback | Modules can't unregister each other. The equivalent is configuration of the other module or ordering + an enriching interceptor; disabling another module's subscription is a site-level setting [I]. |
| `doing_filter`, `current_filter`, `did_action` introspection | No global hook stack; handlers get their contract name and invocation context. |
| `map_meta_cap`, `user_has_cap` dynamic capability rewriting | Permissions are declared and resource-scoped grants are data; code cannot rewrite the permission check (security boundary). |

---

## 12. Open items [I]

- S1 (done, [S1 verdict](research/spikes/s1-wasmtime-host.md)): codec is CBOR (minicbor-serde); `borrow<tx>` in exports works with async host functions and real Postgres transactions; instantiate + call p50 32 µs on macOS, Linux p99 pending.
- S3: whether the macro surface above is what the agent uses reliably; error-message quality from `cms-sdk`.
- Whether interceptors on records should default fail-closed for *all* errors (current proposal) or be configurable.
