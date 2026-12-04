# WASM module runtime research (Wasmtime + Rust guests)

This was researched on 2026-10-13 to answer one question: is a Rust core with WASM component modules, written by the AI agent, the right choice? See ADR-001.

**Tags:** [V] verified against a primary source (docs, GitHub API or official blog). [S] secondary source. [I] inference.

## Summary

- The runtime and the Rust guest toolchain are production-grade.
- Published data on boundary costs, compile times and per-instance memory is thin, so we measure these in spike S1.
- LLM evidence leans towards Rust over TS for agentic coding when compiler feedback is available. We found nothing on wit-bindgen or component code specifically.
- For a CMS, the core language is rarely the bottleneck. Caching and DB access dominate.

## 1. Wasmtime performance

**Versions and requirements**

- Wasmtime 49.0.0 was released 2026-09-21. The latest patch is 49.0.2 (2026-10-02), and v50.0.0-rc.1 is out (2026-10-05) [V].
- 49 requires Rust 1.96. It turned on wide-arithmetic by default and enabled `p3` by default in `wasmtime-wasi-http` [V]. https://github.com/bytecodealliance/wasmtime/releases/tag/v49.0.0

**Release cadence**

- A new major every month (on the 20th). Every 12th release is LTS with 24 months of support; the others get 2 months [V]. https://docs.wasmtime.dev/stability-release.html
- We pin to an LTS line: **48.x**. 48.0.0 shipped 2026-08-20, and 48.0.5 is the latest patch (2026-10-02). The other supported LTS is 36.x (36.0.17 on 2026-10-02) [V]. https://crates.io/crates/wasmtime/versions

**Instantiation**

- Instantiating SpiderMonkey.wasm went from about 2 ms to about 5 µs (around 400×), thanks to copy-on-write heap images plus lazy init [V]. https://bytecodealliance.org/articles/wasmtime-10-performance
- The official tuning guide recommends the pooling allocator, CoW heap images and `InstancePre` (imports type-checked and resolved ahead of time) [V]. https://docs.wasmtime.dev/examples-fast-instantiation.html
- Budget low tens of µs per instance once real WASI and resource setup are included [I].

**Host↔guest calls**

- No official figure. One third-party micro-benchmark measured about 48 ns without a host call and about 73 ns with one [S]. Treat these as indicative only.

**Canonical ABI marshalling**

- Strings and lists are copied into guest memory via `cabi_realloc`, and strings are UTF-8 validated. Cost is O(n) per crossing [I].
- Design rule: pass **handles** (`resource`s) or compact payloads, not whole documents repeatedly.

**Memory**

- Pooling reserves virtual address space per slot. Resident memory is only the pages the guest actually touches, and CoW keeps data-segment pages shared [I].

**Compilation speed**

- Cranelift: parallel compilation with regalloc2 was 21–42% faster on 12 cores (2022) [V].
- Winch, the baseline compiler, compiles faster but produces slower code [S].
- A 1–2 MB component probably takes hundreds of milliseconds to about 1 s [I]. Compile once and cache.

**Precompiled code is unsafe**

- `Module::deserialize` (and the component equivalent) is `unsafe`: "Arbitrary input could... replace valid compiled code with any other valid compiled code, meaning that this can trivially be used to execute arbitrary code." [V] https://docs.wasmtime.dev/api/wasmtime/struct.Module.html
- **Rule:** never accept `.cwasm` from the sandbox or from users. The host compiles `.wasm` itself and caches the `.cwasm` in a host-only directory with an HMAC.

## 2. Async

**Sync guest, async host.** This works today on WASI 0.2.

- `LinkerInstance::func_wrap_async` defines a host function that the guest sees as blocking. The guest runs on a fiber and suspends while the host future is pending [V]. https://docs.wasmtime.dev/api/wasmtime/component/struct.LinkerInstance.html
- `func_wrap_concurrent` lets several invocations run at once. It requires `wasm_component_model_async` [V].

**Implication:** the agent writes plain **synchronous** Rust guests, with no async or lifetime complexity.

