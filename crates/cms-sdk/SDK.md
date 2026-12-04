# cms-sdk 0.1 reference (pinned for the agent)

<!-- E09-12: this file is the SDK docs bundle the agent gets in context. Keep it under 20k tokens. -->

Site modules are plain synchronous Rust compiled to `wasm32-wasip2`. You never write async code, threads, filesystem or network access: the host does all I/O. Everything you need comes from `cms_sdk::prelude::*` plus the generated `site_types` crate.

## Module layout

```
modules/<id>/
  module.toml      # id, capabilities, provides; not editable by the agent
  Cargo.toml       # deps: cms-sdk (features = capabilities), site-types, serde; not editable
  src/lib.rs       # handlers + cms::export! { ... }
  tests/*.rs       # native tests using cms_sdk::testing::MemSite
```

Capabilities in `module.toml` turn on SDK features: `jobs` gives `ctx.jobs()`, `email:send` gives `ctx.email()`, `http:<host>` gives `ctx.http()`. Calling an API you didn't declare is a compile error, and the host refuses to load a module whose compiled code uses an interface it didn't declare.

Each module is built in its own `cargo build -p <id>`, so one module's features never leak into another.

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

/// A query: a named read on a read-only snapshot. Writes, jobs and email are refused.
#[cms::query("events.attendees@1", permission = "events.manage")]
pub fn attendees(input: AttendeesInput, ctx: &Ctx) -> Result<AttendeesOutput> { ... }

/// An event subscriber: runs after the triggering transaction commits (at-least-once).
#[cms::on("user.deleted@1")]
pub fn on_user_deleted(e: UserDeleted, ctx: &Ctx) -> Result<()> { ... }

/// A background job, queued with `ctx.jobs().enqueue("events.send-confirmation", &payload)`.
/// Declare it under `[jobs]` in module.toml. Runs after commit, retried on failure.
#[cms::job("events.send-confirmation")]
pub fn send_confirmation(job: SendConfirmation, ctx: &Ctx) -> Result<()> { ... }

/// An interceptor: runs inside someone else's save of an object, in their
/// transaction, before validation. Proceed, enrich (change `data`) or veto.
/// Subscribe in module.toml with the types it runs for:
///   [[subscribes.interceptors]]
///   name = "content.before-save@1"
///   types = ["events.event"]          # needs objects:<type>:rw
#[cms::interceptor("content.before-save@1")]
pub fn check_event(mut save: BeforeSave, ctx: &Ctx) -> Result<Intercept<BeforeSave>> {
    if save.data.get("capacity").and_then(|v| v.as_i64()) == Some(0) {
        return Ok(Intercept::Veto(err!("no_capacity", "an event needs at least one place")));
    }
    save.data.insert("extra".into(), serde_json::json!({ "checked": true }));
    Ok(Intercept::Enrich(save))
}

/// A filter: a pure transform core runs on a value before using it, same type
/// in and out. Read-only snapshot (writes, jobs and email are refused), 10 ms.
///   [[subscribes.filters]]
///   name = "navigation.items.transform@1"   # or "seo.meta.transform@1" (SeoMeta)
///   # needs the capability "filter:navigation.items.transform@1"
#[cms::filter("navigation.items.transform@1")]
pub fn add_events_link(mut items: Vec<NavItem>, ctx: &Ctx) -> Result<Vec<NavItem>> {
    if !items.iter().any(|i| i.path == "/events") {
        items.push(NavItem::link("Events", "/events"));
    }
    Ok(items)
}

/// A lifecycle phase: install (first activation), migrate (`from` = old
/// version), start/stop (every release swap, read-only), uninstall.
#[cms::lifecycle("install")]
pub fn seed(_from: Option<String>, ctx: &Ctx) -> Result<()> { ... }

