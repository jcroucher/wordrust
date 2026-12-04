# Roadmap

Expands [PLAN §15](PLAN.md#15-phased-roadmap-solo--ai-agents-30-productive-hoursweek-ranges-not-dates). Task cards are in [backlog/](backlog/README.md), exit criteria in [definition-of-done.md](definition-of-done.md), risks in [risks.md](risks.md).

**Tags.** As in PLAN: **[V]** verified, **[S]** secondary, **[I]** inference or detail added in this doc that PLAN does not state. Untagged statements restate PLAN.

## Planning assumptions

- Solo developer working with AI coding agents, **~30 productive hours/week**. Estimates are ranges, not dates (PLAN §15).
- 1 week = 5 working days of ~6 productive hours [I]. Task cards (≤ 2 d each) use the same day.
- Ranges cover implementation, tests and docs. The MVP total gets a **25% buffer** (PLAN §15). Milestone ranges below do not include it.
- Milestones are **demo-driven**. A milestone is done only when its scripted exit checks in [definition-of-done.md](definition-of-done.md) pass.
- No milestone M3 exists in PLAN. The numbering is kept as is.

## Sequence and critical path

**Critical path (PLAN §15):** M0 gates → M0.5 skeleton → M1 widen → M2 harden → M5 import → MVP. **M4 (MCP OAuth) runs in parallel with M5.**

```mermaid
flowchart LR
  M0["M0 Spikes<br/>4-6 wk<br/>S1 + S3 gates"]
  M05["M0.5 Walking skeleton<br/>24-26 wk (thinned)"]
  M1["M1 Widen CMS<br/>12-16 wk"]
  M2["M2 Harden lifecycle<br/>7-10 wk"]
  M5["M5 WP import basic<br/>5-7 wk"]
  M4["M4 MCP OAuth<br/>4-6 wk, parallel"]
  MVP(["MVP<br/>brief items 1-8"])
  M6["M6 Visual + chat theme editing<br/>6-10 wk"]
  M7["M7 Theme import + design-from-URL<br/>6-8 wk"]
  M8["M8 Plugin conversion<br/>10-14 wk"]
  M9["M9 Commerce<br/>12-20 wk"]
  M10["M10 Parity and scale<br/>ongoing"]
  FIN(["Final demo<br/>WP site converted, AI off"])

  M0 -->|"gates pass or TS-guest switch"| M05
  M05 --> M1 --> M2 --> M5 --> MVP
  M05 -->|"PAT MCP server"| M4
  M1 -->|"roles, permissions"| M4
  M4 --> MVP
  MVP --> M6 --> M7
  MVP --> M8
  M7 --> FIN
  M8 --> M9 --> FIN
  MVP -.-> M10

  classDef crit fill:#fde2e2,stroke:#c0392b,stroke-width:2px;
  class M0,M05,M1,M2,M5,MVP crit;
```

Red nodes are the PLAN critical path. Post-MVP edges (M6 → M7, MVP → M8 → M9) are [I]. PLAN lists M6–M9 in order but does not state their dependencies.

| Range | Calculation |
|---|---|
| First differentiated demo (end of M0.5) | 4–6 + 24–26 = **28–32 wk** after thinning (PLAN §21) |
| Critical path, M4 fully parallel | 4–6 + 10–13 + 12–16 + 7–10 + 5–7 = **38–52 wk** |
| PLAN MVP figure (revised) | **~58–79 wk** + 25% buffer. The task-card floor is 58–64 wk; the §16 epic ranges reach 79 wk. |

---

## M0 Spikes (E00)

- **Goal.** Retire the two existential risks before building: does the Wasmtime host meet the performance budget (S1), and can an agent reliably write Rust guest modules against our SDK (S3)? Also settle the open technical choices: payload codec (S1), schema engine (S2), rendering (S4), MCP (S5) and the perf baseline (S6).
- **Scope in.** S0–S6 as specified below. Throwaway prototype code in `spikes/` [I]. Written verdicts. Recorded gate numbers.
- **Scope out.** Production-quality code, admin UI, auth, compose packaging, any WordPress work.
- **Dependencies.** None. Needs API access to a frontier model for S3, and Claude Code, Cursor and VS Code for S5.
- **Critical path.** S1 and S3 are **gates** for M0.5. S0, S2, S4, S5 and S6 can run in any order while waiting on S3 eval runs [I]. S3 depends on S2 (the codegen it uses) and on S1's WIT draft.
- **Effort.** 4–6 wk. Assumes no Wasmtime surprises. The S3 eval (10 runs) costs model budget, not calendar time.
- **Exit criteria.** [DoD M0](definition-of-done.md#m0-spikes).

### Spike specs

Each spike ends with a verdict in `docs/research/spikes/S<n>-<name>.md` [I]. The verdict covers the question, method, raw numbers, a pass/fail against each gate, and a decision.

#### S0 EmDash design study (non-gating)

| | |
|---|---|
| **Question** | What should we borrow from EmDash 1.2 (capability vocabulary, import formats, plugin manifest, MCP tool shape, UX), and where must we deliberately differ? |
| **Method** | Read the `emdash@1.2.0` source and docs. Install it locally and run its WXR import on the M5 fixture site [I]. Catalogue its capability names, plugin manifest fields, MCP tools and admin flows. |
| **Measurements** | Capability names mapped to our `module.toml` capabilities. Import coverage on the fixture (what it drops). MCP tool list. |
| **Gate** | None. Exit = a written comparison plus a list of adopted names or formats, each tagged for an ADR. |
| **Fallback** | n/a |

#### S1 Wasmtime host (GATE)

| | |
|---|---|
| **Question** | Can in-process Wasmtime components on the hot path meet the per-invocation budget, with host-side transactions and async host functions, on the pinned LTS line? |
| **Method** | Draft `cms:host@1` WIT (PLAN §8.2). Build a host with the pooling allocator, `InstancePre`, CoW, epoch interruption and `func_wrap_async`. Expose a `tx` resource backed by an sqlx Postgres transaction. Write fixture guest modules for a no-op, a 50 KB echo, and a tx read/write. Benchmark CBOR against postcard on `site-types` structs. Measure Cranelift compile of a ~1 MB component and RSS per live instance. Run on the §7 reference box (2 vCPU / 4 GB). |
| **Measurements** | Instantiate + call p50/p99. 50 KB payload round-trip time. RSS per live instance. Compile time for 1 MB. Codec encode/decode time and size. Epoch-deadline overshoot [I]. |
| **Gate** | Instantiate + call with `InstancePre` + pooling **p99 ≤ 100 µs**. 50 KB payload **≤ 1 ms**. RSS per live instance **≤ 2 MB** [I in PLAN]. Cranelift compile of a 1 MB component **≤ 2 s**. |
| **Decides** | Open decision 3 (CBOR vs postcard). Open decision 5 (which Wasmtime LTS line to pin). |
| **Fallback** | [I] PLAN gives no S1 fallback. Options in order: (1) tune (pre-instantiate, reuse a `Store` per request instead of per invocation, keep payloads as handles); (2) keep hot-path filters in first-party native code and use WASM only off the hot path; (3) re-open ADR-001. Any of these is recorded as an ADR amendment. |

#### S2 Schema engine

| | |
|---|---|
| **Question** | Can a TOML type schema (PLAN §6.1) generate correct Postgres DDL, classify changes as additive, backfill or destructive, and generate a `site-types` crate the agent can use? |
| **Method** | A JSON Schema for type TOML. A DDL generator for per-type tables (§6.2). Diff schema v1 → v2 into a migration plus a class. A `cms codegen` prototype that emits Rust structs and field enums. Run on a fixture matrix of changes [I]: add field, add index, rename (add + backfill + alias), change type, drop, add FK. |
| **Measurements** | Classifier output against expected class for each fixture. DDL applied in a transaction (and `CREATE INDEX CONCURRENTLY` outside it). Codegen compiles to `wasm32-wasip2`. |
| **Gate** | [I] 100% of fixture changes classified correctly. Destructive changes rejected. Generated crate compiles natively and for `wasm32-wasip2`. |
| **Fallback** | [I] Narrow the supported field types for MVP and push the long tail to `ext jsonb`. |

#### S3 Agent writes a guest module (GATE)

| | |
|---|---|
| **Question** | Using `cms-sdk`, can a frontier model reliably write a Rust behaviour module against post-cutoff WIT/SDK APIs? |
| **Method** | A minimal `cms-llm` (Anthropic Messages + OpenAI-compatible, streaming + tool use). A minimal agent loop with constrained tools (PLAN §10.4 subset: `repo.read`, `repo.edit`, `repo.search`, `build.run`, `checks.run`). A prototype `cms-sdk` (macros + native test `Ctx`) with pinned docs in context. Task: the Event behaviour module, i.e. RSVP with a capacity check in a transaction plus an email event, with hidden acceptance tests [I]. 10 independent runs. Builds run in a sandbox container. |
| **Measurements** | Pass rate over 10 runs. Build-fix iterations per run. Warm incremental build time. Tokens and cost per run [I]. Failure taxonomy [I]: WIT misuse, borrow-checker errors, logic errors. |
| **Gate** | Tests pass in **≥ 70% of 10 runs within 8 build-fix iterations**. Warm incremental build **≤ 10 s** in the sandbox. |
| **Fallback** | Switch the default guest language to **TypeScript (ComponentizeJS)** on the same WIT. Host and WIT stay unchanged (ADR-001, C13). |

#### S4 Rendering

| | |
|---|---|
| **Question** | Do minijinja sections + JSON templates + a Rust Tiptap renderer cover the composition model (ADR-005) with acceptable render cost and exact HTML parity? |
| **Method** | A minijinja env with fuel, a recursion limit, strict undefined and auto-escape. A section front-matter schema with cacheability. A JSON template list of sections. A `cms-richtext` prototype for core Tiptap nodes, golden-tested against `@tiptap/html` on a fixture corpus [I: ~30 docs]. |
| **Measurements** | Golden match rate. Render time for a 5-section page [I]. Fuel behaviour on a runaway template. |
| **Gate** | [I] 100% golden match on core nodes. A runaway template stops on fuel without crashing the host. |
| **Fallback** | [I] Reduce the supported node set for MVP. Unsupported nodes render as sanitised `legacy-html`. |

#### S5 MCP with PATs

| | |
|---|---|
| **Question** | Does an rmcp `StreamableHttpService` on axum, with PAT bearer auth, work in Claude Code, Cursor and VS Code? What did MCP 2026-07-28 change vs 2025-11-25 (CIMD, DCR, statelessness)? |
| **Method** | Mount rmcp on axum. Expose 2 tools (`content.list`, `content.publish` stubs) and 1 resource. Validate the PAT on the resource-server side. Connect each client. Read the spec diff (ADR-010). |
| **Measurements** | Per-client connect, list and call success. Headers each client sends. Spec delta notes. |
| **Gate** | [I] All three clients list and call tools with a PAT. The delta note is written and feeds M4. |
| **Fallback** | [I] For a client without bearer-header support, document a config workaround or mark it unsupported for MVP. |

#### S6 Perf harness and baseline

| | |
|---|---|
| **Question** | Can we measure the §7 targets reproducibly, and where does the prototype stand? |
| **Method** | A seed generator (10k articles + 1k events). k6/oha profiles for the 6 §7 scenarios. Run on the reference box. Record environment details. |
| **Measurements** | req/s, p95 and p99 per scenario. Core RSS. Run-to-run variance. |
| **Gate** | [I] Run-to-run variance ≤ 5% on p95. Targets confirmed or adjusted, with the rationale recorded. They are enforced in CI from M1 (PLAN §7). |
| **Fallback** | Adjust targets, with the rationale recorded in `performance.md`. |

---

## Content slice (owner request, 2026-10-13)

The owner asked for a usable outcome first: **a user can import a WordPress site and edit its pages.** The [content slice](slices/content-slice.md) builds that before the rest of M0.5. It pulls forward:

- M0.5 groups A, B and D: foundation, object engine and auth, rendering and admin
- E04 (article and page types, the Tiptap editor) and E05 (basic uploads)
- the core of E14 (WXR import, media, redirects, report)

M0.5 groups C, E and F (module host, releases, builder/sandbox) follow unchanged, so the M0.5 DoD and the AI differentiator still come next. The open M0 gates (S1/S6 Linux runs, the S3 live eval) don't block the slice, because nothing in it uses the WASM host or the agent.

## M0.5 Walking skeleton (E01, plus [SK] tasks across E02–E13)

- **Goal.** Prove the differentiator end to end in a thin slice: demo items 3–6, plus a thin item 7 (PLAN §15). One chat request yields an Event type with admin CRUD, a public page, an RSVP behaviour module, tests, approval, and a release swap with no restart.
- **Scope in.** The `cms` binary + Postgres. Article type. One theme. Schema-driven Vue admin. Password auth + re-auth step-up. Site repo, builder, sandbox jobs. Agent builds Event (schema + template + behaviour module) → diff/approve → release swap. A failing release auto-rolls back. MCP PAT create/publish. Compose. Persistence layout, install-ID interlock, rebuild-survival e2e (E09d skeleton scope).
- **Scope out.** Install wizard (`cms init` CLI instead, per C8), reset and registration, revisions, media, menus, second theme, caching tiers, crate mirror, egress proxy (sandbox egress denied outright instead [I]), cost meter, quarantined reader, OAuth.
- **Dependencies.** M0 gates passed (or the TS-guest switch recorded).
- **Critical path.** E01 → E03 schema/DDL → E09 host → E10 release swap → E11 sandbox jobs → E12 agent loop → the scripted demo. E07 admin and E13 MCP run alongside once E03 has landed [I].
- **Effort.** ~24–26 wk by the card sum after thinning (25–27 wk as first specified; top-down 10–13 wk was too low). Seven cards moved to M1/M2 (PLAN §21). An internal checkpoint (schema- and template-only AI change) is reachable about 3 wk earlier by ordering the WASM module-host cards last. Assumes the S1–S4 prototypes are reusable as starting points, and an email stub (log transport [I]) is enough for the RSVP confirmation.
- **Exit criteria.** [DoD M0.5](definition-of-done.md#m05-walking-skeleton). Ordered tasks: [backlog README, skeleton subset](backlog/README.md#m05-walking-skeleton-subset-in-order).

## M1 Widen CMS (brief items 1–2)

- **Goal.** A WordPress-familiar CMS a site owner could actually run: install, publish, media, themes, menus, SEO, email, backups, performance targets.
- **Scope in.** Install wizard. Email subsystem. Reset. Optional registration + verification. Roles. Page type. Revisions, scheduling, trash, preview. Taxonomies. Media + variants. Menus. Routes, redirects, sitemap, RSS, SEO. Domain change flow. Settings. Default + second theme. REST. FTS. Caching tiers (§7). Backups + export/import. Updates UI (notify only).
- **Moved in from the skeleton** (PLAN §21). E03-06 TS codegen, E04-03 Tiptap editor widget, E07-04 admin command actions, E10-06 manual rollback (about 4.5 d).
- **Scope out.** Hardened lifecycle items (M2), WordPress import (M5), OAuth (M4), visual editor (M6).
- **Dependencies.** M0.5.
- **Critical path.** E03 revisions/FTS → E04 content features → E06 themes → E15 caching tiers → the perf gate. Email (E09b) blocks reset and registration (E02).
- **Effort.** 12–16 wk. Assumes generated admin CRUD covers most new screens (C16).
- **Exit criteria.** [DoD M1](definition-of-done.md#m1-widen-cms).

## M2 Harden lifecycle

- **Goal.** Make the AI lifecycle safe and trustworthy enough for daily use: all five primitives, supply-chain controls, a full checks gate, crash-safe migrations, privacy-safe previews, and an eval suite.
- **Scope in.** All 5 primitives + registry docs. Egress proxy. Crate mirror + cooldown. Checks gate including the perf budget. Backfill jobs + migration journal + crash recovery. Masked preview. Remote Git + external-commit gate. Cost meter. Quarantined reader. 10-task agent eval. Diagnose tools. WIT cross-version CI.
- **Moved in from the skeleton** (PLAN §21). E08-06 lifecycle phases, E08-11 per-invocation tracing, E11-04 warm build cache (about 3 d).
- **Scope out.** OAuth, import, visual editor.
- **Dependencies.** M1 (perf harness in CI, email, roles).
- **Critical path.** E11 checks gate + perf budget → E12 eval suite → the DoD eval threshold.
- **Effort.** 7–10 wk.
- **Exit criteria.** [DoD M2](definition-of-done.md#m2-harden-lifecycle).

## M4 MCP OAuth (parallel with M5)

- **Goal.** Remote MCP clients such as claude.ai connect with OAuth 2.1 and scoped permissions.
- **Scope in.** `oauth-as` evaluation + security review (or Hydra). CIMD/DCR. Scopes ↔ permissions. MRTR confirmations. Rate limits. Audit (PLAN §15, ADR-010).
- **Scope out.** OAuth for the admin UI login [I].
- **Dependencies.** M0.5 (MCP server, PATs), M1 (roles/permission sets), the S5 delta notes.
- **Critical path.** Off the critical path, but it blocks MVP sign-off. The security review is the long pole [I].
- **Effort.** 4–6 wk. Assumes `oauth-as` passes review. Hydra adds ~1 wk of integration [I].
- **Exit criteria.** [DoD M4](definition-of-done.md#m4-mcp-oauth).

## M5 WP import, basic (brief item 8)

- **Goal.** Import a basic WordPress editorial site with URL and SEO parity, and an honest report.
- **Scope in.** WXR + uploads. Users + hash verification. Block → section transforms. Shortcodes. URL map. Parity crawler. Report.
- **Scope out.** T0 plugin importers (ACF, Yoast, ...) are M8. Theme conversion is M7. Strangler cutover tooling beyond docs [I].
- **Dependencies.** M2 (backfill/job robustness for long imports [I]), M1 (media, routes, redirects, taxonomies, menus).
- **Critical path.** E14 WXR parser → transforms → media → parity crawler → report → MVP.
- **Effort.** 5–7 wk.
- **Exit criteria.** [DoD M5](definition-of-done.md#m5-wp-import-basic).

## MVP

Brief §14 items 1–8. All of M0–M2, M4 and M5 are done. **~58–79 wk + 25% buffer** (revised PLAN figure). [DoD MVP](definition-of-done.md#mvp-sign-off).

## Post-MVP (outline epics in [E16](backlog/E16-post-mvp.md))

| Milestone | Goal | Scope | Depends on | Effort | DoD |
|---|---|---|---|---|---|
| **M6** Visual + chat theme editing | Edit declared data visually, without breaking AI regeneration (C7) | picker, overrides, tokens, undo/redo, scoped AI | MVP (E06, E07, E12) | 6–10 wk | [M6](definition-of-done.md#m6-visual-editor) |
| **M7** Theme import + design-from-URL | Convert block and classic themes. Original themes from a URL. | block-theme converter, render-capture, safeguards | M6 overrides model [I], E14 | 6–8 wk | [M7](definition-of-done.md#m7-theme-import) |
| **M8** Plugin conversion | Tiered plugin migration with an oracle | T0 importers, Playground oracle harness, T1/T2 pipeline, licensing gate | MVP (E11 sandbox, E14) | 10–14 wk | [M8](definition-of-done.md#m8-plugin-conversion) |
| **M9** Commerce | First-party commerce + Woo import | commerce module, Stripe, emails, Woo importer, golden totals, checkout perf | M8 oracle harness (Woo oracle) [I] | 12–20 wk | [M9](definition-of-done.md#m9-commerce) |
| **M10** Parity and scale | Long tail | comments/moderation, forms builder, privacy export/erase, multilingual, read replicas + multi-node, tantivy, TOTP/passkeys, custom admin components, SQLite option, TS guest language, `wp/v2` read shim | MVP | ongoing | per task |
| **Final demo** | Convert a representative WP site end to end with an honest report, then run it with the AI disconnected | blog + CPT + ACF + Yoast + CF7 + small WooCommerce store | M9 (and M7 for the theme [I]) | — | [Final](definition-of-done.md#final-wordpress-to-native-conversion-demonstration) |

**Deferred past MVP (PLAN §15):** TOTP/passkeys; hook inspector, OpenTelemetry export; hash-chained audit; cosign/SBOM; the polished installer; full i18n UI; custom admin components; TypeScript guests.

## Re-planning triggers [I]

- **S1 or S3 fails.** Apply its fallback, amend ADR-001, then re-estimate M0.5 before starting it.
- **Any milestone exceeds the top of its range by > 25%.** Cut scope using the deferral list before extending the range (R1).
- **Wasmtime LTS line changes mid-milestone.** Upgrade only between milestones (R5).

## Inconsistencies noted in PLAN (not resolved here)

1. **MVP total.** The critical-path sum with M4 parallel is 38–52 wk. PLAN's 42–58 wk equals the sum with M4 serial.
2. **Epic sum vs milestones.** The §16 epic efforts sum to roughly 54–79 wk including E0 and E13 OAuth. That is more than the 42–58 wk MVP. See [backlog README](backlog/README.md#effort-reconciliation).
3. **The rebuild-survival e2e (§14) saves a visual-editor draft,** but the visual editor is M6. At M0.5 that step runs once drafts exist [I].
4. **The S3 / M0.5 Event module emits an email event,** but the email subsystem (E9b) is M1. The skeleton uses a log-only transport [I].
5. **M0.5 range vs its scope.** PLAN gives M0.5 10–13 wk. The [SK] cards needed to meet the PLAN §18 M0.5 DoD summed to ~25–27 wk, and ~24–26 wk after thinning (resolved in PLAN §21). PLAN's own epic estimates for E01/E09/E10/E11/E12 also exceed 13 wk. Flagged in [backlog README](backlog/README.md#effort-reconciliation).
6. Other PLAN-level inconsistencies (card size of the §16 example, compose path, undefined "MRTR") are listed in [backlog README › PLAN inconsistencies](backlog/README.md#plan-inconsistencies).
