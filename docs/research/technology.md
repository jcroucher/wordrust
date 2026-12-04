# Technology evaluation

This index covers the stack decision. Detailed evidence lives in:

- [`wasm-runtime.md`](wasm-runtime.md): Wasmtime, Rust guests, async, how reliably LLMs write Rust, and CMS performance.
- [`rust-ecosystem.md`](rust-ecosystem.md): crate-by-crate maturity, and where Node still has the better library.
- [`mcp.md`](mcp.md): the MCP spec, SDKs and client support.
- [`competitors.md`](competitors.md): competitors, editors and sandboxing tools.
- [`licensing.md`](licensing.md): licence options and dependency licences.

## Options evaluated

Questions asked of every option: implementation complexity, cold start, memory, self-hosting footprint, developer experience, how reliably AI can write the code, module isolation, security, upgrades, portability, rebuild and restart behaviour, and long-term maintenance.

| Option | Verdict | Key reasons |
|---|---|---|
| **1. Rust core + Rust-authored WASM component modules (Wasmtime)** | **Chosen (ADR-001)** | One language for the whole backend. Each module is sandboxed inside the core process, and DB transactions stay on the host side. Async host functions let guests stay synchronous. Rust does well in agentic benchmarks when the agent gets compiler feedback. Best throughput, tail latency and memory, which matches the stated priorities (high traffic, dynamic pages). Modules are compiled separately and loaded without rebuilding or restarting the core. |
| 2. Rust core + TypeScript WASM guests (ComponentizeJS / StarlingMonkey) | **Fallback** if spike S3 fails | Same host and same WIT. About 8 MB per component and slower guests, but a better developer experience for JS contributors. |
| 3. Rust core + embedded JS (deno_core / V8, rquickjs) | Rejected | Two runtime models. V8 adds 30–40 MB and changing low-level APIs. QuickJS is 10–50× slower. Isolation is weaker than WASM. |
| 4. TypeScript-first (Node, Bun or Deno) + Vue | Rejected (it was the first draft; the user pushed back) | Lowest effort for a solo developer and the richest npm ecosystem. But per-module isolation needs workerd, which its own README says is not enough on its own for malicious code [V], or a separate process. Footprint and throughput are weaker for the stated goals. |
| 5. PHP / Laravel | Rejected | Pulls towards running WordPress compatibility in-process, which contradicts ADR-006. Weak module isolation. |

## What the AI can change without rebuilding the platform

| Change | Rebuild needed? | Restart needed? |
|---|---|---|
| Content, settings, menus | no | no |
| Object types (TOML schemas) | no; a generated migration runs instead | no |
| Templates, sections, tokens (minijinja / JSON) | no | no |
| Module behaviour (Rust → `.wasm`) | only the module, compiled in the sandbox | no; the release registry is swapped in-process |
| Core | yes; this is a signed core release | rolling restart |

This is spelled out in full in [`../PLAN.md` ADR-001](../PLAN.md).
