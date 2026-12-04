# E09 Module host

- **Goal.** A production Wasmtime host (PLAN §7, §8.2, C14, ADR-012):
  - pooling + epochs + async
  - the `cms:host@1` WIT
  - a capability linker
  - a payload codec
  - `cms-sdk` macros with a native test `Ctx`
  - deployer-side compile with an HMAC'd `.cwasm` cache
- **Milestones.**
  - M0.5: everything except WIT cross-version CI.
  - M2: cross-version CI, coredumps.
- **Dependencies.**
  - E00 S1/S3 verdicts (codec, LTS pin)
  - E03-05 (`site-types`)
- **Effort.** 4–6 wk (PLAN §16). Task sum 19–20.5 d (≈ 3.8–4.1 wk).
- **Note.** PLAN's example card "E9-03 Capability linker" is sized 3–4 d, which breaks the ≤ 2 d rule. It is split here into E09-03 and E09-04.

---

### E09-01 Engine config: pooling, epochs, CoW, async [SK]
**Description:** Productionise the S1 host. One shared `Engine` per release set with the pooling allocator, CoW, epoch interruption (ticker thread), `async_support`, `async_stack_zeroing`, and memory caps. One `Store` per invocation. Deadline per primitive (filters 2 ms, interceptors 5 ms, commands configurable [I]).
**Acceptance criteria:**
- The infinite-loop guest is interrupted within deadline + 1 epoch tick.
- A guest that grows memory past its cap traps.
- Host p99 invocation overhead is ≤ 100 µs on the reference box.
**Test plan:** Integration tests + criterion bench in CI (perf job).
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** The epoch tick is 1 ms [I].

### E09-02 `cms:host@1` WIT package [SK]
**Description:** Finalise the WIT from S1: `types`, `objects` (tx resource, `read-only`), `email`, `jobs`, `http-egress`, `settings`, `log`, and the `world module` exporting `cms:guest/handlers@1.0.0`. Versioned directory layout (`wit/cms-host/v1/`, Zed-style `since_vN`).
**Acceptance criteria:**
- The WIT parses with wit-parser.
- Host bindings generate.
- The fixture guest builds against it.
**Test plan:** CI WIT parse + fixture build.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —

### E09-03 Capability linker: structural import gating [SK]
**Description:** Parse `module.toml` capabilities. Build a per-module `Linker` that defines only the declared imports, so undeclared imports fail instantiation.
**Acceptance criteria:**
- A module importing `email` without declaring `email:send` fails to instantiate with `undeclared_import:email`.
- A fixture-module matrix (each import × declared/undeclared) behaves as expected.
**Test plan:** A fixture-module matrix (PLAN §16 example card).
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** —

### E09-04 Capability linker: per-call object grants and egress allow-list [SK]
**Description:** Inside `objects`, check type-level read/write grants (`objects:events.*:rw`) on every call. `http-egress` checks the host allow-list (and the egress proxy enforces it again in M2).
**Acceptance criteria:**
- Writing an undeclared type returns `forbidden`.
- Fetching a non-allow-listed host returns `forbidden`.
- The p99 overhead added by the checks is ≤ 5 µs.
**Test plan:** Fixture matrix + micro-bench.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —

### E09-05 Payload codec [SK]
**Description:** Implement the E00-04 codec choice for `list<u8>` payloads, using `site-types` serde structs on both sides. Version-tolerant decoding (unknown optional fields ignored).
**Acceptance criteria:**
- A round-trip property test passes.
- A guest built against an older `site-types` minor (missing an optional field) still decodes.
- Stored JSON values go through `encode_json`: a JSON `null` round-trips into an `Option` field as `None`. Plain `encode` turns `Value::Null` into an empty array ([S3](../research/spikes/s3-agent.md)).
**Test plan:** proptest + a compatibility fixture.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —

### E09-06 Host implementations: objects, jobs, settings, log [SK]
**Description:** Wire the WIT imports to E03 (CRUD + query compiler, permission predicates), E08-01 (jobs), settings and tracing. The tx handle maps to the host-held sqlx transaction.
**Acceptance criteria:**
- The RSVP fixture's capacity check is correct under 50 concurrent RSVPs against capacity 10: exactly 10 succeed.
- Command and interceptor transactions run `SERIALIZABLE`; on `40001`/`40P01` the host re-runs the whole invocation (fresh store and tx) up to the retry cap. The 50-vs-10 test passes 10 of 10 times with the naive count-then-insert handler ([S3](../research/spikes/s3-agent.md)).
**Test plan:** A concurrency integration test.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** Serialisable isolation or `SELECT … FOR UPDATE` in the SDK's `count`-then-create pattern [I]. Chosen here and documented in the SDK.

### E09-07 Host implementation: email (stub transport) [SK]
**Description:** The `email.send` import enqueues an email job. M0.5 uses a log/capture transport. E09b replaces it with real transports.
**Acceptance criteria:** An RSVP produces one captured confirmation email after commit, and none on rollback.
**Test plan:** Integration test.
**Priority:** P0 · **Effort:** 0.5 d
**Assumptions:** The log-only transport is an [I] stand-in because E09b is M1.

