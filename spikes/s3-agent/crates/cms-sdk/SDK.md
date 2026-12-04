# cms-sdk 0.1 reference (pinned for the agent)

Site modules are plain synchronous Rust compiled to `wasm32-wasip2`. You never write async code, threads, filesystem or network access: the host does all I/O. Everything you need comes from `cms_sdk::prelude::*` plus the generated `site_types` crate.

## Module layout

```
modules/<id>/
  module.toml      # id, capabilities, provides; not editable by the agent
  Cargo.toml       # deps: cms-sdk (features = capabilities), site-types, serde; not editable
  src/lib.rs       # handlers + cms::export! { ... }
  tests/*.rs       # native tests using cms_sdk::testing::MemSite
```

Capabilities in `module.toml` turn on SDK features. `ctx.jobs()` exists only when the module declares `jobs`. Calling an API you didn't declare is a compile error.

## Handlers

```rust
use cms_sdk::prelude::*;
use site_types::events::{Event, Rsvp, rsvp};   // generated types + field constants

#[derive(Debug, Serialize, Deserialize)]
pub struct RsvpInput { pub event_id: ObjectId }

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct RsvpOutput { pub id: ObjectId }

/// A command: a named, permissioned write. Exposed as REST, admin action and MCP tool.
#[cms::command("events.rsvp@1", permission = "authenticated")]
pub fn rsvp(input: RsvpInput, ctx: &Ctx) -> Result<RsvpOutput> { ... }

/// An event subscriber: runs after the triggering transaction commits (at-least-once).
#[cms::on("user.deleted@1")]
pub fn on_user_deleted(e: UserDeleted, ctx: &Ctx) -> Result<()> { ... }

// Exactly once per module, at the crate root, listing every handler:
cms::export! {
    commands: [rsvp],
    events: [on_user_deleted],
}
```

- Handler signature is always `fn(input: T, ctx: &Ctx) -> Result<O>`. `T` and `O` derive `Serialize`/`Deserialize`. Payloads travel as CBOR, so this is all you need.
- Contract names are `module.thing@major`.
- Every handler you list in `cms::export!` must have the matching attribute.

## Ctx

| Method | Meaning |
|---|---|
| `ctx.user_id() -> Result<ObjectId>` | The signed-in user; `Err(code "unauthenticated")` for anonymous callers |
| `ctx.locale() -> &str` | Request locale |
| `ctx.tx(\|tx\| { ... })` | Run reads and writes in the invocation transaction. Returning `Err` rolls back everything, including enqueued jobs |
| `ctx.objects::<T>().delete_where(filter)`, `.count(filter)` | Single-type shortcuts outside `tx` |
| `ctx.jobs().enqueue(name, &payload)` | Queue a background job (feature `jobs`). Transactional: delivered only if the invocation commits |
| `ctx.log(msg)` | Structured log line, attributed to the module |

**Concurrency.** The host runs each command in a SERIALIZABLE transaction and re-runs the whole handler if Postgres reports a conflict. A "read count, then insert if below limit" check inside `ctx.tx` is therefore safe under concurrent requests, with no locks needed. Keep handlers deterministic (same input and same data give the same writes) and free of side effects outside `ctx`.

## Tx

| Method | Returns |
|---|---|
| `tx.get::<T>(id)` | `Result<Option<T>>`; `None` if missing or not visible |
| `tx.count(filter)` | `Result<u64>`; the type comes from the filter |
| `tx.find(filter)` | `Result<Vec<T>>`, bounded by the host |
| `tx.create(&value)` | `Result<ObjectId>`. The `id`/`version` you pass are ignored and assigned by the host. Start from `T { field: ..., ..Default::default() }` |
| `tx.update::<T, _>(id, &patch, expected_version)` | `Result<()>`; `Err("conflict")` if the version moved. Use the generated `TPatch` struct |
| `tx.delete_where(filter)` | `Result<u64>`, rows deleted |

**Filters** are built from the generated field constants, so they type-check: `rsvp::event.eq(Ref::new(&event.id))`, `event::starts_at.gte(now)`. Operators are `eq`, `ne`, `gte` and `lte`. One predicate per call in this version.

## Generated types (`site_types`)

- Each object type is a struct (`site_types::events::Event`) with `id: ObjectId` and `version: u32`. Editorial types also have `status: Status` and `locale: String`.
- Optional fields are `Option<_>`. References are `Ref<T>` (`Ref::new(id)`, `.id`). `DateTime` is Unix milliseconds (`i64`).
- A module per type holds field constants for filters: `site_types::events::rsvp::{event, user, guests}`.
- `Status` values are `Draft`, `Pending`, `Private`, `Scheduled`, `Published`, `Archived` and `Trash`. Treat anything other than `Published` as not open to the public.

## Errors

```rust
Err(err!("not_found"))                                   // code only
Err(err!("not_found", "event {} does not exist", id))    // code + message
ensure!(taken < capacity, "event_full", "event {} is full", id);  // early return
let ev = tx.get::<Event>(&id)?.ok_or(err!("not_found"))?;
```

`code` is stable and machine-readable: snake_case, e.g. `not_found`, `forbidden`, `unauthenticated`, `conflict`, `validation_failed`, or a domain code like `event_full`. Callers match on it, so use the codes the task specifies exactly. `?` propagates SDK errors.

## Testing (native, `cargo test`)

```rust
use cms_sdk::testing::MemSite;
use cms_sdk::types::{Ref, Status, decode};
use site_types::events::{Event, Rsvp};
use my_module::*;   // the module crate's public items (package name = module id)

#[test]
fn rsvp_works() {
    let site = MemSite::new();
    let ev = site.insert(&Event { title: "Meetup".into(), status: Status::Published, capacity: Some(1), ..Default::default() });
    let out = site.invoke(Some("user-1"), |ctx| rsvp(RsvpInput { event_id: ev.clone() }, ctx)).unwrap();
    let saved: Rsvp = site.get(&out.id).unwrap();
    assert_eq!(saved.user, Ref::new("user-1"));
    let jobs = site.jobs();                       // Vec<(name, CBOR payload)>
    assert_eq!(jobs[0].0, "some.job");
    let payload: MyJob = decode(&jobs[0].1).unwrap();
}
```

- `site.insert(&value) -> ObjectId` seeds data.
- `site.invoke(user, |ctx| handler(input, ctx))` runs with host semantics: on `Err`, every write and job is rolled back.
- `site.get::<T>(id)`, `site.all::<T>()` and `site.jobs()` inspect state.
- Handlers are ordinary functions, so call them directly inside `invoke`.

## Rules

- Never `unwrap`/`expect`/`panic!` in handlers: a panic traps and the host rolls back, but the caller only sees an internal error. Return a typed error.
- No `std::fs`, `std::net`, `std::thread`, `std::time::SystemTime` or randomness. Pass time in through inputs or the data.
- Keep `pub` the input/output types and handlers that tests need.
- Code must pass `cargo clippy -- -D warnings`.
