# ADR-009: Releases are immutable artifacts activated by an in-process registry swap

- **Status:** Accepted, 2026-10-13
- **Related:** [PLAN §1 C2](../PLAN.md), [PLAN §6.3](../PLAN.md), [PLAN §14 Releases](../PLAN.md), [ADR-001](0001-rust-core-wasm-modules.md), [ADR-003](0003-hybrid-per-type-tables.md)

## Context

The brief asks what the AI can hot-reload without a rebuild. Principle 4 already forces test → approve → release, so what's actually needed is a **fast, atomic, reversible release**. Patching code in place without a release is an anti-goal (C2). Wasmtime makes it possible to load new components without restarting the core. Precompiled `.cwasm` from outside can't be trusted [V].

## Decision

- **A release is an immutable artifact plus a DB pointer:** `releases/<sha>/{modules/*.wasm, theme/, registry.json, migrations.lock, manifest.sig}`.
- **Deployer steps (inside `cms`):**
  1. Verify the approval token and the artifact hash.
  2. Run expand migrations.
  3. Compile with Cranelift and build `InstancePre`.
  4. Run smoke and health checks in shadow mode.
  5. Swap the pointer in a DB transaction.
  6. `ArcSwap` the release registry on every node (NOTIFY).
  7. Jobs and events run against their recorded release id, with N and N-1 kept loaded.
  8. Auto-roll back on a health or error-rate regression.
- **In-flight requests finish on the old release.** No restart.
- **Migrations are expand-only** (ADR-003). Code rollback never requires DB rollback, and the UI says so.
- **The rollback window is the last N releases.** [Roll back release] repoints to the previous release. [Revert] creates a new change request.
- **Approval tokens** are minted only by step-up human sessions. The artifact hash is bound to the approved commit.
- **The `.cwasm` cache** is compiled by the host and HMAC'd in a host-only directory.

## Options considered

| Option | Verdict |
|---|---|
| **Immutable artifact + DB pointer + `ArcSwap` registry** | **Chosen** |
| Hot-patch modules in place | Rejected: no atomicity, no review, no rollback point (C2) |
| Restart the process per release | Rejected: drops in-flight work; slower; unnecessary with Wasmtime |
| Accept precompiled `.cwasm` from the sandbox | Rejected: `Module::deserialize` is `unsafe` and can execute arbitrary code [V] |

## Consequences

**Positive**

- Module releases go live in 10–60 s plus test time, with no restart [I].
- Rollback is a pointer change. Any multi-node setup stays consistent through NOTIFY.
- Every release traces back to a change request, a model and its tests (commit trailers).

**Negative**

- Keeping N and N-1 loaded raises memory [I].
- Expand-only migrations leave deprecated columns behind until cleanup.
- Rollback doesn't roll back data.

**Mitigations**

- A banner explains that data isn't rolled back and links to backups.
- Physical cleanup takes a snapshot first and is blocked while any release in the window references the field.
- At startup the deployer resumes or rolls back half-applied releases.

## Verification / revisit triggers

- M0.5: the release swap takes ≤ 60 s plus test time with no core restart; a failing release auto-rolls back.
- The rebuild-survival e2e asserts that the release pointer is intact (ADR-013).
- Revisit the size of N after S6 memory measurements [I].

## References

- [research/wasm-runtime.md](../research/wasm-runtime.md) §1: compilation, `Module::deserialize`
- [research/technology.md](../research/technology.md): what changes without rebuilding
- `Module::deserialize`: https://docs.wasmtime.dev/api/wasmtime/struct.Module.html
- Fast instantiation: https://docs.wasmtime.dev/examples-fast-instantiation.html
