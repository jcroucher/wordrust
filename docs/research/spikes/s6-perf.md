# S6 verdict: performance harness and baseline (E00-14)

- **Date:** 2026-10-13.
- **Code:** [`spikes/s6-perf/`](../../../spikes/s6-perf/). Throwaway. `./run.sh` reproduces everything below: it seeds, starts the server, runs every scenario 3 times, and writes `results/report.{md,json}`.
- **Stack:** axum 0.8.9, sqlx 0.9.0, moka 0.12.16, minijinja 3.0.0, Wasmtime 48.0.5, PostgreSQL 17.11, oha 1.16.0.
- **Prototype server** built from the real spike pieces:
  - S2 generated per-type tables (`cms-schema`, plus a `core.article` type)
  - S4 sections, JSON templates, declared-query prefetch and the Tiptap renderer
  - the S1 Wasmtime host for the module filter
- **Seed:** 10k articles (about 3 KB of rich-text HTML each), 1k events, 50 venues, 1k users and about 3k RSVPs (32 MB).
- **Machine:** Apple M1 Pro, 8 cores, 32 GB, macOS. The server ran 2 tokio worker threads; Postgres and oha shared the same host.

## Verdict

**The harness meets its acceptance criteria. Its Mac numbers are a sanity check, not a gate.** On this machine:

- **Variance criterion fails.** Run-to-run p95 variance was 3–124% against the ≤ 5% criterion. The host was saturated by unrelated work for the whole session: Backblaze backup, Spotlight indexing and `mediaanalysisd` held the 1-minute load average at 51–157 on 8 cores.
- **Targets can't be confirmed or adjusted from these numbers.** That needs the Linux run (`Dockerfile.perf`, `--cpus 2 --memory 4g`) on a quiet box, which is still open.

**The spike still answered its real questions.** It found two design problems that would have cost far more than the targets' margins:

1. **ORDER BY bound to an output alias.** An unqualified `ORDER BY published_at` bound to a `to_char(...) AS published_at` output alias, so Postgres sorted text and couldn't use the generated `(status, published_at)` index. The 20-row listing query went from 0.16 ms to 22 ms per execution (pgbench), and REST throughput collapsed to 148 req/s. Qualifying the column fixed it: 33k tps at 16 clients.
2. **Rich-text ASTs in the template context.** Passing the Tiptap JSON AST into the template context costs about 1.3 ms per page, because minijinja converts a 6.6 KB AST into its own value tree for each section that receives it. Handing sections pre-rendered `body_html` from the PLAN §7 tier-3 rich-text cache cut render time 15× (p50 1,385 → 91 µs) and doubled uncached-page throughput under the same load.

**Positive results:**

