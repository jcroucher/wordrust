# Maintainer notes

Runs and decisions that only the maintainer can do, moved out of the README. Each one closes a gate in [`definition-of-done.md`](definition-of-done.md); the card statuses in [`backlog/`](backlog/README.md) say what is still open.

## The M0 spikes

Each spike is a separate Cargo workspace with a `run.sh`. Results and verdicts are in [`research/spikes/`](research/spikes/).

```sh
spikes/s1-wasmtime-host/run.sh test     # Wasmtime host: tx resource, epochs, capability gating
spikes/s1-wasmtime-host/run.sh bench    # invocation latency (p50/p99)
spikes/s2-schema/run.sh test            # TOML schema → DDL, migration classifier, codegen
spikes/s2-schema/run.sh ddl             # print the generated DDL for the fixtures
spikes/s3-agent/run.sh test             # cms-llm, agent loop, cms-sdk + RSVP module (recorded LLM, no spend)
spikes/s4-render/run.sh test            # minijinja sections + Rust Tiptap renderer vs goldens
spikes/s4-render/run.sh bench
spikes/s6-perf/run.sh                   # seed 10k articles, load-test the six perf scenarios (needs oha)
spikes/s5-mcp/run.sh test               # MCP server with PATs
spikes/s5-mcp/run.sh serve              # serve on 127.0.0.1:8787 and print client config snippets
```

The spikes connect to Postgres over the local socket (`/tmp`) as `$USER`, and each creates its own database (`wordrust_spike`, `wordrust_spike_s2`, …).

## Runs that close open gates

1. **Linux latency run for S1** (DoD 0.2):

   ```sh
   cd spikes/s1-wasmtime-host
   docker build -f Dockerfile.bench -t s1-bench .
   docker run --rm --cpus 2 --memory 4g s1-bench
   ```

2. **MCP client check for S5:** run `spikes/s5-mcp/run.sh serve`, add the server to Claude Code, Cursor and VS Code with the printed snippets, list and call both tools in each, then repeat with the reader token (only `content.search` should be listed). Steps: [`research/spikes/s5-mcp.md`](research/spikes/s5-mcp.md#open).

3. **Live agent evals** (S3, M2's DoD 2.1, M8's 8.2/8.3). They cost money: the scripts print an estimate and do nothing without `--i-approve-spend`.

   ```sh
   cd spikes/s3-agent
   docker build -f Dockerfile.sandbox -t wordrust/sandbox:dev .
   ./run-eval.sh 10 anthropic claude-opus-5-5 --i-approve-spend   # needs ANTHROPIC_API_KEY; about $10–30
   ./run-eval.sh 10 openai gpt-6.1-sol --i-approve-spend          # needs OPENAI_API_KEY; about $4–12
   ```

   The full product eval is `builder eval run` ([`ai-agent.md`](ai-agent.md)).

4. **Linux perf baseline for S6** (Mac numbers are informational only):

   ```sh
   cd spikes
   docker build -f s6-perf/Dockerfile.perf -t s6-perf .
   docker run --rm --cpus 2 --memory 4g s6-perf
   ```

5. **The Docker layer of the rebuild-survival e2e** (E09d-09). Needs Linux, Docker with Compose v2, `jq`, and root or passwordless sudo; builds all three images twice, so allow an hour or more. It uses a throwaway data root and compose project, never `./data`:

   ```sh
   scripts/rebuild-survival.sh        # RS_KEEP=1 keeps the stack and data root for debugging
   ```

   Then check that the `rebuild-survival (compose)` CI job passes and make it a required check. Details: [`ops/persistence.md` §8.1](ops/persistence.md#81-how-to-run-it).

6. **claude.ai against a public HTTPS domain** (M4's DoD 4.1), **Stripe test mode with real keys** (M9's 9.1) and **the reference box** (M1's 1.7, M9's 9.5, the perf CI job).

## Decisions still open

- **The project name.** "wordrust" is a working name; run a trademark search before a wide announcement.
