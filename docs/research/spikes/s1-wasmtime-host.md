# S1 verdict: Wasmtime component host (E00-02 … E00-05)

- **Date:** 2026-10-13.
- **Code:** [`spikes/s1-wasmtime-host/`](../../../spikes/s1-wasmtime-host/). It's throwaway; `./run.sh test` and `./run.sh bench` reproduce everything below.
- **Stack:** Wasmtime 48.0.5 (the LTS pin), wit-bindgen 0.62.0, Rust 1.98.0, sqlx 0.9.0, PostgreSQL 17.11.
- **Machine:** Apple-silicon Mac, 8 logical CPUs, macOS. This is **not** the perf reference box (Linux, 2 vCPU / 4 GB). The Linux run is pending; see [Open](#open).

## Verdict

**Conditional pass. The architecture holds.** On this machine, three of the four S1 gates pass with a wide margin.

The p99 gate for instantiate + call fails here: 262 µs against a 100 µs target. The median is 32 µs, and the guest call itself takes 3 µs. Almost all the cost and tail is in instantiating and tearing down the pooled instance, i.e. memory reset. That path differs on Linux: Wasmtime's copy-on-write heap images use `memfd`, which macOS doesn't have. **ADR-001 stays conditional until the Linux run** (`Dockerfile.bench`) gives the reference-box number.

The functional questions are all answered "yes":
- async host functions with a synchronous guest
- a host-held Postgres transaction exposed as a WIT resource
- epoch deadlines
- capability gating at link time
- no deadlocks under concurrency

## Gate results

| Gate (PLAN ADR-001, §20) | Target | Measured (macOS, 8 CPU) | Result |
|---|---|---|---|
| Instantiate (`InstancePre`, pooling) + call | p99 ≤ 100 µs | p50 **32 µs**, p99 **262 µs**, p99.9 583 µs (100k sequential) | **Fail here; Linux pending** |
| 50 KB payload across the boundary | ≤ 1 ms | raw bytes: p50 38 µs, p99 251 µs. Full CBOR (minicbor) decode + re-encode in the guest plus host encode/decode: p50 300 µs, p99 960 µs | Pass (the CBOR p99 is near the limit) |
| RSS per live instance | ≤ 2 MB | **109 KiB** (1,000 live instances, each after one 4 KB call) | Pass |
| Cranelift compile, 1–2 MB component | ≤ 2 s | 985 KB: **204 ms**. 1.9 MB: **353 ms** (cold, parallel compilation, 8 cores) | Pass. Expect roughly 3–4× on 2 vCPU [I], which still passes |

**Concurrency, in-memory tx:** 64 tasks gave 63,140 invocations/s, with p50 77 µs and p99 991 µs.

**Concurrency, Postgres:** 64 tasks on a 16-connection pool ran 1,280 transactions at about 6,000/s, with no deadlock.

### Where the time goes (phase split, 50k invocations)

| Phase | p50 µs | p99 µs |
|---|---|---|
| `Store::new` + empty `WasiCtx` | 0.6 | 10.5 |
| `instantiate_async` from `InstancePre` | 14.1 | 192.3 |
| `run-command` call (echo) | 3.1 | 44.3 |
| Drop store (instance returned to pool, memory reset) | 15.3 | 214.0 |

Knobs tried on macOS:
- `async_stack_zeroing(false)` brings the instantiate and drop p99 to about 110–130 µs.
- A 256 KiB async stack and `*_keep_resident` (1–4 MiB) didn't move the tail meaningfully.

**Keep stack zeroing on.** It's a security control (C14), and it's not the dominant cost.

## Functional results (all automated, 11 tests pass)

| Card | Criterion | Result |
|---|---|---|
| E00-02 | Guest builds with plain `cargo build --target wasm32-wasip2`, no cargo-component | Yes. Needs `generate_all` in `wit_bindgen::generate!`, because the guest package depends on `cms:host`. Fixture is 60 KB; 211 KB with serde and the codecs |
| E00-02 | Bench reports p50/p99 over ≥ 100k iterations | Yes (`bin/bench`, hdrhistogram) |
| E00-02 | Epoch deadline stops an infinite loop, and the host keeps serving | Yes. A 5-tick (5 ms) deadline traps in under 100 ms, and the next call on the same engine and module succeeds |
| E00-03 | A guest create in a tx, then host rollback, leaves 0 rows | Yes, both for a typed guest error and for a trap. The connection goes back to the pool |
| E00-03 | Commit leaves 1 row; `get` sees the uncommitted row in the same tx | Yes |
| E00-03 | ≥ 64 concurrent invocations don't deadlock tokio | Yes: 64 tasks on a 16-connection pool, multi-thread runtime |
| E00-04 | Size and speed for both codecs; open decision 3 | See [Codec](#codec-open-decision-3). **Decided: CBOR via `minicbor-serde`** |
| E00-05 | Compile, RSS and the LTS pin | Compile and RSS pass. **48.x pin confirmed**: nothing in S1 needed 49+ |

## Codec (open decision 3)

| Codec | Rsvp bytes | 50 KB page bytes | Native encode p50 µs | Native decode p50 µs | Boundary round trip p50 / p99 µs | Old reader, new data | New reader, old data |
|---|---|---|---|---|---|---|---|
| postcard 1.1.3 | 116 | 55,728 | 18 | 50 | 213 / 1,290 | ok | **error: "Hit the end of buffer"** |
| CBOR, ciborium 0.2.2 | 151 | 68,836 | 31 | 160 | 535 / 1,638 | ok | ok |
| CBOR, minicbor-serde 0.7.1 | 151 | 68,836 | 21 | 71 | 300 / 961 | ok | ok |

**Decision: CBOR, encoded with `minicbor-serde`.**

- **postcard is positional.** A new reader can't decode a record written before an optional field was added. Releases N and N-1 run side by side (ADR-009), and outbox events and jobs outlive releases, so postcard would need a versioned envelope for every payload. CBOR is self-describing and handles both directions with plain serde attributes.
- **minicbor-serde vs ciborium.** minicbor-serde is about 2× faster than ciborium and is maintained (0.7.1, 2026-07). ciborium's last release was 2024-01.
- **Cost.** About 25% more bytes than postcard, and about 40% slower decode. Both are acceptable inside the budgets.
- **Caveat (found in S3).** Don't encode a `serde_json::Value` with plain `encode`: minicbor-serde turns `Value::Null` into an empty CBOR array, and an `Option` field then fails to decode. Hosts use an `encode_json` helper that maps null to CBOR null.
- **Follow-up.** The decode p99 on a 50 KB page sits near the 1 ms gate. Large lists should travel as handles or cursors (PLAN §7) rather than as one payload.

## Findings that change the docs

1. **The documented WIT didn't parse.** `objects.tx.create` named a parameter `record`, which is a WIT keyword. It's renamed to `data` in `extension-api.md` and PLAN §8.2.
2. **Unused imports never reach the component.** wit-component drops world imports the guest doesn't call, so the fixture imports only `types` and `objects`. Two consequences:
   - **Gating is structural and cheap.** Link only the interfaces the manifest declares. A module that calls an undeclared interface fails at `instantiate_pre`, with an error naming the import: "component imports instance `cms:host/email@1.0.0`, but a matching implementation was not found". This is tested.
   - **The SDK doesn't need to generate a narrowed world per module** (extension-api §4.3 [I]). The deployer can instead diff the component's actual imports against `module.toml` capabilities and report the gap before linking.
3. **Rust std pulls in more WASI than the docs said.** The docs said a guest needs only clocks and random. A plain `wasm32-wasip2` guest actually imports:
   - `wasi:io/{poll,error,streams}`
   - `wasi:clocks/monotonic-clock`
   - `wasi:cli/{stdin,stdout,stderr,environment,exit}`
   - `wasi:cli/terminal-*`

   The host must link these. The spike links all of `wasmtime_wasi::p2` with an empty `WasiCtx` (no preopens, no env, no network, stdio discarded). M0.5 should link a narrower set: stub stdio to the `log` import, and refuse `filesystem` and `sockets` at link time [I].
4. **Wasmtime 48 has its own error type** (`wasmtime::Error`, re-exported from `wasmtime-internal-core`), not `anyhow::Error`. Host code should use `wasmtime::Result` at the boundary. Affects E09 cards.
5. **`Config::async_support` is deprecated and does nothing in 48.** Async is always available. Host imports declare `imports: { default: async | trappable }` in `bindgen!`.
6. **The transaction resource pattern works as designed.**
   - The host pushes the `TxRes` into the store's `ResourceTable` and passes the guest a `borrow<tx>`.
   - After the call, the host deletes the resource and commits on `Ok` or rolls back on a guest error or trap.
   - The guest never sees commit or rollback.

## Open

- **Linux reference-box run.** It decides the p99 gate. Run:

  ```sh
  cd spikes/s1-wasmtime-host
  docker build -f Dockerfile.bench -t s1-bench .
  docker run --rm --cpus 2 --memory 4g s1-bench
  ```

  If p99 is still over 100 µs on Linux, the roadmap S1 fallbacks apply, in this order [I]:
  1. **Accept a 250 µs p99.** It's still small against the 15–40 ms page budgets, and PLAN §7 calls modules on the hot path only for filters and interceptors.
  2. **Pre-instantiate a small per-module warm pool off the request path.** This keeps one fresh store per invocation, but moves instantiation off the critical path.
  3. **Reconsider which hook types run as WASM on hot render paths.**
- **Compile time on 2 vCPU** wasn't measured. It's in the Linux run.

## Not covered by S1

These are covered by the cards listed: `find`, `update` and `delete-where` (E09-06); read-only snapshots (E09-06); egress (M2); the `cms-sdk` macros (S3, E00-09).
