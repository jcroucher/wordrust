# E00 Spikes

- **Goal.** Run S0–S6 and produce written verdicts and gate results. Full spike specs (question, method, measurements, gates, fallback) are in [roadmap.md › Spike specs](../roadmap.md#spike-specs).
- **Milestone.** M0.
- **Dependencies.** None. Needs frontier-model API access (S3), and Claude Code, Cursor and VS Code installed (S5).
- **Effort.** 4–6 wk (PLAN §16). Task sum 23.5–27.5 d (≈ 4.7–5.5 wk).
- **Conventions.** Spike code lives in `spikes/<sN>-*/` and is throwaway [I]. Verdicts go in `docs/research/spikes/` [I]. Task splits and per-task numbers not in PLAN are [I].

---

### E00-01 S0 EmDash design study
**Description:** Study `emdash@1.2.0`: capability manifest vocabulary, plugin isolation model, WXR/REST import, MCP tools, admin UX. Run its import on the M5 fixture WXR [I].
**Acceptance criteria:**
- The verdict doc lists EmDash capability names mapped to our `module.toml` capability strings (adopt / adapt / reject, each with a reason).
- It lists the import gaps observed on the fixture.
- It lists ≥ 3 UX lessons, each tagged with the epic it affects.
**Test plan:** Peer read-through against the PLAN §0 differentiation list. No code tests.
**Priority:** P1 · **Effort:** 1–2 d
**Assumptions:** EmDash runs locally without a Cloudflare account [I].
**Status:** done 2026-10-13 from source and docs ([S0 verdict](../research/spikes/s0-emdash.md)). Running the importer on the M5 fixture is pending.

### E00-02 S1a WIT draft and pooled host scaffold
**Description:** Draft `cms:host@1.0.0` WIT per PLAN §8.2. Build a host on the pinned Wasmtime with the pooling allocator, `InstancePre`, CoW and epoch interruption. Write a no-op fixture guest in Rust for `wasm32-wasip2` using wit-bindgen 0.62.
**Acceptance criteria:**
- The fixture guest builds with plain `cargo build --target wasm32-wasip2`, without cargo-component.
- A bench harness reports instantiate + call p50/p99 over ≥ 100k iterations.
- An epoch deadline stops an infinite-loop guest, and the host keeps serving.
**Test plan:** `cargo bench` (criterion) on the reference box. An integration test with the infinite-loop guest.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** The spike runs on the pinned Wasmtime 48.x LTS (PLAN §21).
**Status:** done 2026-10-13. All criteria met; the p99 latency gate is pending the Linux run ([S1 verdict](../research/spikes/s1-wasmtime-host.md)).

### E00-03 S1b Async host functions and tx resource
**Description:** Implement the `objects.tx` resource backed by an sqlx Postgres transaction, using `func_wrap_async` with a synchronous guest. Add a guest that does get + create in one tx.
**Acceptance criteria:**
- A guest create inside tx followed by a host rollback leaves 0 rows.
- On commit, 1 row is present.
- Concurrent invocations (≥ 64) don't deadlock the tokio runtime.
**Test plan:** Integration tests against Postgres in Docker. A load loop with 64 concurrent tasks.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** One `Store` per invocation, as in PLAN §7.
**Status:** done 2026-10-13 ([S1 verdict](../research/spikes/s1-wasmtime-host.md)).

### E00-04 S1c Payload codec benchmark (CBOR vs postcard)
**Description:** Benchmark encode/decode across the boundary for representative `site-types` structs and a 50 KB payload.
**Acceptance criteria:**
- The verdict records size, encode and decode time for both codecs.
- The 50 KB round-trip is ≤ 1 ms with the chosen codec.
- **Open decision 3** is resolved and recorded.
**Test plan:** criterion bench. A round-trip property test (proptest) for both codecs [I].
**Priority:** P0 · **Effort:** 1–1.5 d
**Assumptions:** Schema evolution needs (optional fields added in minors) weigh into the choice alongside speed [I].
**Status:** done 2026-10-13. Open decision 3 is closed: CBOR via `minicbor-serde` ([S1 verdict](../research/spikes/s1-wasmtime-host.md)).

### E00-05 S1d Compile time, RSS and LTS pin; S1 verdict
**Description:** Measure Cranelift compile of a ~1 MB component and RSS per live instance. Confirm the S1 gates pass on the pinned Wasmtime 48.x LTS. Write the S1 verdict.
**Acceptance criteria:**
- The verdict records all four S1 gate numbers with pass/fail.
- The 48.x pin is confirmed, or the verdict records why a different line is needed (open decision 5 was resolved as 48.x in PLAN §21).
- If any gate fails, the verdict names the fallback chosen (roadmap S1).
**Test plan:** A scripted measurement (`/usr/bin/time -l` or `/proc` RSS) over N=1000 live instances [I]. The script is committed.
**Priority:** P0 · **Effort:** 1–1.5 d
**Assumptions:** The 1 MB component can be synthesised by bundling the SDK plus padding code [I].
**Status:** macOS numbers recorded 2026-10-13; the 2-vCPU Linux run is pending (`spikes/s1-wasmtime-host/Dockerfile.bench`).

### E00-06 S2a TOML schema loader and DDL generator
**Description:** A JSON Schema for type TOML (§6.1), a loader, and a DDL generator for `obj_<module>_<type>` with the system columns, scalar columns, FKs, join tables, generated `search tsvector` and `ext jsonb` (§6.2).
**Acceptance criteria:**
- The `events.event` example from PLAN §6.1 produces DDL that applies cleanly on Postgres 17.
- Invalid TOML (an unknown field type, or a missing `id`) fails with a path-qualified error.
**Test plan:** Snapshot tests (insta [I]) of the generated DDL. An apply test in Postgres.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** sea-query is used for the query builder [I in PLAN].
**Status:** done 2026-10-13 ([S2 verdict](../research/spikes/s2-schema.md)).

### E00-07 S2b Expand-only classifier and codegen prototype
**Description:** Diff schema v1 → v2 into a migration plus a class (additive, backfill or destructive). A `cms codegen` prototype emits a `site-types` crate (structs, field enums).
**Acceptance criteria:**
- The fixture matrix (add field, add index, rename, change type, drop, add FK) is classified 100% as expected.
- Destructive changes are rejected.
- The generated crate compiles natively and for `wasm32-wasip2`.
**Test plan:** A table-driven test over the fixture matrix. A CI compile step for both targets.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** A rename is expressed as an explicit `renamed_from` key [I].
**Status:** done 2026-10-13 ([S2 verdict](../research/spikes/s2-schema.md)).

### E00-08 S3a Minimal `cms-llm` and constrained agent loop
**Description:** `cms-llm` with Anthropic Messages and an OpenAI-compatible provider (streaming + tool use). An agent loop with the tools `repo.read`, `repo.search`, `repo.edit` (confined to `modules/**`), `build.run` and `checks.run`. Build and check tools dispatch to a sandbox container. There is no shell tool.
**Acceptance criteria:**
- The loop completes a trivial task ("add a field to a struct") on both providers.
- An edit outside `modules/**` is refused.
- The iteration cap (8) is enforced.
- The transcript is saved as JSON.
**Test plan:** Unit tests with a recorded-LLM fixture [I: a replay provider]. One live run per provider.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** The sandbox is a plain Docker container with egress denied for the spike [I].

**Status:** done 2026-10-13 ([S3 verdict](../research/spikes/s3-agent.md)). Recorded-LLM tests pass on both providers. Live: OpenAI done 2026-10-17 (the S3 eval runs, via the Responses API); the Anthropic live run is pending the owner's approval to spend.

### E00-09 S3b `cms-sdk` prototype
**Description:** A prototype `cms-sdk`: `#[cms::command]` and `#[cms::on]` macros, `ctx.tx`, `ctx.jobs()`, and a native in-memory `Ctx` for `cargo test`. Wraps wit-bindgen so guests never touch WIT directly. Pinned SDK docs (Markdown) for the agent context.
**Acceptance criteria:**
- A hand-written Event RSVP module compiles to `wasm32-wasip2` and runs in the S1 host.
- The same module's unit tests pass natively with the in-memory `Ctx`.
- The SDK docs fit in ≤ 20k tokens [I].
**Test plan:** Native `cargo test`. A WASM integration test in the S1 host against Postgres.
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** The S2 codegen output is used for `site-types`.

**Status:** done 2026-10-13 ([S3 verdict](../research/spikes/s3-agent.md)). RSVP module: 4/4 native tests, 5/5 host tests on Postgres; 50 vs capacity 10 is exact only at SERIALIZABLE with host retry. SDK docs about 1,640 tokens.

### E00-10 S3c 10-run Event eval; S3 verdict
**Description:** Task prompt: build the Event behaviour module (RSVP with a capacity check in a transaction, plus an email event) against the SDK from E00-09. Hidden acceptance tests. 10 independent runs of the E00-08 loop.
**Acceptance criteria:**
- The verdict records pass rate, iterations per run, warm incremental build time, cost per run and a failure taxonomy.
- Gate: **≥ 70% of 10 runs pass within 8 iterations**, and the warm build is **≤ 10 s**.
- If the gate fails, a TS-guest (ComponentizeJS) switch plan is recorded.
**Test plan:** Hidden tests: capacity enforced under concurrent RSVPs; the email job is enqueued; RSVP is rejected when the event is full.
**Priority:** P0 · **Effort:** 1–1.5 d (runs are mostly unattended)
**Assumptions:** sccache or a warm `target/` is available in the sandbox [I in PLAN].

**Status:** done 2026-10-17 ([S3 verdict](../research/spikes/s3-agent.md)). **Gate passed on `gpt-6.1-sol`: 10/10 runs, 2 iterations each, warm build 0.4–1.2 s, $0.06–0.08 per run** (Docker sandbox). The Claude Opus 5.5 comparison run is still open.

### E00-11 S4a minijinja sections and JSON templates
**Description:** A minijinja env (fuel, recursion limit, strict undefined, auto-escape). A section front-matter schema (settings, blocks, slots, cacheability). JSON template = an ordered section list. Declared queries are prefetched once per page.
**Acceptance criteria:**
- A 5-section page renders from a JSON template.
- A runaway loop stops on fuel with a typed error.
- An undefined variable errors.
- `<script>` in a setting is escaped.
- Declared queries run once per request, not per section.
**Test plan:** Snapshot tests of HTML. A fuel/recursion test. A query-count assertion.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** Front-matter uses a `{# schema #}…{# endschema #}` comment block [I].
**Status:** done 2026-10-13 ([S4 verdict](../research/spikes/s4-render.md)). 5-section page p50 125 µs.

### E00-12 S4b Tiptap Rust renderer prototype
**Description:** Prototype `cms-richtext` for core Tiptap nodes and marks, golden-tested against `@tiptap/html` on a fixture corpus.
**Acceptance criteria:** 100% byte-equal (after whitespace normalisation [I]) on ~30 fixture docs [I] covering headings, lists, links, marks, code, blockquote, image, hard break.
**Test plan:** A Node script generates goldens with `@tiptap/html`. A Rust test compares against them.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** The Tiptap 3.31 core node set is stable [I].
**Status:** done 2026-10-13. 334/334 goldens byte-equal ([S4 verdict](../research/spikes/s4-render.md)).

### E00-13 S5 rmcp + PAT across three clients
**Description:** Mount an rmcp `StreamableHttpService` on axum, with PAT bearer validation on the resource side. Expose 2 stub tools and 1 resource. Connect Claude Code, Cursor and VS Code. Write the spec delta note (2026-07-28 vs 2025-11-25: CIMD, DCR, statelessness).
**Acceptance criteria:**
- Each client lists and calls both tools.
- An invalid PAT returns 401 with `WWW-Authenticate`.
- The delta note is written.
**Test plan:** A manual check per client, with screenshots kept in the verdict. An automated test with the rmcp client for the 401 path.
**Priority:** P1 · **Effort:** 1.5–2 d
**Assumptions:** rmcp 3.5.1 serves both protocol versions.
**Status:** automated criteria done 2026-10-13 (both versions served). The three manual client checks are pending the owner ([S5 verdict](../research/spikes/s5-mcp.md)).

### E00-14 S6 Perf harness and baseline
**Description:** A seed generator (10k articles + 1k events). k6/oha profiles for the six §7 scenarios. A run script for the reference box (2 vCPU / 4 GB). Record a baseline against the spike prototypes.
**Acceptance criteria:**
- One command produces a JSON + Markdown report with req/s, p95, p99 and RSS per scenario.
- Run-to-run variance on p95 is ≤ 5% [I].
- Targets are confirmed or adjusted, with the rationale recorded.
**Test plan:** Run 3× and compare variance.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** Postgres runs on the same host, as §7 specifies.

**Status:** harness done 2026-10-13 ([S6 verdict](../research/spikes/s6-perf.md)). A noisy macOS baseline is recorded (variance criterion fails on that host). The Linux reference run (`spikes/s6-perf/Dockerfile.perf`) is pending and decides the targets.

### E00-15 M0 gate review and ADR-001 confirmation
**Description:** Consolidate the verdicts. Confirm ADR-001, or switch to TS guests. Update the M0.5 estimate.
**Acceptance criteria:**
- Every spike has a verdict file.
- The S1/S3 numbers are in the ADR-001 status section.
- Open decisions 3 and 5 are closed.
**Test plan:** Checklist against [DoD M0](../definition-of-done.md#m0-spikes).
**Priority:** P0 · **Effort:** 0.5–1 d
**Assumptions:** —