// Exactly once per module, at the crate root, listing every handler:
cms::export! {
    commands: [rsvp],
    queries: [attendees],
    events: [on_user_deleted],
    jobs: [send_confirmation],
    interceptors: [check_event],
    filters: [add_events_link],
    lifecycle: [seed],
}
```

- Interceptors (`content.before-save@1`, `content.after-save@1`) have a 5 ms budget, including their reads and writes: keep them small. `data` is the save's input (only the changed fields for an update); you can't change `status`, `published_at`, `author_id`, `version` or `locale`. `content.after-save@1` gets the saved `object` and can only proceed or veto. A veto reaches the caller as a 422 with your code; any `Err` stops the save too, as an internal error. Your interceptor's own writes are intercepted as well (at most 3 levels deep).
- Filters (`navigation.items.transform@1` with `Vec<NavItem>`, `seo.meta.transform@1` with `SeoMeta`, both in `cms_sdk::contracts`) must return the same shape: links are site paths, `#…`, http(s) or `mailto:`; SEO `image` can't change. A filter that errors, traps, takes over 10 ms or returns something else is skipped (the value passes through unchanged) unless the subscription says `fail_closed = true` (capability `filter:<contract>:fail-closed`), which fails the page instead. SEO `canonical` stays on the page's own origin. The same input runs once per request.

- Handler signature is always `fn(input: T, ctx: &Ctx) -> Result<O>`. `T` and `O` derive `Serialize`/`Deserialize`. Payloads travel as CBOR, so this is all you need.
- Contract names are `module.thing@major`; job names are `module.do-something`. Both start with the module id.
- Every handler you list in `cms::export!` must have the matching attribute.

## Ctx

| Method | Meaning |
|---|---|
| `ctx.user_id() -> Result<ObjectId>` | The signed-in user; `Err(code "unauthenticated")` for anonymous callers |
| `ctx.locale() -> &str` | Request locale |
| `ctx.now() -> DateTime` | The invocation's clock (Unix ms), fixed for the whole call |
| `ctx.tx(\|tx\| { ... })` | Run reads and writes in the invocation transaction. Returning `Err` rolls back everything, including enqueued jobs and emails |
| `ctx.objects::<T>().get(id)`, `.find(filter)`, `.count(filter)`, `.delete_where(filter)` | Single-type shortcuts outside `tx` |
| `ctx.jobs().enqueue(name, &payload)` | Queue a background job (feature `jobs`). Transactional: delivered only if the invocation commits |
| `ctx.email().send(template, to, &data)` | Queue an email (feature `email`), sent after commit. `to` is an address, or `"user:<id>"` to reach a user without seeing their address |
| `ctx.http().get(url)`, `.post_json(url, &body)`, `.send(&HttpRequest)` | Outbound HTTPS (feature `http`) to the hosts the `http:<host>` capabilities name only; anything else is `Err("egress_denied")`. Returns `HttpResponse { status, headers, body }` (`.json::<T>()`, `.text()`, `.header(name)`); a 4xx/5xx is still `Ok`. Redirects aren't followed; 10 s and 1 MiB at most. Not transactional, so call it from a job. `HttpRequest { auth_secret: Some("name".into()), .. }` makes the host add a stored secret as a bearer token (needs `secret:<name>`); the module never sees it. Filters and interceptors can't use it |
| `ctx.setting::<T>(key)` | `Result<Option<T>>`: a setting declared under `[settings]`, or its default |
| `ctx.log(msg)`, `ctx.warn(msg)`, `ctx.log_with(msg, &fields)` | Log line, attributed to the module; `log_with` adds structured fields (any `Serialize` struct). `println!` also lands in the log |

**Concurrency.** The host runs each command in a SERIALIZABLE transaction and re-runs the whole handler if Postgres reports a conflict. A "read count, then insert if below limit" check inside `ctx.tx` is therefore safe under concurrent requests, with no locks needed. Keep handlers deterministic (same input and same data give the same writes) and free of side effects outside `ctx`.

## Tx