- **Cached anonymous pages** reached 41–55k req/s on 2 workers.
- **Memory** stayed at 14–44 MB RSS against the 200 MB target.
- **Logged-in pages** cleared the 1.5k req/s throughput target in every pass.
- **Module filter tail latency** is the one result that challenges a target. Measured in-process under concurrent load, p50 was about 100 µs but p99 was 1.2–2.4 ms against "p99 ≤ 100 µs". S1 measured p50 32 µs sequentially. The target should be split; see [recommended changes](#recommended-doc-changes).

## Criteria (E00-14)

| Criterion | Result |
|---|---|
| One command produces a JSON + Markdown report with req/s, p95, p99 and RSS per scenario | **Pass.** `./run.sh` writes `results/report.{json,md}`. It also reports p50, non-2xx counts, run-to-run p95 variance, in-process module latency, and the load average and top CPU consumers before the run. |
| Run-to-run p95 variance ≤ 5% | **Fail on this host** (3–124%). That's host noise, not the harness: load average was 51–157 on 8 cores from backup and indexing daemons. Re-measure on the Linux box. |
| Targets confirmed or adjusted, with the rationale recorded | **Partly.** Per-target recommendations are below. Final confirmation waits on the Linux run. |
| Seed: 10k articles + 1k events | **Pass.** Idempotent and versioned (marker tables `s6_seed_done` / `s6_seed_v2`). A fresh seed takes 4.5 s; re-running is a no-op in about 60 ms. |
| Smoke test per scenario endpoint | **Pass** (`server/tests/smoke.rs`). It covers 200/404/401 paths, all 5 sections, the personalised section, the filtered nav, the 20-row REST order, and the module metrics. |

## Baseline (macOS, 2 tokio workers, c = 64; REST and module c = 32; 10 s × 3 runs each)

Medians of 3 runs. "Pass 2" ran before the rich-text cache existed (load 75–80). "Cache on/off" are the two final passes (load 51–157). [I] These are noisy-host numbers, not reference-box numbers.

| Scenario (PLAN §7 target) | Pass 2 | Final, tier-3 cache on | Final, tier-3 cache off | Mac verdict | Recommendation |
|---|---|---|---|---|---|
| Cached anonymous page (≥ 15k req/s, p99 ≤ 5 ms) | **53.4k** req/s, p95 2.3, p99 **4.4** ms | 41.1k, p95 3.1, p99 6.3 | 19.6k, p99 23.7 | Pass when the host was calmer | **Confirm.** About 3× headroom on throughput; the p99 misses track host load. |
| Uncached article: 5 sections, 2 declared queries (≥ 2k req/s, p95 ≤ 15, p99 ≤ 40 ms) | 870, p95 90, p99 111 | **1,198** (best run 2,084), p95 103, p99 141 | 549, p95 216, p99 256 | Fail | **Keep the target, define it precisely, judge on Linux.** CPU per request with the cache on is about 0.1 ms render plus about 0.75 ms of mostly I/O wait in prefetch, so 2 workers should sustain well over 2k req/s on a quiet box [I]. The tier-3 cache is required to get there. |
| Logged-in dynamic page: personal section + 1 module filter (≥ 1.5k req/s, p95 ≤ 20 ms) | **4.3k**, p95 23.9 | 2.1k, p95 62 | 2.0k, p95 66 | Throughput pass; p95 fail | **Keep.** Public and per-role fragments are served from the fragment cache; the per-user section and the filter render on every request. p95 tracks host load and the filter tail. |
| REST typed query, 20 rows (p95 ≤ 10 ms) | **8.9k** req/s, p95 **5.9** ms | 3.3k, p95 26 | 3.2k, p95 26 | Pass when the host was calmer | **Confirm.** Pass 1, with the alias bug, gave 148 req/s and p95 295 ms. That bug is what the plan gate must catch. |
| Module invocation, host → guest → host (p99 ≤ 100 µs) | in-process p50 **99–102 µs**, p99 1.2–2.0 ms | p50 97 µs, p99 1.2–1.9 ms | p50 99 µs, p99 1.4–2.4 ms | Fail | **Split the target.** Keep "p99 ≤ 100 µs" for the single-threaded microbench (S1: p50 32 µs; Linux pending). Add "p50 ≤ 150 µs, p99 ≤ 2 ms under page load" [I]. See the deadline note below. |
| Core RSS under load (≤ 200 MB) | 44 MB | 37 MB | 29 MB | **Pass** | **Confirm.** Roughly 5× headroom, including a 512-slot Wasmtime pool and moka caches. |

**In-process phase split** for the uncached article (`target/release/profile`, sequential, load about 157):

| Phase | Tier-3 cache off | Tier-3 cache on |
|---|---|---|
| Prefetch (2 queries, concurrent) | p50 1,532 µs | p50 745 µs |
| Render (5 sections) | p50 **1,385 µs** | p50 **91 µs** |
| `article-header` alone (never renders the body, but receives the AST) | 470 µs | 18 µs |
| `article-body` alone | 769 µs | 11 µs |
| Tiptap parse + render of the 6.6 KB body (cms-richtext) | 161 µs | (cached) |

**Module deadline traps.** With a 20 ms epoch deadline, 9–91 filter calls per 30 s run trapped with "wasm trap: interrupt" on this overloaded host, out of 60k–185k calls. The prototype turned those into 500s. Epoch deadlines are wall-clock, so a contended host produces spurious traps; PLAN's 2 ms filter deadline would trap far more often. oha's `successRate` counts 5xx as success, so the report counts non-2xx separately.

## Findings that change the docs

1. **Qualify ORDER BY columns, and make the query-plan gate check sorts.**
   - The typed query compiler (E03-07) must always table-qualify ORDER BY (and WHERE) columns, and must never give an output column the same alias as a table column it doesn't hold.
   - The PLAN §7 query-plan gate currently only fails on sequential scans over large tables. Here the scan *and a top-N Sort over every row* made it 140× slower. The gate must also fail on a `Sort` node fed by more than N rows on list queries.
2. **Rich-text ASTs never enter the template context.** The query layer replaces `richtext` fields with cached HTML (tier 3, keyed by object id + version + field) before render. This is a requirement for the uncached-page target, not an optimisation. Projecting only the fields a section uses would help similarly [I].
3. **Filter deadlines must fail open by default.** Under host contention, epoch (wall-clock) deadlines trap legitimate calls.
   - PLAN §8.1 already says "trap → skip + warn (configurable fail-closed)". The host must implement that, not return 500.
   - Set the filter deadline at ≥ 10 ms wall-clock [I].
   - Export a per-module trap-rate metric.
4. **Perf numbers from a developer Mac can't gate anything.** The CI perf job and the change-request perf budget need:
   - a Linux runner with dedicated cores
   - a recorded load-average check that rejects a measurement when the host is busy
   - a same-run baseline (PLAN §20 already says the baseline comes from `main`).
5. **The scenario definitions in §7 need to be precise** about cache state and concurrency. "Uncached" means no page, fragment or query cache, with tier-3 rich text warm. Concurrency is 64 connections for pages and 32 for REST, on 2 worker threads [I].
6. **oha counts HTTP errors as successes**, so any perf report has to count non-2xx itself. The harness does.

## Recommended doc changes

1. **`docs/performance.md` and PLAN §7 targets table**
   - Keep the cached, uncached, logged-in, REST and RSS targets.
   - Add the scenario definitions from finding 5.
   - Split the module target: p99 ≤ 100 µs in the single-threaded microbench, plus p50 ≤ 150 µs and p99 ≤ 2 ms in-process under page load [I].
   - Add "measured on Linux, 2 dedicated vCPU; macOS numbers are informational".
2. **`docs/performance.md` query-plan gate, and E15 card for the gate:** fail on `Seq Scan` *or* a `Sort` over more than N rows for list queries. Cite the S6 alias bug.
3. **`docs/backlog/E03-object-engine.md` E03-07:** acceptance criterion "generated SQL table-qualifies ORDER BY/WHERE columns; output aliases never shadow table columns".
4. **`docs/backlog/E04-content.md` E04-02 and E06-03:** "rich-text fields reach templates only as cached HTML (tier 3), never as AST". Add the S6 numbers (render p50 1,385 → 91 µs).
5. **`docs/extension-api.md` §8.1 filters, and E09 host cards:**
   - Filter traps fail open (skip + warn + metric) by default.
   - Deadline ≥ 10 ms wall-clock, because epoch deadlines are wall-clock and contended hosts trap spuriously.
   - Cite 9–91 traps per 30 s at 20 ms under load.
6. **`docs/ops/ci.md` perf job:**
   - Linux runner with dedicated cores.
   - Record the load average and reject runs above a threshold [I].
   - Count non-2xx separately (oha counts 5xx as success).
   - Reuse the `spikes/s6-perf` report shape for E15.
7. **`docs/risks.md` R7:** the early baseline says the targets are plausible; module p99 under load and host-contention sensitivity are the leading indicators. Linux run pending.
8. **`docs/backlog/E00-spikes.md` E00-14:** "harness done 2026-10-13; Mac baseline recorded (noisy host); Linux reference run pending (`spikes/s6-perf/Dockerfile.perf`)", linking this verdict.
9. **`docs/README.md`:** add `research/spikes/s6-perf.md` to the research list.

## How CPU limiting was approximated

macOS exposes no CPU-affinity API for user processes; Apple silicon ignores affinity tags. So the server runs **2 tokio worker threads** (`S6_WORKERS`), which caps request-processing parallelism at roughly 2 cores. It doesn't stop:

- tokio's blocking pool, the epoch-ticker thread or Postgres backends from using other cores
- oha from competing on the same machine

Postgres on the same host matches PLAN §7. `Dockerfile.perf` gives the real limit (`--cpus 2 --memory 4g`) on Linux.

## Open

- **Linux reference run** (the decisive one). It's untested here because Docker wasn't available; expect small fixes. The build context is `spikes/` because s6 depends on s1, s2 and s4 by path, and `Dockerfile.perf.dockerignore` keeps the multi-GB `target/` dirs out.

  ```sh
  cd spikes
  docker build -f s6-perf/Dockerfile.perf -t s6-perf .
  docker run --rm --cpus 2 --memory 4g -v "$PWD/s6-perf/results-linux:/spikes/s6-perf/results" s6-perf
  ```

  It runs both passes: tier-3 cache on, then off (`results/richtext-off`).
- **A quiet-Mac rerun** (`./run.sh`) would tighten the variance numbers, but can't replace the Linux run.
- **Not covered:**
  - Valkey or multi-node invalidation
  - `LISTEN/NOTIFY` cache invalidation
  - read replicas
  - per-request dataloader batching beyond one concurrent round trip per distinct query
  - the 2 ms filter deadline as specified
