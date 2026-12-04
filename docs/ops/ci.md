# Our CI

The CI for **this repo** (core, SDKs, admin, images). The **per-site checks gate** that agent change requests pass through runs in the sandbox, and is covered in `../ai-agent.md` and PLAN §10.1. Source: PLAN §14 "Our CI", §7, §8.3, ADR-012, §4 (Tiptap gap), §19.

Evidence tags: **[V]** verified, **[S]** secondary source, **[I]** inference or added detail.

## 0. As built (E01-06)

[`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) runs these jobs on every PR and on pushes to `master`:

| Job | Covers (stages below) |
|---|---|
| `rust` | stage 1: fmt, clippy `-D warnings`, `cargo test --workspace` against a `postgres:17.11` service; the `wasm32-wasip2` fixture modules in `examples/` (build + native tests) |
| `admin` | typecheck, Vitest, build |
| `e2e` | stage 5: the content-slice e2e (`scripts/e2e.sh`), with the browser's system libraries installed |
| `supply-chain` | stage 1: `cargo-deny` ([`deny.toml`](../../deny.toml)) and gitleaks ([`.gitleaks.toml`](../../.gitleaks.toml)) |
| `strangler` | E14-14: `scripts/strangler-test.sh` runs [`deploy/caddy/strangler.Caddyfile`](../../deploy/caddy/strangler.Caddyfile) in Caddy 2.11.7 against two stand-ins and checks each rule ([cutover.md §3](cutover.md#3-the-strangler)) |
| `wp-fixture` | E14-01: `assert-fixture.php` on the committed M5 fixture site ([`fixtures/wp-site/`](../../fixtures/wp-site/README.md)); `nightly.yml` regenerates it from scratch in Docker and asserts again |
| `nightly.yml` `parity` | E14-12: `scripts/wp-fixture-live.sh`: the fixture WordPress served in Docker against the same export imported with the default theme; fails on a missing URL, a broken internal link, or a title, description or H1 mismatch (the two SEO-plugin posts excepted: the fixture WordPress has no Yoast or Rank Math); uploads `target/parity-fixture.json`. The same script runs E14-15's REST source test (the site read with an application password matches the export and imports the same) |
| `nightly.yml` `fuzz` | E14-02, E14-03: 10 minutes each of cargo-fuzz on the WXR parser and the PHP unserializer (`crates/cms-wp/fuzz`, pinned nightly) |
| `image` | stage 9 (single-arch for now): builds `deploy/Dockerfile`; `compose up --wait`; asserts `/healthz`, read-only root filesystems and UID 10001; runs `cms init` |

[`.github/workflows/perf.yml`](../../.github/workflows/perf.yml) (E15-02) is separate: stage 7 on a self-hosted reference runner, per push to `master`, nightly and on demand (§5).

- **Test databases.** Tests read `CMS_TEST_DATABASE_URL` (cms-core, cms), `CMS_TEST_PG` (cms-schema) and `PGHOST`/`PGUSER`/`PGPASSWORD` (e2e). Locally, they fall back to the Unix socket in `/tmp` as `$USER`. The database name is `wordrust_test` unless `CMS_TEST_DB` names another, so parallel runs (several worktrees or agents) can each use their own and not wipe each other's schemas.
- **Not yet in CI:**
  - stage 2 (WIT cross-version)
  - stage 3 (Tiptap goldens against Node; the Rust side runs in `rust`)
  - stage 6 (rebuild-survival, E09d-09)
  - stage 8 (restore drill)
  - stage 10 (docs)
  - multi-arch images (E01-08)
- **Stage 4 (query-plan gate)** runs inside `rust`: `crates/cms-core/tests/plan_gate.rs` seeds 6k articles and fails on a large seq scan or sort in any generated query shape (E15-07, [`../performance.md`](../performance.md#9-as-built-m1-2026-10-16)).
- **Unverified.** The workflows have been reviewed by hand and their YAML parses, but they haven't run on GitHub yet. `perf.yml` needs the self-hosted `perf-reference` runner, which doesn't exist yet.

## 1. Pipeline stages

| # | Stage | Contents | Trigger [I] | Blocking |
|---|---|---|---|---|
| 1 | **Checks** | `cargo fmt --check`, `cargo clippy -D warnings`, unit tests, integration tests (Postgres service container), `cargo-deny` / `cargo-audit`, gitleaks [I: the plan names these for the site gate and supply chain], `cms contracts diff` | every PR | yes |
| 2 | **WIT cross-version** | compile fixture modules against every supported `cms:host` major; run them in the host | every PR touching `cms-host`, `cms-sdk`, WIT; nightly | yes |
| 3 | **Tiptap renderer goldens** | `cms-richtext` vs `@tiptap/html` | every PR touching `cms-richtext`; nightly | yes |
| 4 | **Query-plan gate** | `EXPLAIN` on generated queries vs seed data; fail on seq scans over large tables (§7) | every PR touching the object engine / codegen | yes |
| 5 | **e2e (Playwright)** | install wizard; publishing; AI change via recorded-LLM fixture; MCP with a PAT; WXR import | every PR | yes |
| 6 | **Rebuild-survival e2e** | §4 | **every core PR** (PLAN: required) | yes |
| 7 | **Performance** | perf suite vs §7 targets; regression = failure | PRs to main + nightly [I] | yes |
| 8 | **Restore drill** | back up → destroy → restore → assert ([`backups.md`](backups.md#3-schedule-retention-and-verification)). As built: `crates/cms/tests/ops_cli.rs` `restore_drill`, on every PR in the `rust` job; `.github/workflows/nightly.yml` adds the Postgres 17 → 18 upgrade (E09d-07) | every PR (+ nightly upgrade) | yes |
| 9 | **Images** | multi-arch builds (amd64 + arm64); signing (cosign + SBOM post-MVP) | main + tags | yes |
| 10 | **Docs** | Mermaid diagrams render (`npx @mermaid-js/mermaid-cli`); cross-links resolve (PLAN §19) [I: as a CI job] | PRs touching `docs/` | yes |

**Runner notes [I]:**

- Stages 6 and 7 need a real Docker daemon on a stable runner class. Stage 7 needs a dedicated runner, not shared CI VMs, or the numbers are noise.
- Cache `~/.cargo` and `target/`, but never cache anything that stage 6 asserts on.

## 2. Recorded-LLM fixtures

**Goal:** the AI change paths (e2e stage 5, rebuild-survival step 3) are deterministic, free and offline in CI.

Approach [I], within PLAN's "recorded-LLM fixture":

- **Record.** `cms-llm` has a record/replay transport. In record mode, it runs against a real provider and writes each request/response pair (including streamed chunks and tool-use turns) to `tests/fixtures/llm/<scenario>/NNN.json`.
- **Matching.** Each record is keyed by a normalised request hash. The hash covers the model, the system prompt version, the messages and the tool schemas, with volatile fields stripped (timestamps, ids, paths).
- **Replay.** CI runs with `CMS_LLM=replay`. A request with no matching record **fails the test** with a diff of what changed. There is never a fallthrough to a live provider, and CI has no provider keys.
- **Re-record.** Changes to prompts, tools or context-building invalidate the hashes. `cargo xtask llm-record <scenario>` re-records, and the diff of the fixtures is reviewed in the PR.
- **Scenarios** at minimum:
  - "add an Event type with RSVP" (the M0.5 demo)
  - a second, unrelated change that is left mid-flight (rebuild-survival step 4)
  - a change that fails its checks and must not deploy
  - a release that fails health and auto-rolls back
- **Not used for quality.** Fixtures test the *lifecycle* plumbing. Model quality is measured by the separate agent eval (10-task eval, ≥ 80% with a frontier model at M2), which runs live and is not on the PR path.

## 3. WIT cross-version CI

From ADR-012 and §8.3:

- Host interfaces are packaged as `cms:host@N.x`. The host supports the **current and previous major** (Zed-style `since_vN` directories).
- **Fixture modules:** one per WIT major the host supports. Each one exercises every interface (`objects` with `tx`, `email`, `jobs`, `http-egress`, `settings`, `log`) and every handler export.
- **Matrix [I]:**
  1. Build each fixture with its pinned `cms-sdk` / wit-bindgen version for that major.
  2. Load all of them into the **current** host and run the same assertions.
  3. Run the E9-03 capability fixtures: an undeclared import fails to instantiate, and an undeclared type write returns `forbidden`.
- **Pins:** Wasmtime (LTS line) and wit-bindgen are pinned per core release. A pin bump must keep this matrix green.
- **Contracts:** `cms contracts diff` fails the build when a contract minor version adds a non-optional field or removes anything without a major bump. Deprecations get at least two core minor releases.

## 4. Rebuild-survival e2e

**Required on every core PR** (PLAN §14). Full spec in [`persistence.md` §8](persistence.md#8-rebuild-survival-e2e-release-gate). Summary:

1. Install the site.
2. Create content and upload media.
3. Deploy an AI change (recorded LLM).
4. Start a second AI change and leave it mid-flight.
5. Save a visual-editor draft.
6. Run `build --no-cache` + `up -d --force-recreate`, then `down` + `up`, then `down -v` + `up`.
7. Assert content, byte-identical files, Git history, the release pointer, the draft, and that the in-flight change request is resumable.
8. Assert that an empty DB next to a populated repo **refuses** to initialise.

**As built (E09d-09):** `scripts/rebuild-survival.sh` (CI job `rebuild-survival (compose)`) and the Docker-free process layer `crates/cms/tests/rebuild_survival.rs` (in `cargo test --workspace`). The assertions are shell (`psql` row hashes, `sha256sum`, `git`, HTTP) rather than a separate Rust binary. How to run both: [`persistence.md` §8.1](persistence.md#81-how-to-run-it).

**Implementation notes [I]:**

- Run against a bind-mounted data root in the runner's workspace, using the real compose file in the lite + AI profiles.
- The assertions are a Rust test binary that snapshots the state before step 6 and diffs after each cycle:
  - counts and row hashes per table
  - sha256 per upload
  - `git rev-list --all`
  - the release pointer
  - the drafts branches
  - change-request states
- Visual-editor drafts exist only from M6. Until then, step 5 uses the draft API or is a pending assertion. The M0.5 definition of done names drafts, so this needs a decision.

## 5. Performance gate

- **Our CI:** the perf suite runs against the §7 targets ([`../performance.md`](../performance.md#8-benchmark-methodology)), and **a regression is a failure**.
  - As built (E15-02): `perf.yml` runs `scripts/perf/run.sh all` with `PERF_ENFORCE_TARGETS=1` on a runner labelled `[self-hosted, linux, x64, perf-reference]` (≥ 4 dedicated vCPU: `cms` and Postgres pinned to CPUs 0–1, oha to 2–3). It fails on a missed target, an error rate ≥ 0.1 %, or > 15 % worse p95 or req/s than the last successful `master` run's report (kept in the Actions cache), refuses to measure above a 1.0 load average, and uploads `perf-<sha>` (report and raw oha output, 90 days). A `report-selftest` job checks the comparison logic on GitHub's runners.
  - Regression threshold: E15-01's 15 %, not the 10 % first proposed here [I]; `PERF_REGRESSION_PCT` changes it.
  - Absolute targets are asserted on the reference box at milestone gates (M1 definition of done: §7 targets met).
- **Runner conditions** ([S6](../research/spikes/s6-perf.md)): a dedicated-core Linux runner; record the load average and reject runs on a busy host; count non-2xx responses separately, because oha reports 5xx as success.
- **Query-plan gate** (stage 4) is part of the same E15 epic.
- **Per-change-request perf budget** (the agent's checks gate, not this CI): > 15% p95 regression on the changed routes blocks approval unless the user overrides it.

## 6. Tiptap renderer golden tests

- **Why:** there is no Rust renderer for Tiptap JSON, so `cms-richtext` is written in-house (~1 week). It must match `@tiptap/html` 3.31.
- **Corpus [I]:**
  - every node and mark in our Tiptap configuration, including custom nodes
  - nested lists, tables, marks that overlap or are adjacent, empty nodes
  - HTML-escaping edge cases
  - unknown nodes
  - documents produced by the WordPress block → section transforms
- **Harness [I]:**
  1. A small Node script renders each `fixtures/richtext/*.json` with `@tiptap/html` to `*.html`. These are the goldens, committed and regenerated when Tiptap is bumped.
  2. A Rust test renders the same JSON and compares after HTML normalisation (attribute order, whitespace) with html5ever.
- **Bumps:** a Tiptap version bump regenerates the goldens, and the diff is reviewed. Any mismatch fails CI.
- **Fuzzing [I]:** fuzz `cms-richtext` with random valid documents and compare against `@tiptap/html` in a nightly job.

## 7. What CI does not do

- **Model quality.** The agent eval runs separately, on a schedule, with real providers.
- **Site-specific gates.** The checks gate for change requests runs in each install's sandbox.
- **Deployment.** Users pull signed images. `cms upgrade` runs the site tests against the new core in their own sandbox ([`releases.md`](releases.md#8-core-upgrades)).