| Method | Returns |
|---|---|
| `tx.get::<T>(id)` | `Result<Option<T>>`; `None` if missing or not visible |
| `tx.count(filter)` | `Result<u64>`; the type comes from the filter |
| `tx.find(filter)` | `Result<Vec<T>>`, at most 1,000 (`Err("too_many")` above) |
| `tx.create(&value)` | `Result<ObjectId>`. The `id`/`version` you pass are ignored and assigned by the host. Start from `T { field: ..., ..Default::default() }` |
| `tx.update::<T, _>(id, &patch, expected_version)` | `Result<()>`; `Err("conflict")` if the version moved. Use the generated `TPatch` struct |
| `tx.delete::<T>(id)` | `Result<()>`. Editorial items go to the trash; records are soft-deleted |
| `tx.delete_where(filter)` | `Result<u64>`, items deleted (at most 1,000; `Err("too_many")` above) |

**Grants.** A module reads and writes only the types its `objects:` capabilities name (`Err("forbidden")` otherwise). Creating, publishing, unpublishing or deleting a *published* item needs `objects:<type>:publish`; `rw` alone works on drafts.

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
- `site.get::<T>(id)`, `site.all::<T>()`, `site.jobs()` and `site.emails()` inspect state; `site.set_setting(key, &value)` and `site.set_now(ms)` set inputs.
- `site.respond(url, HttpResponse { status: 200, body: b"...".to_vec(), ..Default::default() })` answers `ctx.http()` for exactly that URL (others get `egress_denied`); `site.requests()` lists what was sent.
- Handlers are ordinary functions, so call them directly inside `invoke`.

## Host scenarios (`tests/host.toml`)

The gate runs these against Postgres with the module built for wasm, as the site runs it: transactions, permissions, interceptors and concurrency. Each scenario seeds users and objects, then runs steps; `"$name"` is a seeded user's or object's id.

```toml
[[scenario]]
name = "one place per user, capacity holds under concurrency"
users = [{ name = "alice" }, { name = "u", count = 50 }]   # u1..u50; role = "author" by default
objects = [
  { name = "open", type = "events.event", data = { title = "Open", starts_at = "2027-01-15T09:30:00Z", status = "published" } },
  { name = "ev", type = "events.event", data = { title = "Popular", starts_at = "2027-01-15T09:30:00Z", capacity = 10, status = "published" } },
]

[[scenario.steps]]
command = "events.rsvp@1"                        # or query = "…", or event = "…"
as = "alice"
input = { event_id = "$open" }

[[scenario.steps]]
command = "events.rsvp@1"
as = "alice"
input = { event_id = "$open" }
expect = "already_registered"                    # "ok" (the default) or an error code

[[scenario.steps]]
command = "events.rsvp@1"
parallel_as = "u*"                               # once per matching user, all at once
input = { event_id = "$ev" }
expect_ok = 10
expect_errors = { event_full = 40 }

[[scenario.steps]]
count = { type = "events.rsvp", field = "event", value = "$ev", equals = 10 }
run_jobs = true                                  # runs each queued job of the module once
emails_to = { user = "alice", equals = 1 }       # or emails = N for the module's total so far
```

Two more kinds of step, for a module with an interceptor or a filter:

```toml
[[scenario.steps]]
create = { type = "events.event", data = { title = "x", starts_at = "2027-01-15T09:30:00Z", status = "published" }, name = "ev2" }
expect = "venue_required"                        # a write through the type's interceptors

[[scenario.steps]]
filter = { contract = "navigation.items.transform@1", input = [{ title = "Home", path = "/", children = [] }], contains = [{ path = "/events" }] }
```

A successful call can check its result with `output = { count = 1 }` (keys it must have). `filter` also takes `equals` (the whole output) and `lacks`. Objects and `create`s are written as an admin unless the step has `as`.

## Rules

- Never `unwrap`/`expect`/`panic!` in handlers: a panic traps and the host rolls back, but the caller only sees an internal error. Return a typed error.
- No `std::fs`, `std::net`, `std::thread`, `std::time::SystemTime` or randomness: use `ctx.now()` and `ctx.http()`. The host refuses modules that import the filesystem or sockets.
- Handlers have a time limit (1 s for commands and queries by default, `[limits] command_deadline_ms`). An endless loop is stopped and rolled back.
- Keep `pub` the input/output types and handlers that tests need.
- Code must pass `cargo clippy -- -D warnings`.
