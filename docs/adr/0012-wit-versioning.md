# ADR-012: WIT host-interface versioning

- **Status:** Accepted, 2026-10-13
- **Related:** [PLAN §8](../PLAN.md), [ADR-001](0001-rust-core-wasm-modules.md), [ADR-004](0004-typed-extension-contract.md), risk R5 in [PLAN §17](../PLAN.md)

## Context

Modules written for one core release have to keep working after core upgrades. The toolchain churns:

- **Wasmtime:** a new major every month; every 12th release is LTS with 24 months of support, and the others get 2 months [V].
- **wit-bindgen:** roughly one minor release a month (0.60–0.62 between July and September 2026) [V].
- **WASI 0.3:** shipped 2026-06-11 [V].

Zed handles this by keeping one WIT directory per API version (`since_v0.0.1` … `since_v0.8.0`) and picking the binding from the version the extension declares [V]. Shopify Functions uses hard caps to keep plugins lean [S].

## Decision

- **Host interfaces are packaged as `cms:host@N.x`.** The guest export is versioned the same way, `cms:guest/handlers@N.x` (the WIT draft has `@1.0.0`) [I].
- **The host supports the current and previous major** (Zed-style `since_vN` directories).
- **Modules declare `contract = "cms@1"`** in `module.toml`. The linker picks the matching binding.
- **Wasmtime and wit-bindgen are pinned per core release.** Wasmtime is pinned to an LTS line. wit-bindgen is wrapped by `cms-sdk`, so guest source doesn't change when the pin moves.
- **Cross-version CI** compiles fixture modules against every supported WIT.
- **Guests target WASI 0.2 semantics** with async host functions. Revisit p3 later.
- **Payload contracts** (`name@major`) are versioned separately from WIT: a minor version may only add optional fields, and deprecations last at least two core minor releases (ADR-004).

## Options considered

| Option | Verdict |
|---|---|
| **Versioned WIT packages, N and N-1 supported** | **Chosen** |
| Single unversioned WIT, break on change | Rejected: every core upgrade would break site modules |
| Support every historical version (as Zed does) | Rejected for the MVP: maintenance cost for a solo developer [I] |
| Track Wasmtime latest | Rejected: 2-month support window [V] |

## Consequences

**Positive**

- Core upgrades don't force immediate module rewrites.
- The SDK absorbs wit-bindgen churn.
- The stable `list<u8>` payloads mean site schema changes never touch WIT.

**Negative**

- Two WIT majors to maintain at once.
- A module two majors behind must be rebuilt before the core can be upgraded.
- The pinned line is **Wasmtime 48.x LTS** (released 2026-08-20, supported to about 2028-08) [V] ([PLAN §21](../PLAN.md#21-decisions-resolved-2026-10-13)).

**Mitigations**

- `cms upgrade` runs the site's tests against the new core in the sandbox before switching.
- `cms contracts diff` in CI.

## Verification / revisit triggers

- M2: WIT cross-version CI is green.
- Each new Wasmtime LTS release, and each wit-bindgen bump.
- Moving to the next LTS (60.x, due about 2027-08).

## References

- [research/wasm-runtime.md](../research/wasm-runtime.md): release cadence, guest tooling, Zed and Shopify lessons
- [research/rust-ecosystem.md](../research/rust-ecosystem.md): churn to plan for
- Wasmtime release policy: https://docs.wasmtime.dev/stability-release.html
- Zed extensions: https://zed.dev/blog/zed-decoded-extensions
- WASI 0.3: https://bytecodealliance.org/articles/WASI-0.3
