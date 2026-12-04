# S3 verdict: agent loop, `cms-sdk` and the Event eval (E00-08, E00-09, E00-10)

- **Date:** 2026-10-13.
- **Code:** [`spikes/s3-agent/`](../../../spikes/s3-agent/). It's throwaway. `./run.sh test` runs everything below except the live eval, and `./run.sh check` runs the 50-vs-10 concurrency check.
- **Stack:** Rust 1.98.0, Wasmtime 48.0.5, wit-bindgen 0.62.0, sqlx 0.9.0, minicbor-serde 0.7.1, reqwest 0.13.5, syn 2.
- **Database:** PostgreSQL 17.11 on the local socket, database `wordrust_spike_s3`.
- **Machine:** Apple-silicon Mac, 8 CPUs. **No Docker**, so builds ran in the `local-unsafe-dev` backend (see below).
- **Live gate run 2026-10-17 on `gpt-6.1-sol`: 10/10 passed.** Claude Opus 5.5 has not been run yet (see [Open](#open)).

## Verdict

**S3 passes, including the live gate.**

- **The SDK design works end to end.** A synchronous Rust module written only against `cms-sdk` passes native unit tests against an in-memory site. It also builds to a 287 KB component that runs in the Wasmtime host against Postgres, including the concurrency check: 50 concurrent RSVPs against capacity 10 give exactly 10.
- **The harness is proven.**
  - The agent loop, tools, sandbox trait, transcript, eval runner and report work against a replayed transcript of the reference solution, which passes every hidden check.
  - A plausible wrong solution (no capacity check) is caught and classified.
  - A warm incremental `wasm32-wasip2` build takes **0.8–1.9 s**, against a gate of ≤ 10 s.
- **The S3 gate passes** [V] (2026-10-17, `gpt-6.1-sol`, Docker sandbox): **10/10 runs passed every hidden check, each in 2 build-fix iterations** (gate: ≥ 70% within 8). 5–7 turns per run, every run called `finish`, warm build 0.4–1.2 s, **$0.06–0.08 per run, $0.65 total**. Whether ADR-001 drops its condition is the owner's call; a second provider (Opus 5.5) is still unmeasured.

Four findings change the docs. The most important: **the host must run commands at SERIALIZABLE isolation and re-run the invocation on conflict**. At READ COMMITTED, the natural "count, then insert if below capacity" handler overbooked in 7 of 10 runs.

## Criteria

| Card | Criterion | Result |
|---|---|---|
| E00-08 | `cms-llm`: Anthropic Messages and OpenAI-compatible (OpenAI, Ollama, vLLM), streaming and tool use, one interface, plus a replay provider | **Yes**, with 6 unit tests on recorded SSE streams. Anthropic: thinking blocks kept and echoed back, `input_json_delta` reassembly, invalid tool JSON surfaced rather than run, usage including cache read/write, server-side refusal fallback, automatic prompt caching. OpenAI: parallel `tool_calls` fragments by `index`, `stream_options.include_usage`, cached-token accounting. Keys come only from env vars and are never logged |
| E00-08 | Agent loop: `repo_read`/`search`/`edit` (edits confined to `modules/**`), `build_run`, `checks_run`; no shell; iteration cap 8; transcript JSON | **Yes**, with 6 tool/sandbox unit tests and 5 loop tests using the replay provider and a fake sandbox. Refused edits: outside `modules/`, `..`, `./`, absolute paths, symlinks, and `Cargo.toml`/`module.toml`. Reads that resolve outside the repo through a symlink are refused. The 9th build never reaches the sandbox. Transcripts replay as recorded-LLM fixtures |
| E00-08 | Trivial task on both providers (one live run each) | **Pending live runs.** See [Open](#open) |
| E00-08 | Sandbox dispatch | **Yes**, behind a `Sandbox` trait. `Docker` is written, and its argv is unit-tested: `--network none --read-only --cap-drop ALL --security-opt no-new-privileges --user 10001`, registry read-only, only three fixed env vars. It isn't runnable here; `Dockerfile.sandbox` is provided. `LocalUnsafeDev` is dev-only, refuses to start without `S3_ALLOW_UNSAFE_LOCAL=1`, scrubs the environment (`env_clear`, so no API keys reach build scripts), uses `--offline`, and mirrors the worktree |
| E00-09 | `cms-sdk`: `#[cms::command]`, `#[cms::on]`, `ctx.tx`, `ctx.jobs()`, wit-bindgen hidden, native in-memory `Ctx` | **Yes.** Proc macros add byte-level shims next to the user's function, and `cms::export!{ commands: [...], events: [...] }` builds the `handlers` export. Guests never see WIT. `cms_sdk::testing::MemSite` gives host semantics (whole-invocation rollback, transactional jobs, typed filters) |
| E00-09 | The hand-written Event RSVP module passes native tests | **Yes**, 4/4: success plus job, full event, anonymous or missing event, user-deleted cleanup |
| E00-09 | It compiles to `wasm32-wasip2` and runs in the S1 host against Postgres | **Yes**, 5 host tests: commit of record and job in one transaction, a typed `event_full` error that writes nothing, `unauthenticated`, the `user.deleted@1` event handler, and link failure without the `jobs` capability |
| E00-09 | 50 RSVPs vs capacity 10 → exactly 10 | **Yes, but only at SERIALIZABLE with host retry** (finding 1). 10 of 10 runs correct at 200 concurrent users |
| E00-09 | SDK docs ≤ 20k tokens | **Yes: about 1,640 tokens** (`crates/cms-sdk/SDK.md`, 6.5k chars ÷ 4) |
| E00-10 | Task prompt, hidden acceptance tests, `run-eval.sh` with a results table | **Yes.** The prompt is `eval/task.md`. Hidden checks are the native tests in `eval/hidden/hidden_rsvp.rs` plus `s3-host rsvp-check` (wasm, 50 vs 10, exactly 10 confirmation jobs). The report has pass rate, iterations, turns, tokens, cost, warm build time and a failure taxonomy |
| E00-10 | Warm incremental build ≤ 10 s | **Yes: 1.1–1.9 s** standalone (thin LTO, incremental) and **0.8–1.0 s** in the eval harness. Fat LTO with 1 codegen unit takes 3.3–3.6 s, also a pass |
| E00-10 | ≥ 70% of 10 runs pass within 8 iterations | **Pending live runs** |

### Numbers

| Measurement | Value |
|---|---|
| Component size (thin LTO / fat LTO) | 287 KB / 268 KB |
| Sandbox job, cold cache (`checks_run` / `build_run`) | 26 s / 43 s |
| Sandbox job, new worktree with a warm shared target (`checks_run` / `build_run`) | 7.7 s / 6.4 s |
| Warm incremental wasm build after an edit | 0.8–1.9 s |
| Native `cargo test --no-run` after an edit | 1.6–4.7 s |
| 200 users vs capacity 10, READ COMMITTED | **overbooked (11) in 7 of 10 runs** |
| 200 users vs capacity 10, SERIALIZABLE plus whole-invocation retry | 10 of 10 runs exactly 10. 4–23% extra attempts, 257–458 ms wall time |
| Eval self-test (replayed reference solution) | pass, 2 iterations; hidden native and wasm pass; warm build 0.8 s |
| Eval self-test (replayed "no capacity check") | fail, classified `hidden_native_failed`; wasm check stored 50 |

## Findings that change the docs

1. **Commands must run SERIALIZABLE, with the host re-running the invocation on `40001`/`40P01`.**
   - At READ COMMITTED, the obvious handler ("get event, count RSVPs, insert if below capacity", PLAN §8.3) overbooked under concurrency in 7 of 10 runs.
   - Exposing row locks to guests would put concurrency reasoning in front of the agent. Instead:
     - The host sets `SERIALIZABLE` on command and interceptor transactions.
     - The host re-runs the whole invocation, in a fresh store and transaction, up to a bound.
     - The SDK docs promise that check-then-insert is safe.
   - This is sound because guests are deterministic per input and data, and jobs and email are transactional (enqueued in the same transaction, delivered after commit).
   - Cost measured here: 4–23% extra attempts at 200 concurrent writers on one hot row.
   - Affects extension-api §3 (commands and interceptors), PLAN §8.1, data-model, and E09-06/E10.
2. **minicbor-serde encodes unit, and therefore `serde_json::Value::Null`, as an empty array, not CBOR `null`.**
   - A host that stores JSON (jsonb) and re-encodes it with plain `encode(&value)` produces records that no longer decode into `Option` fields ("unexpected type array … expected i64").
   - Fix: `cms_sdk::types::encode_json` maps JSON `null` to CBOR `null`. Hosts and test backends must use it.
   - Typed structs are unaffected (`None` encodes as `null`).
   - Add to the S1 codec decision and E09-05.
3. **An SDK that wraps imports behind one backend pulls in every import.**
   - S1 showed unused imports are dropped from a component. But `cms-sdk`'s wasm backend references `jobs::enqueue` from a trait method, so every module would import `cms:host/jobs` and need the `jobs` capability.
   - Fix (implemented): each capability is a Cargo feature of `cms-sdk`. `ctx.jobs()` only exists with `features = ["jobs"]`, and the wasm backend only references the import under that feature. An undeclared capability is then a compile error the agent sees in `cargo check`, and the component only imports what's declared. Tested: the module fails to link without the `jobs` capability.
   - This is the "compile-time layer" in extension-api §4.3, which is now required rather than optional. Modules' `Cargo.toml` features must be generated from `module.toml`.
4. **Tool names can't contain dots.**
   - Anthropic and OpenAI both restrict tool names to `[a-zA-Z0-9_-]`.
   - The tools are `repo_read`, `repo_search`, `repo_edit`, `build_run`, `checks_run` and `finish`. `ai-agent.md` and PLAN §10.4 spell them `repo.read`; keep the dotted names as documentation aliases only.

## Smaller findings [I unless marked]

- **Iteration cap definition.** It counts `build_run` + `checks_run` calls (build-fix iterations), as the S3 gate is worded. A separate cap of 60 model turns stops a model that reads forever. Exceeding the cap returns an error to the model and ends the run.
- **Manifests are off limits to the agent.** `repo_edit` refuses `Cargo.toml`, `Cargo.lock` and `module.toml`: dependency and capability changes go through `deps.add` and plan approval (PLAN §10.7).
- **Modules need `serde` as a direct dependency.** `#[derive(Serialize)]` expands to `serde::…`, so the SDK can't fully hide it. The generated module `Cargo.toml` must include it.
- **Exporting from a library works.** wit-bindgen's export macro is generated in the SDK crate (`pub_export_macro`) and invoked from the module through `cms_sdk::bindings::__export_module_world!`, wrapped by `cms::export!`.
- **Cargo fingerprints include absolute paths.** A new worktree path means partly cold builds: 6–8 s in a new worktree vs about 1 s warm in the same one. The Docker backend should always mount the worktree at a fixed path (`/work`) so the shared target cache stays warm across change requests. The local backend uses a stable mirror path per worktree.
- **sqlx 0.9 rejects dynamic SQL strings** unless they're wrapped in `AssertSqlSafe` (the `SqlSafeStr` trait) [V]. The spike binds field names as parameters and builds SQL only from an operator allow-list. The query compiler (E03-07) should use `QueryBuilder` or an audited builder.
- **Anthropic specifics** [V, `claude-api` skill]:
  - On `claude-opus-5-5`, thinking can't be disabled; omit the parameter and use `output_config.effort`. The spike uses `high`; the default is `medium`.
  - Thinking blocks must go back unchanged, so history must be append-only.
  - Forced `tool_choice` returns a 400.
  - `fallbacks: "default"` (beta `server-side-fallback-2026-07-01`) handles refusals.
  - Streamed client tools set `eager_input_streaming`, so tool input must be strictly validated. Invalid input is answered with an `INVALID_JSON` error, never executed.
- **OpenAI** [V]: `gpt-6.1-sol` returns HTTP 400 for function tools combined with `reasoning_effort` on Chat Completions. `cms-llm` now uses the Responses API for OpenAI (`openai_responses.rs`, stateless `store: false`, encrypted reasoning items echoed back like Anthropic thinking blocks). Chat Completions stays for Ollama and vLLM. E12's production `cms-llm` needs the Responses backend.
- **syn 2** was used, although syn 3.0.9 is current, to avoid API churn in a spike. Revisit in E09-08.
- **Docker sandbox, first real use** [V] (2026-10-17). Four harness bugs, all fixed; the `CARGO_HOME` lock concern did not materialise:
  - `env_clear()` on the `docker` CLI dropped `PATH`, so the spawn failed (ENOENT). The CLI now gets `PATH`, `HOME` and `DOCKER_*` only; the container still sees only the fixed `-e` values.
  - The tag `wordrust/sandbox:dev` collided with the M1 builder image (`builder` entrypoint). The spike image is now `wordrust/s3-sandbox:dev`.
  - A relative worktree path is read by Docker as a named volume. Mounts are absolute now.
  - `rust:1.98-bookworm` floats to the latest patch while `rust-toolchain.toml` pins `1.98.0`, so rustup tried to install into the read-only image. The image is pinned to `rust:1.98.0-bookworm`.
- **The eval stops on harness failures.** `docker run` exit 125 ends a run as `sandbox_error`; `run-eval.sh` stops the batch on `sandbox_error` or `llm_error` and smoke-tests the image in the template before any paid run. Before this, two broken batches each spent 10 runs.

## Open

**The Opus 5.5 comparison run.** It needs your approval because it spends money (estimated $1–3 per run [I]; the GPT-6.1 Sol estimate of $0.40–1.20 measured about 8× lower, so [S] Opus may also come in under its estimate):

```sh
cd spikes/s3-agent
./run-eval.sh 10 anthropic claude-opus-5-5 --i-approve-spend    # needs ANTHROPIC_API_KEY; builds the sandbox image itself
```

**Other open items:**
- **An Anthropic live run** (E00-08). The Opus eval above covers it.
- **A local-model score** (Ollama), as M2 requires: `./run-eval.sh 10 ollama qwen3-coder`. It's free, but needs Ollama installed.