**Stack and memory settings** [V] (https://docs.wasmtime.dev/api/wasmtime/struct.Config.html)

- `async_stack_size` defaults to 2 MiB and `max_wasm_stack` to 512 KiB. Keep them well apart.
- `async_stack_zeroing` is available with pooling for defence in depth.

**WASI 0.3**

- WASI 0.3.0 was released 2026-06-11, moving async into the Component Model [V]. https://bytecodealliance.org/articles/WASI-0.3
- Wasmtime 46+ ships it [S], and p3 is on by default in 49 [I/V].
- Guest toolchains other than Rust are still in progress.
- MVP decision: target WASI 0.2 semantics for guests, with async host functions. Revisit p3 later.

**Fuel vs epochs**

- "epoch-based interruption results in faster execution… in some measurements, up to 2-3x" [V]. Use epochs for wall-clock deadlines.
- In 49, `Config::operator_cost` also charges constant expressions and the start function [V].

## 3. Rust guest tooling

- `wasm32-wasip2` has been **tier 2 since Rust 1.82** (2024-10-17) [V]. https://blog.rust-lang.org/2024/11/26/wasip2-tier-2/
- **cargo-component has stalled:** the last crates.io release was v0.21.1 (2025-03-18) and the README still says "experimental" [V]. We use plain `cargo build --target wasm32-wasip2` + `wit-bindgen`.
- **wit-bindgen 0.62.0** (2026-09-10). Releases 0.60–0.62 landed between July and September 2026, roughly one minor version per month [V]. We pin it and wrap it in `cms-sdk`.
- **WIT `resource`s** are handles owned by the host, with methods and destructors. A host-side DB transaction can be exposed as `own<tx>` [I].
- **Compile times** (no published benchmark):
  - cold release build with serde: about 15–40 s
  - incremental: about 1–5 s with a warm `target/` [I]
  - measured in S3

## 4. Crates inside `wasm32-wasip2` guests

- **Pure-computation crates work in practice:** serde, serde_json, regex, uuid (getrandom supports WASI), jiff/chrono [S/I].
- **wstd 0.6.8** (2026-07-22) is the Bytecode Alliance's async std for components (HTTP client/server, TCP) [V/S]. It is not needed if we expose narrow host interfaces.
- **waki 0.5.1** looks stale (2024-12) [S].
- **Not usable:** tokio networking, reqwest's default stack, crates with C dependencies.
- **Our design:** guests get narrow host-implemented interfaces (objects, email, jobs, allow-listed http-egress), not general networking.

## 5. Products using Rust-authored WASM plugins

| Product | Model | Lessons |
|---|---|---|
| **Zed** | Rust → `wasm32-wasip2`, WIT (`wit_bindgen::generate!` in the guest, `wasmtime::component::bindgen!` in the host) [V] https://zed.dev/blog/zed-decoded-extensions | One WIT dir per API version (`since_v0.0.1`…`since_v0.8.0`), with the binding chosen from the version declared in the extension manifest. The git-based registry "doesn't scale". `env::var` behaves differently inside the guest. |
| **Shopify Functions** | Rust is the recommended language [S] | Hard limits: 11M instructions (≤200-line carts) and a 256 KB binary [S]. Caps keep plugins lean. |
| **Spin** (Akamai acquired Fermyon, announced 2025-12-01) [S] | CNCF; v4.2.2 on 2026-10-06 [V] | Active |
| **wasmCloud** | CNCF incubating; v2.10.3 on 2026-10-02 [V] | Active |
| **Proxy-Wasm (Envoy)** | Rust SDK v0.2.5; core-module ABI, not components [V/I] | — |
| **Typst** | Custom minimal protocol, no WASI [S] | A minimal ABI is portable and deterministic |
| **Lapce** | WASI plugins; last release v0.4.6 (2026-01) [V] | — |

**Common pain points:**

- WIT and binding churn
- weak debugging (limited DWARF, so people rely on coredumps and logging)
- binary size (`opt-level="z"`, LTO, strip)

## 6. LLM reliability: Rust vs TypeScript

| Evidence | Finding |
|---|---|
| **SWE-bench Multilingual** (Claude 3.7 Sonnet + SWE-agent) | Rust **58.1%** (n=43), JS/TS **34.9%** (n=43) [V] https://www.swebench.com/multilingual.html |
| **Multi-SWE-bench** (NeurIPS 2025) | TS 0.45–11.16%, Rust 2.09–7.95%, with TS/JS lowest overall [S] https://arxiv.org/abs/2504.02605 |
| **SWE-Bench ProMax** (2026) | Sonnet 4.6: Rust 63.6%, TS 53.6%, with huge variance across models [S] https://arxiv.org/pdf/2608.09802 |
| **RustEvo²** (API evolution) | Best 65.3% Pass@1. 56.1% on pre-cutoff APIs vs **32.5% post-cutoff**; RAG +13.5 points [S] https://arxiv.org/abs/2503.16922 |
| **Compile-error repair loops** | RustAssistant fixed up to 92.6% [S]. C→Rust feedback loops approach 100% compile success [S] https://arxiv.org/abs/2512.02567 |
| **wit-bindgen / component code** | No benchmark found (gap) [I] |

**Design implications:**

- wit-bindgen 0.6x and WASI p3 are post-cutoff for most models, so the `cms-sdk` docs and WIT files must be in the agent's context.
- The SDK hides wit-bindgen behind attribute macros.
- Spike S3 measures the agent's success rate directly.

## 7. CMS performance reality

- No rigorous cross-CMS study found. WP-CLI `wp profile stage` splits requests into bootstrap, main_query and template [S]. In practice, uncached WordPress time is plugin bootstrap plus DB queries, and full-page caching removes most of it [I].
- **TechEmpower** Round 23 (2025-02-24) was the last round, and the repo was archived in March 2026 [S]. R23 Fortunes: Actix about 320k RPS vs Express about 78k (about 4×) [S]. HttpArena is the suggested successor.
- **Idle memory:** Rust frameworks about 5–15 MB vs Express about 30–50 MB, with a bare Node process around 26 MB RSS [S, weak]. Wasmtime/Cranelift plus the pooling reservation raise resident memory (and virtual memory considerably) [I].
- **Conclusion:** Rust's advantage shows in uncached and dynamic paths, concurrency, tail latency and memory. These are the user's stated priorities (high traffic, dynamic pages). Cached pages are fast in any stack.

## Unknowns that spike S1 measures

1. `InstancePre` + pooling instantiation time, using the real component and imports.
2. Cost of passing a 50 KB payload.
3. Cranelift compile time for a 1–2 MB component.
4. RSS per live instance.
5. Agent success rate and incremental build time against the pinned wit-bindgen / `cms-sdk` (S3).
