# ADR-001: Rust core with Rust-authored WASM component modules

- **Status:** Accepted, conditional on the S1/S3 gates (M0), 2026-10-13. **S1, 2026-10-13: conditional pass.** Three of the four gates pass on macOS. The instantiate + call p99 is 262 µs (p50 32 µs) against ≤ 100 µs, and it's pending the Linux reference-box run. See the [S1 verdict](../research/spikes/s1-wasmtime-host.md). S3 hasn't started.
- **Supersedes:** the TypeScript-only first draft of the plan (never adopted)
- **Related:** [ADR-004](0004-typed-extension-contract.md), [ADR-009](0009-releases.md), [ADR-012](0012-wit-versioning.md); [PLAN §1 C1, C13, C14](../PLAN.md), [PLAN §5](../PLAN.md)

## Context

The brief lists a Rust core as a candidate. The CMS must let an embedded AI engineer add real, sandboxed behaviour code to a live site and release it atomically without restarting. The user's stated priorities are **high traffic** (throughput per core, tail latency) and **dynamic pages** (logged-in, commerce and API traffic that can't be page-cached). The team is one developer working with AI coding agents.

### How the decision was reached

1. **First draft: TypeScript-only.** The first draft of the plan recommended a TypeScript core (Node, Bun or Deno) with a Vue admin and process- or isolate-isolated TypeScript modules (option 4 in [research/technology.md](../research/technology.md)). Its case was the lowest effort for a solo developer and the richest npm ecosystem. It also assumed that coding agents write TypeScript more reliably than Rust, and that process or isolate isolation was good enough for modules [I: the draft isn't kept. Its reasoning is reconstructed from the options table in technology.md].
2. **User pushback.** The user rejected the draft on performance grounds (high traffic, uncached dynamic pages) and because they were interested in Rust/WASM.
3. **Targeted research.** Before changing anything, the question was researched ([research/wasm-runtime.md](../research/wasm-runtime.md), [research/rust-ecosystem.md](../research/rust-ecosystem.md)). The draft's reasons were checked against evidence, not preference.
4. **Re-evaluation.** The evidence went against the draft's main reasons:

| Draft assumption | Evidence | Outcome |
|---|---|---|
| Agents are more reliable in TS | **SWE-bench Multilingual** (Claude 3.7 Sonnet + SWE-agent): **Rust 58.1% vs JS/TS 34.9%**, n=43 each [V]. SWE-Bench ProMax (2026), Sonnet 4.6: Rust 63.6% vs TS 53.6%, with large variance between models [S]. Multi-SWE-bench: TS 0.45–11.16%, Rust 2.09–7.95%, TS/JS lowest overall [S]. Compile-error repair loops fix up to 92.6% (RustAssistant) [S]. | **Wrong** when the agent gets compiler feedback. Caveat: post-cutoff APIs drop to 32.5% (RustEvo²) [S], and there is no benchmark for wit-bindgen/component code [I]. Hence the S3 gate. |
| Process or isolate isolation is enough | workerd's own README says it is not enough on its own for malicious code [V]. A separate process means IPC on every call, and the host can't hold a DB transaction open across the module call. Wasmtime gives per-module isolation inside the process, and a host-owned `resource tx` handle keeps **transactions on the host side** [V/I]. | **Wrong** for in-transaction interceptors (ADR-004) |
| Footprint and throughput don't matter much | Idle memory: Rust frameworks ~5–15 MB vs Express ~30–50 MB [S, weak]. TechEmpower R23 Fortunes: Actix ~320k RPS vs Express ~78k (~4×) [S]. TS stack estimated at ~0.8–1.2 GB [I]; embedded V8 adds 30–40 MB [S]. | **Wrong** for the stated priorities on uncached and dynamic paths. Cached pages are fast in any stack, which still holds. |
| The Rust ecosystem tax is prohibitive | Rust matches or beats Node for HTTP, SQL, MCP (rmcp Tier 1), the WASM host, templates, git and search. The real gaps are the OAuth AS, the Tiptap renderer, an LLM client and job-queue maturity [V]. | **Bounded:** about 3–6 extra weeks [I] |

## Decision

- **Rust core** (axum + sqlx + Postgres) hosts **WebAssembly components written in Rust** (`wasm32-wasip2`, tier 2 since Rust 1.82 [V]), run in **Wasmtime**.
- **Guests are synchronous.** The host does async I/O through `func_wrap_async` and fibers [V].
- **`cms-sdk`** wraps a pinned wit-bindgen behind attribute macros, so agents never touch raw WIT bindings. wit-bindgen and WASI p3 are post-cutoff for most models.
- **Builds** use plain `cargo build --target wasm32-wasip2`, because cargo-component has stalled [V].
- **The deployer compiles every `.wasm` itself** and never accepts `.cwasm` from outside, because `Module::deserialize` "can trivially be used to execute arbitrary code" [V].
- **Most features need no compile** (C16). Schemas, templates and tokens are data. Rust is written only for behaviour.

### Go / no-go gates (M0)

| Spike | Metric | Threshold |
|---|---|---|
| **S1 runtime** | Instantiate + call with `InstancePre` + pooling allocator | p99 ≤ 100 µs |
| | Pass a 50 KB payload across the boundary | ≤ 1 ms |
| | RSS per live instance | ≤ 2 MB [I] |
| | Cranelift compile of a 1 MB component | ≤ 2 s |
| **S3 agent** | A frontier model using `cms-sdk` builds the Event behaviour module (RSVP with a capacity check inside a transaction, plus an email event) and passes its tests | ≥ 70% of 10 runs, within ≤ 8 build-fix iterations |
| | Warm incremental build in the sandbox | ≤ 10 s |

### Fallback if S3 fails

**TypeScript guests** (ComponentizeJS / StarlingMonkey, ~8 MB per component, slower) become the default guest language. They target the **same WIT host interfaces**, so the host and the core don't change. WIT doesn't depend on the guest language (C13).

### What changes without a platform rebuild

| Change | Mechanism | Restart? | Time [I] |
|---|---|---|---|
| Content, menus, media, users | DB write | no | instant |
| Schema-only feature (new type, fields) | TOML schema → generated migration → release | no | seconds |
| Template, section or token change | minijinja templates + assets in a new release; registry swap | no | < 5 s |
| Module behaviour | `cargo build --target wasm32-wasip2` in the sandbox → `.wasm` artifact → deployer compiles with Cranelift and builds `InstancePre` → health check → atomic `ArcSwap` of the release registry; in-flight requests finish on the old release | no | 10–60 s + test time |
| New crate dependency | allow-listed crate mirror (cooldown) → build | no | + build time |
| Core upgrade | new signed image / binary; rolling restart with health checks | yes | 1–3 min |

## Options considered

| | **Rust core + Rust WASM modules** | Rust core + TS WASM modules | TS core + process-isolated TS modules | Rust core + embedded V8 | PHP/Laravel |
|---|---|---|---|---|---|
| Backend languages | **1** | 2 | 1 | 2 | 1 |
| Throughput / latency on dynamic pages | **best** | good (guest slower) | moderate | good | moderate |
| Footprint | **smallest** (tens of MB core [I]) | ~8 MB per component | ~0.8–1.2 GB stack [I] | +30–40 MB V8 | moderate |
| Module isolation | **strong, per-module, in-process; host-side transactions** | same | process-level only | isolate-level | weak |
| Agent reliability | **good with a compiler loop** [V benchmarks]; WIT is post-cutoff for models, so the SDK hides it | best DX | good | good | good |
| Edit → running time | 1–5 s incremental build [I] + Cranelift compile on deploy | seconds | seconds | ms | ms |
| Ecosystem tax | +3–6 weeks (OAuth AS, Tiptap renderer, LLM client, jobs) | same | lowest | high | low |
| Solo-dev effort | medium-high | medium-high | lowest | high | medium |
| Verdict | **Chosen** | **Fallback** (S3) | Rejected: weaker isolation and performance for the stated goals | Rejected: two runtimes | Rejected: invites in-process WordPress compatibility (contradicts ADR-006) |

Also rejected ([PLAN §4](../PLAN.md)): a **TypeScript core hosting WASM** (Node is weak at hosting components), and **rquickjs** (QuickJS is 10–50× slower [S]).

## Consequences

**Positive**

- One backend language. Every module is sandboxed inside the process, with no IPC. Interceptors run inside host-held transactions.
- Instantiation in µs (Wasmtime 1.0 measured ~5 µs for SpiderMonkey [V]). Epoch interruption is 2–3× cheaper than fuel [V].
- Strict compiler feedback in the agent loop, and native `cargo test` against an in-memory `Ctx`.
- A small footprint that users can see. Clear differentiation from EmDash (TypeScript, workerd).
- Module releases need no restart (ADR-009).

**Negative**

- About 3–6 weeks of ecosystem work: an OAuth AS, a Tiptap renderer (`cms-richtext`), `cms-llm`, a job queue [I].
- Slower edit → compile loops than JS. Rust builds are memory-hungry, so sandbox jobs are queued and AI-enabled installs need 4 GB [I].
- Churn: a Wasmtime major release every month, a wit-bindgen minor release every month [V].
- Weak debugging (limited DWARF) [S]. Thin published data on boundary costs [I].
- Rust doesn't protect the core from AI edits. Packaging does (C4).

**Mitigations**

- Pin Wasmtime to an LTS line (every 12th release; 24 months of support [V]). Pin wit-bindgen and wrap it in `cms-sdk` (ADR-012).
- Keep the pinned `cms-sdk` docs and WIT in the agent's context (RustEvo²: RAG +13.5 points [S]).
- Schema-only features avoid compiling (C16). Warm `target/` cache (sccache [I]).
- WASM coredumps on trap, plus per-module tracing spans and logs.
- Pass handles or compact payloads (CBOR/postcard, chosen in S1), not big JSON.

## Verification / revisit triggers

- **M0 definition of done:** the S1 and S3 gates have recorded numbers, and this ADR is either confirmed or switched to TypeScript guests.
- **S3 fails** → switch the default guest language to TypeScript (ComponentizeJS). Host and WIT unchanged.
- **S1 fails** → revisit the module runtime design (payload codec, pooling configuration, or the option table above) [I].
- **S6 / M1:** the §7 performance targets aren't met on the reference box (R7).
- **M2:** the 10-task agent eval scores < 80% with a frontier model (R2, R3).
- A Wasmtime LTS line reaches end of support, or a breaking change lands in WASI p3 or the component model.

## References

- [research/wasm-runtime.md](../research/wasm-runtime.md): Wasmtime performance, async, guest tooling, LLM reliability, CMS performance
- [research/rust-ecosystem.md](../research/rust-ecosystem.md): crate maturity and the ecosystem-tax estimate
- [research/technology.md](../research/technology.md): the options matrix, including the rejected TypeScript-first draft
- [research/competitors.md](../research/competitors.md): EmDash architecture and WASM plugin platforms
- SWE-bench Multilingual: https://www.swebench.com/multilingual.html
- Multi-SWE-bench: https://arxiv.org/abs/2504.02605
- SWE-Bench ProMax: https://arxiv.org/pdf/2608.09802
- RustEvo²: https://arxiv.org/abs/2503.16922
- Compile-feedback repair loops: https://arxiv.org/abs/2512.02567
- Wasmtime release policy: https://docs.wasmtime.dev/stability-release.html
- Wasmtime 49.0.0: https://github.com/bytecodealliance/wasmtime/releases/tag/v49.0.0
- Fast instantiation: https://docs.wasmtime.dev/examples-fast-instantiation.html
- Wasmtime 1.0 performance: https://bytecodealliance.org/articles/wasmtime-10-performance
- `Module::deserialize` safety: https://docs.wasmtime.dev/api/wasmtime/struct.Module.html
- `func_wrap_async`: https://docs.wasmtime.dev/api/wasmtime/component/struct.LinkerInstance.html
- `Config` (stacks, zeroing): https://docs.wasmtime.dev/api/wasmtime/struct.Config.html
- `wasm32-wasip2` tier 2: https://blog.rust-lang.org/2024/11/26/wasip2-tier-2/
- Zed extensions: https://zed.dev/blog/zed-decoded-extensions