### E09-08 `cms-sdk` macros and prelude [SK]
**Description:** `#[cms::command]`, `#[cms::query]`, `#[cms::on]`, `#[cms::interceptor]`, `#[cms::filter]`, `ctx.tx`, `ctx.objects::<T>()`, `ctx.jobs()`, `ctx.email()`, and the `err!`/`ensure!` macros. Hides wit-bindgen. Synchronous API only.
**Acceptance criteria:**
- The PLAN §8.3 Rust snippet compiles unchanged (modulo the generated types).
- Macro misuse yields a compile error with a hint [I].
- Each capability API is behind an SDK Cargo feature, and the module's features are generated from `module.toml`. A module without `jobs` has no `cms:host/jobs` import in its component ([S3](../research/spikes/s3-agent.md)).
- The generated module `Cargo.toml` lists `serde` as a direct dependency (the derives expand to `serde::…`).
**Test plan:** trybuild compile-pass and compile-fail tests [I].
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —

**Status:** done 2026-10-14 for the macros, prelude and capability features (`crates/cms-sdk`, `crates/cms-sdk-macros`); `jobs`, `email` and `http` are SDK features. Module features generated from `module.toml`: done for new modules, which the builder writes from the approved plan (`builder::scaffold::module_cargo_toml`: `jobs` → `jobs`, `email:send` → `email`, `http:<host>` → `http`; `serde` is a direct dependency). The from-scratch events module (`objects:events.*:rw` only) gets no features, and its release links with no `jobs` or `email` interface defined, so its component imports neither [V: `tests/agent.rs` `one_chat_request_adds_an_event_type_from_scratch`]. Not yet: regenerating features when an existing module's capabilities change (that needs a plan-approved capability change, E12-14), and trybuild compile-fail tests.

### E09-09 Native in-memory test `Ctx` [SK]
**Description:** A native implementation of `Ctx` (in-memory objects, a captured jobs/email outbox), so module unit tests run with `cargo test`.
**Acceptance criteria:**
- The Event module unit tests pass natively.
- The same logic passes the WASM integration tests in `test-host`.
**Test plan:** A dual-run CI job.
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** —

### E09-10 `test-host` binary [SK]
**Description:** Runs a module's integration tests as WASM against a preview DB in the sandbox, using the real host and linker.
**Acceptance criteria:**
- Running `test-host` on modules/events reports pass/fail per test as JSON.
- An undeclared capability fails as it would in production.
**Test plan:** Self-test with fixture modules.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —

### E09-11 Deployer compile + HMAC'd `.cwasm` cache [SK]
**Description:** The deployer compiles `.wasm` with Cranelift itself. It caches `.cwasm` in `data/cache/cwasm/` (writable only by the host) with an HMAC, and verifies the HMAC before `Module::deserialize`. It never accepts external `.cwasm`.
**Acceptance criteria:**
- A tampered `.cwasm` is rejected and recompiled.
- A release containing `.cwasm` is rejected.
- The cache directory is not writable by builder or sandbox (compose check).
**Test plan:** Integration tests. A tamper test.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** The HMAC key is derived from the master secret [I].

### E09-12 `cms sdk docs` bundle for agent context [SK]
**Description:** Package the pinned SDK docs, WIT files and examples into a bundle the context builder includes (§10.3).
**Acceptance criteria:** The bundle is generated in CI, fits the token budget [I: ≤ 20k], and its examples compile.
**Test plan:** A CI doc-test.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —

### E09-13 WIT cross-version CI
**Description:** Compile fixture modules against every supported WIT major (current + previous) and run them in the current host.
**Acceptance criteria:** A `cms@1` fixture runs on a host that supports `@1` and `@2` (simulated with a v2 dir).
**Test plan:** CI matrix.
**Priority:** P1 · **Effort:** 1–1.5 d · **Milestone:** M2
**Assumptions:** —
**Status:** done 2026-10-18 ([extension-api §7](../extension-api.md#7-contract-versioning-and-deprecation)). [V] The host runs `cms@1` and a simulated `cms@2` (`wit-preview-v2/`, feature `wit-v2-preview`) side by side, picking the major from `module.toml`'s `contract`; the CI `wit-versions` matrix builds the `hostile` and `guard` fixtures against both and runs them on one host (`crates/cms-host/tests/versions.rs`, 3 tests); a production build refuses `cms@2` (`a_production_host_runs_only_cms1`).

### E09-14 WASM coredumps on trap in the sandbox
**Description:** Capture coredumps for traps in `test-host`/sandbox runs and attach them to the change-request report.
**Acceptance criteria:** A trapping fixture produces a coredump artifact, and the agent's `jobs.inspect` can reference it.
**Test plan:** Integration test.
**Priority:** P2 · **Effort:** 1 d · **Milestone:** M2
**Assumptions:** —
**Status:** done 2026-10-19 ([extension-api §9](../extension-api.md#9-observability)). [V] `test-host --coredumps` captures a Wasm core dump per trap (the production engine never does); the trap message names the file, and the checks gate copies each run's dumps into the builder's store and lists them in the report (`coredumps`). Tests: `a_trap_writes_a_coredump_only_when_asked_to` (cms-host), `a_trap_in_a_host_scenario_leaves_its_coredump_in_the_report` (builder: a component-only panic in `events.rsvp@1`, 10 dumps kept). [V] A failed job in a scenario keeps its error, coredump note included, in `jobs.last_error`, which `jobs.inspect` (E12-13) reads.
