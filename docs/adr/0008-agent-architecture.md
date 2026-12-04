# ADR-008: Agent architecture

- **Status:** Accepted, 2026-10-13
- **Related:** [PLAN §10](../PLAN.md), [PLAN §11](../PLAN.md), [ADR-001](0001-rust-core-wasm-modules.md), [ADR-009](0009-releases.md)

## Context

The embedded AI engineer writes real code against a live site. The untrusted inputs it sees include repo files, imported plugins, fetched pages, logs and MCP inputs. Rust builds run arbitrary code at compile time through `build.rs` and proc-macros. Generic coding agents (OpenCode, Codex CLI, Goose, OpenHands) are built around a shell [I]. No official Anthropic Rust SDK exists, and rig and genai are still 0.x [V]. Post-cutoff APIs cut Rust success from 56.1% to 32.5%, and RAG adds 13.5 points [S].

## Decision

- **Our own Rust agent loop** in the `builder` service, using `cms-llm`: Anthropic Messages plus OpenAI-compatible endpoints (OpenAI, Ollama, vLLM, LM Studio), with streaming and tool use.
- **Constrained tools. No generic shell.**
  - **Read:** repo, registry, schema, redacted logs, synthetic or masked content.
  - **Write:** `repo.edit` allow-listed to `modules/**`, `themes/**`, `schemas/**`, `site.toml` and `docs/**`, plus `schema.propose` and `deps.add`.
  - **Execute:** sandbox jobs only.
  - **Diagnose and control:** `jobs.inspect`, `email.deliveries`, `health.report`, `user.ask`, `plan.submit`, `cr.submit`.
- **The builder never executes repo code.** `build.rs`, proc-macros, tests and tooling all run as jobs in the `sandbox`: no secrets, no prod DB, egress denied, crates from the allow-listed mirror only.
- **Change-request lifecycle:** plan → [approve plan] → worktree + preview DB → implement loop (≤ 8 iterations) → checks gate → preview + diff + reports → [approve + step-up] → merge → release → 10-minute monitor → auto-rollback.
- **Context:** registry and manifest, `AGENTS.md`, ADRs, **pinned `cms-sdk` docs and WIT**, a tree-sitter symbol index and ripgrep. No RAG or vector DB in the MVP (C10).
- **Prompt-injection posture:** a quarantined, tool-less reader with schema-constrained output; capability-limited tools; an egress allow-list; no secrets; worktree confinement; human approval with the capability and permission diffs shown prominently.
- **Autonomy:** follows the [PLAN §10.7](../PLAN.md) table. The agent never edits core, runs a shell, reads secrets, disables checks, force-pushes or accepts `.cwasm`.

## Options considered

| Option | Verdict |
|---|---|
| **Own Rust loop with constrained tools** | **Chosen**. Codex CLI's Rust crates are a reference [I] |
| Embed a generic coding agent (OpenCode, Goose, OpenHands) | Rejected: they assume a shell and broad file access, which can't be squared with the autonomy policy [I] |
| Claude Agent SDK | Not bundled: the TS version is under Anthropic terms (not OSI); it ties the product to one provider [I] |

## Consequences

**Positive**

- Every action the agent can take is enumerable, auditable and capability-checked.
- Bring your own model. Local models can serve the chat and quarantine roles.
- A compromised builder can't self-approve (ADR-009).

**Negative**

- We maintain the agent loop and `cms-llm` (~500 lines per provider) [I].
- A constrained toolset can block legitimate tasks.
- Local models may be too weak (R14).

**Mitigations**

- A 10-task agent eval with a published score per configured model, and a UI warning when the score is low.
- A cost meter and a budget cap per change request.
- Diagnose tools for jobs, email and health.

## Verification / revisit triggers

- S3: the agent builds the Event module (shared gate with ADR-001).
- M2: agent eval ≥ 80% with a frontier model; a test asserts that no PII-flagged field reaches the LLM.
- Revisit C10 (RAG) if context retrieval becomes the main cause of eval failures [I].

## References

- [PLAN §10](../PLAN.md)
- [research/wasm-runtime.md](../research/wasm-runtime.md) §6: LLM reliability and RustEvo²
- [research/rust-ecosystem.md](../research/rust-ecosystem.md): LLM clients
- [research/competitors.md](../research/competitors.md): coding agents
- RustEvo²: https://arxiv.org/abs/2503.16922
