# ADR-004: Typed extension contract with five primitives (events, interceptors, filters, commands, queries)

- **Status:** Accepted, 2026-10-13
- **Related:** [PLAN §8](../PLAN.md), [ADR-001](0001-rust-core-wasm-modules.md), [ADR-012](0012-wit-versioning.md)

## Context

WordPress hooks are integer priority buckets over global, mutable state [V]. Their problems:

- untyped arguments and return values
- "priority wars" between plugins
- dynamic hook names that defeat static analysis
- actions that `echo`
- no record of which plugin owns a callback
- no split between pure filters and side effects

An AI agent needs contracts it can discover and check. The host needs to know what a module may touch, and whether a callback runs inside a transaction.

## Decision

Extensions use **five typed, versioned primitives** (`name@major`):

| Primitive | Semantics | Ordering | Errors |
|---|---|---|---|
| **Event** | Fact delivered after commit via outbox → job queue. At-least-once; idempotent on `event.id`. | unordered; retries with backoff; dead-letter | isolated per listener |
| **Interceptor** | Sync, inside the transaction through a host-held handle. Vetoes or enriches. 5 ms deadline. | explicit `before/after` by module id, topologically sorted; cycles or conflicts fail the build | veto → typed domain error |
| **Filter** | Pure transform `(input) → output` of the same schema. Only declared read queries. 10 ms wall-clock deadline (2 ms originally; raised after S6). | before/after, then module id | trap → skip + warn (fail-closed configurable) |
| **Command** | Named, permissioned write. Exposed automatically as REST, admin action, MCP tool and agent tool. | single owner | typed result/error |
| **Query** | Named, cacheable read, exposed the same way | single owner | — |

- **Lifecycle phases:** install, migrate, start, stop, uninstall (with a data-retention choice). `render.page.before` is route middleware, never an echo.
- **Host interfaces are WIT** (`cms:host@1`): `objects` (a `tx` resource), `email`, `jobs`, `http-egress`, `settings`, `log`.
- **Capabilities are enforced structurally.** The linker provides only the imports a manifest declares. `objects` checks type-level grants on every call. `http-egress` is checked against the allow-list, and the egress proxy checks it again.
- **Payloads** are `list<u8>` encoded with `site-types` serde structs (codec chosen in S1). The WIT stays stable while schemas change.
- **Registry.** `.cms/registry.json` is generated at build time and read by the agent, MCP and the admin "Contracts" page.
- **Contract versions.** A minor version may only add optional fields. `cms contracts diff` runs in CI.
- **WordPress hooks** map onto these primitives where possible ([PLAN §8.4](../PLAN.md)). Raw-SQL filters, pluggable overrides, output buffering and global mutation are listed as impossible to map.

## Options considered

| Option | Verdict |
|---|---|
| **Five typed primitives over WIT** | **Chosen** |
| WordPress-style untyped hooks with priorities | Rejected: the pain points above; no static analysis or ownership |
| Events only (no in-transaction hooks) | Rejected: can't veto or validate atomically (for example, an RSVP capacity check) |

## Consequences

**Positive**

- Every extension point is typed, discoverable and attributable to a module.
- Commands and queries double as REST endpoints, MCP tools and agent tools, all from one registry.
- Deterministic ordering, and filters can be memoised.

**Negative**

- WordPress plugins with hook tricks need rewriting. Fidelity is partial for `the_content`, `pre_get_posts` and WooCommerce totals.
- There are more concepts for module authors to learn than "add_action".

**Mitigations**

- `cms-sdk` attribute macros (`#[cms::on]`, `#[cms::command]`).
- A WordPress hook mapping guide.
- Fixture-module tests for the capability linker (E9-03: undeclared import → instantiation fails; p99 overhead ≤ 5 µs).

## Verification / revisit triggers

- S1: the `tx` resource and the payload format.
- M2: all five primitives work, with registry docs.
- Revisit the deadlines (5 ms interceptor, 2 ms filter) after the S6 baseline [I].

## References

- [PLAN §8](../PLAN.md)
- [research/wordpress-audit.md](../research/wordpress-audit.md): `class-wp-hook.php` analysis
- [research/wasm-runtime.md](../research/wasm-runtime.md): WIT resources, canonical ABI costs
- [research/woocommerce.md](../research/woocommerce.md): totals hooks → `commerce.pricing.pipeline@1`
- Zed extension WIT model: https://zed.dev/blog/zed-decoded-extensions
