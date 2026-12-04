# Risks and open decisions

Expands [PLAN §17](PLAN.md#17-risks-and-open-decisions-ranked). Severity, uncertainty, mitigations and linked spikes come from PLAN. Ranking rationale, leading indicators and decision points are mostly [I]. Spike specs: [roadmap.md › Spike specs](roadmap.md#spike-specs). Exit checks: [definition-of-done.md](definition-of-done.md).

**Owner.** The solo developer owns every risk (PLAN §0). "Owner/decision point" below names *when* and *on what evidence* the owner must act.

**Ranking method [I].** PLAN orders the risks R1–R15 by rank. Two adjustments to that order:

- Severity is weighted above uncertainty.
- Risks that can end the project, or that the M0 gates address, rank higher. A gate turns uncertainty into a go/no-go early, while the cost of being wrong is still small.

R15 is Critical but sits last because its controls are well understood (Low uncertainty). It still has a hard release gate.

## Summary

| # | Risk | Severity | Uncertainty | Linked spike / gate | Decision point |
|---|---|---|---|---|---|
| R1 | Scope vs solo capacity | Critical | Med | — (all milestones) | end of every milestone |
| R2 | Agent unreliable writing Rust guests | High | High | **S3 gate** | end of M0 |
| R3 | Agent output quality / long-term drift | High | High | S3; M2 eval | M2 DoD |
| R4 | Sandbox escape / unsafe generated code | High | Med | S1, S3 (sandbox) | M0.5 and M2 |
| R5 | Wasmtime / wit-bindgen churn | Med | Med | S1 (LTS pin) | each core release |
| R6 | OAuth AS security | High | Med | S5; M4 review | M4 (E13-08) |
| R7 | Perf targets missed on dynamic pages | Med | Med | **S1 gate**, S6 | M0, then M1 DoD |
| R8 | Ecosystem gaps | Med | Low | S3 (`cms-llm`), S4 (Tiptap) | M0 |
| R9 | EmDash / WordPress-AI overlap | High | Med | S0 | M0, M0.5 demo |
| R10 | Approval fatigue | High | High | — (M0.5 UX, M2) | M2 |
| R11 | Licensing disputes on conversions | Med | Med | — | M8 |
| R12 | Migration fidelity expectations | Med | Low | — | M5 |
| R13 | Commerce correctness / tax | High (M9) | Med | — | M9 |
| R14 | Local models too weak | Med | High | S3; M2 eval | M2 |
| R15 | Data loss on Docker rebuild/recreate/upgrade | Critical | Low (with controls) | — (rebuild-survival e2e) | every core PR from M0.5 |

---

## Risk details

### R1 Scope vs solo capacity
- **Description.** A 42–58 wk MVP (plus 25% buffer) for one developer with agents. Long runs without a demo invite drift and burnout. The backlog card sums already exceed the roadmap figures (see [backlog README › Effort reconciliation](backlog/README.md#effort-reconciliation)).
- **Severity / uncertainty.** Critical / Med. Ranked first because it can end the project regardless of technical success. Uncertainty is Med: the estimates are ranges, but the work isn't novel.
- **Leading indicators [I].**
  - A milestone passes the top of its range.
  - The ratio of completed cards to effort spent drops below 0.8 for 2 consecutive weeks.
  - Cards are routinely re-split.
  - More than 2 P1 cards are carried into the next milestone.
- **Mitigations.** Skeleton first. The deferral list (PLAN §15). Demo-driven milestones. [I] Cut P1/P2 cards before extending ranges. Keep the M0.5 demo as the first public proof.
- **Owner / decision point.** At each milestone exit, compare actual vs range. If more than 25% over, cut scope using the deferral list (roadmap re-planning triggers).
- **Linked spike.** None directly. S3 indirectly, since it decides how much the agent accelerates the work.

### R2 Agent unreliable writing Rust guests against post-cutoff WIT/SDK
- **Description.** Models lack training data for WIT, wit-bindgen 0.62 and our SDK. Rust's borrow checker can trap agents in fix loops (RustEvo²: 56% → 32.5% on post-cutoff APIs [S]).
- **Severity / uncertainty.** High / High. It hits the core differentiator, and only measurement can resolve it. Gated at M0.
- **Leading indicators.**
  - S3 pass rate < 70%, or iterations clustering near 8.
  - The failure taxonomy is dominated by SDK/WIT misuse rather than logic errors [I].
  - Warm builds > 10 s.
- **Mitigations.**
  - S3 gate.
  - `cms-sdk` hides wit-bindgen.
  - Synchronous guest API.
  - SDK docs in context.
  - Schema-only features avoid code (C16).
  - Native unit tests via the in-memory `Ctx`.
  - TS-guest fallback on the same WIT.
- **Owner / decision point.** End of M0 (E00-10, E00-15). Below the gate, switch the default guest language to TypeScript (ComponentizeJS) and amend ADR-001.
- **Linked spike.** **S3** (gate).

### R3 Agent output quality / long-term drift
- **Description.** Even when tests pass, agent code can be poor, inconsistent or slowly diverge from its docs and contracts over many change requests.
- **Severity / uncertainty.** High / High. It compounds over time and can't be fully measured at M0.
- **Leading indicators [I].**
  - Drift-check warnings rising per release.
  - Eval score falling across model or SDK versions.
  - Rising "request changes" rate per change request.
  - Clippy allow-attributes appearing.
- **Mitigations.**
  - Constrained tools (no shell).
  - Schema-driven UI.
  - Contract tests.
  - The 10-task eval suite (E12-15).
  - Drift checks (E12-16).
  - Clippy `-D warnings` in the gate.
- **Owner / decision point.** M2 DoD (eval ≥ 80% frontier). Re-run the eval on every SDK minor and model change [I].
- **Linked spike.** S3 (first signal). M2 eval.

### R4 Sandbox escape / unsafe generated code
- **Description.** Unvalidated code (including `build.rs` and proc-macros) runs at build time. Validated modules run in-process. Either could exfiltrate data or escape.
- **Severity / uncertainty.** High / Med. The controls are known; the configuration risk is in getting them right.
- **Leading indicators [I].**
  - Any hostile-fixture test in E11-03 passes when it should fail.
  - A secret appears in the sandbox environment.
  - `.cwasm` arrives from outside the deployer.
  - A Wasmtime security advisory affects the pinned line.
- **Mitigations.**
  - Sandbox-only execution of unvalidated code (no secrets, no prod DB, egress denied).
  - Wasmtime with structural capability linking.
  - No `.cwasm` ingestion; HMAC'd cache.
  - Approval tokens minted only by a step-up human session.
  - Semgrep/cargo-deny in the gate.
- **Owner / decision point.** M0.5 (E11-03 hostile fixtures, E09-11). M2 (egress proxy, crate mirror). Review every Wasmtime advisory within 48 h [I].
- **Linked spike.** S1 (host isolation), S3 (sandbox setup).

### R5 Wasmtime / wit-bindgen churn (monthly)
- **Description.** Wasmtime ships a major release every month and wit-bindgen ships a minor about monthly. APIs break.
- **Severity / uncertainty.** Med / Med. It's a cost, not existential, because of the LTS lines.
- **Leading indicators [I].**
  - Upgrade PRs take more than 1 d.
  - The pinned LTS is within 3 months of end of support.
  - Cross-version CI failures.
- **Mitigations.**
  - Pin an LTS line (24-month support [V]).
  - Versioned WIT (ADR-012).
  - Cross-version CI (E09-13).
  - The SDK wrapper isolates wit-bindgen.
- **Owner / decision point.** The 48.x LTS line is pinned (PLAN §21); S1 confirms it. Plan the move to 60.x LTS for about 2027-08. Upgrades happen only between milestones (roadmap).
- **Linked spike.** **S1**.

### R6 OAuth AS security (young `oauth-as` crate)
- **Description.** `oauth-as` is 2 months old with 3 contributors [V]. An auth bug exposes the whole site to MCP clients.
- **Severity / uncertainty.** High / Med. PATs remove it from the MVP critical path.
- **Leading indicators [I].**
  - High findings in E13-08.
  - No upstream releases or responses to issues.
  - Spec deltas (S5) the crate doesn't support.
- **Mitigations.** PATs for MVP. A trait boundary (E13-07). Security review. Hydra fallback.
- **Owner / decision point.** M4, E13-08 go/no-go: `oauth-as` vs Hydra.
- **Linked spike.** S5 (spec deltas).

### R7 Perf targets not met on dynamic pages
- **Description.** The Rust advantage only shows on uncached and dynamic paths, so missing the §7 targets weakens differentiator 2.
- **Severity / uncertainty.** Med / Med.
- **Leading indicators.**
  - S1 invocation p99 > 100 µs.
  - S6 baseline far from target [I: > 2× on the uncached article].
  - Module filter p99 under page load, and sensitivity to a busy host (wall-clock epoch deadlines trap legitimate calls).
- **Status (2026-10-13, [S6](research/spikes/s6-perf.md)).** On an overloaded Mac the cached, REST and memory targets passed and logged-in throughput passed; the uncached article and module p99 under load missed. The targets still look plausible. The Linux reference run is pending.
  - CI perf job regressions.
  - Query-plan gate failures.
- **Mitigations.**
  - S6 baseline early.
  - Caching tiers.
  - Query batching.
  - The perf gate in CI and in change-request checks.
  - Payloads as handles or compact binary.
- **Owner / decision point.** M0 (S1 gate, S6 targets). M1 DoD (targets met on the reference box).
- **Linked spike.** **S1**, **S6**.

### R8 Ecosystem gaps (Tiptap renderer, LLM client, jobs)
- **Description.** No Rust Tiptap renderer, no official Anthropic Rust SDK, an immature job library.
- **Severity / uncertainty.** Med / Low. Already budgeted (+3–6 wk) and scoped.
- **Leading indicators [I].**
  - The Tiptap golden match is < 100% after S4.
  - A provider API change breaks `cms-llm` more than once per milestone.
- **Mitigations.** Budgeted. Golden tests vs `@tiptap/html`. Thin owned crates. The job queue sits behind a trait (apalis can be evaluated later).
- **Owner / decision point.** M0 (S3, S4 verdicts).
- **Linked spike.** S3 (`cms-llm`), S4 (Tiptap).
- **Status (2026-10-13).** The Tiptap part is resolved: the S4 prototype matched 100% of 334 goldens ([S4](research/spikes/s4-render.md)). The LLM client and job queue parts remain.

### R9 EmDash / WordPress-AI overlap
- **Description.** EmDash (MIT, MCP, WP import) and WordPress 7.x AI features erode differentiation.
- **Severity / uncertainty.** High / Med.
- **Leading indicators [I].**
  - EmDash ships a governed change lifecycle or a Rust/WASM path.
  - The WordPress MCP adapter gains code-generation flows.
- **Mitigations.** Differentiate on performance, the governed lifecycle, business objects and migration depth (PLAN §0). The M0.5 demo shows the lifecycle first.
- **Owner / decision point.** S0 verdict at M0. Re-check competitor releases at each milestone exit [I].
- **Linked spike.** **S0**.

### R10 Approval fatigue
- **Description.** Users rubber-stamp change requests, which turns human approval into a non-control.
- **Severity / uncertainty.** High / High. It undermines the safety model, and it's a behavioural risk that tests can't settle.
- **Leading indicators [I].**
  - Median time on the change-request card before approval < 10 s.
  - Approvals of change requests with capability diffs at the same speed as those without.
  - Overrides of the perf budget.
- **Mitigations.**
  - Plain-language summaries.
  - Highlighted capability diffs.
  - Risk tiers.
  - Auto-rollback.
  - No destructive migrations.
- **Owner / decision point.** M0.5 change-request card UX (E07-06). M2 review of approval telemetry [I].
- **Linked spike.** None.

### R11 Licensing disputes on conversions
- **Description.** Converting GPL or proprietary plugins and themes risks licence or trademark claims.
- **Severity / uncertainty.** Med / Med.
- **Leading indicators [I].**
  - Users request conversion of proprietary plugins.
  - Takedown requests.
  - Attestations skipped.
- **Mitigations.**
  - Licensing gate.
  - GPL-tagged outputs kept in the user's repo (ADR-007).
  - Spec-only clean-room mode.
  - Trademark stripping.
- **Owner / decision point.** M8 (E16c-04). Licence open decision 1 before the public release.
- **Linked spike.** None.

### R12 Migration fidelity expectations
- **Description.** Users expect pixel-perfect, plugin-complete migration.
- **Severity / uncertainty.** Med / Low.
- **Leading indicators [I].**
  - The parity report shows more than 5% of URLs with meta/title mismatches on real sites.
  - Users report missing plugin data.
- **Mitigations.** Tiered promises (T0–T3). Parity reports. Strangler cutover.
- **Owner / decision point.** M5 DoD.
- **Linked spike.** None.

### R13 Commerce correctness / tax
- **Description.** Wrong totals, tax or webhook handling cause real financial harm.
- **Severity / uncertainty.** High (M9) / Med.
- **Leading indicators [I].**
  - Any golden-total mismatch.
  - Non-idempotent webhook replays.
  - Rounding differences vs the Woo oracle.
- **Mitigations.**
  - A first-party module (never AI-generated per install, C3).
  - Hosted payments.
  - Integer minor units.
  - Golden tests vs a WooCommerce oracle.
- **Owner / decision point.** M9 DoD.
- **Linked spike.** None. The M8 oracle harness is the precursor.

### R14 Local models too weak
- **Description.** Self-hosted or local models can't do the engineering tasks reliably.
- **Severity / uncertainty.** Med / High.
- **Leading indicators.** The local model's eval score is published at M2 and is far below the frontier [I: < 40%].
- **Mitigations.** Published eval scores and UI warnings. Local models used for chat and quarantine roles.
- **Owner / decision point.** M2 DoD. Non-goal (MVP): local models matching frontier models.
- **Linked spike.** S3 (frontier only). M2 eval.

### R15 Data loss on Docker rebuild, recreate or upgrade
- **Description.** A rebuild or `down -v` destroys uploads, AI changes or in-flight work, or a fresh DB initialises over an existing repo.
- **Severity / uncertainty.** Critical / Low (with controls).
- **Leading indicators [I].**
  - Any rebuild-survival e2e failure.
  - A write attempt outside the data root (logged by read-only containers).
  - Integrity-job orphans.
- **Mitigations.**
  - Stateless read-only images.
  - A single bind-mounted data root.
  - Install-ID interlock.
  - Pre-flight backups.
  - The rebuild-survival e2e as a release gate.
- **Owner / decision point.** Every core PR from M0.5 (E09d-09 is required).
- **Linked spike.** None. Enforced by e2e.

---

## Open decisions

PLAN lists 6 open decisions. Decisions 1, 3, 4, 5 and 6 were resolved on 2026-10-13 ([PLAN §21](PLAN.md#21-decisions-resolved-2026-10-13)). Decision 6 (skeleton scope) is tracked in the backlog.

| # | Decision | Options | Recommendation | Decide by |
|---|---|---|---|---|
| 1 | Core licence | — | **Resolved: Apache-2.0** (ADR-007). WordPress-derived conversions stay GPL-2.0-or-later. | Done 2026-10-13 |
| 2 | Project name | "wordrust" (working name) vs alternatives | [I] Run a trademark search before choosing. Avoid "WordPress"/"WP" marks. | Before the public repo / M0.5 demo [I] |
| 3 | Payload codec | — | **Resolved: CBOR via `minicbor-serde`** (S1; postcard fails schema evolution). See the [S1 verdict](research/spikes/s1-wasmtime-host.md). | Done 2026-10-13 |
| 4 | Admin framework | — | **Resolved: Vue 3** + Vite, Tiptap Vue bindings. | Done 2026-10-13 |
| 5 | Wasmtime LTS line | — | **Resolved: 48.x LTS** (2026-08-20, support to about 2028-08 [V]). S1 confirms it passes the gates. | Done 2026-10-13; confirmed end of M0 |

### Other pending choices already scheduled in PLAN

| Choice | Options | Decide by |
|---|---|---|
| Default guest language | Rust (ADR-001) vs TypeScript fallback | M0, S3 gate |
| OAuth AS implementation | `oauth-as` vs Ory Hydra sidecar | M4, E13-08 security review |
| Job library | own `SKIP LOCKED` queue vs apalis 1.0 (behind a trait) | post-MVP evaluation |
| Search | Postgres FTS vs tantivy | M10 |
