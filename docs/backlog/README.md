# Backlog

Task cards for every epic in [PLAN §16](../PLAN.md#16-implementation-backlog-epics-full-task-cards-with-acceptance-criteria-tests-priority-and-effort-in-docsbacklog). Milestones are in [roadmap.md](../roadmap.md), exit criteria in [definition-of-done.md](../definition-of-done.md), risks in [risks.md](../risks.md).

## How to use (for coding agents)

1. Work milestone by milestone. In M0.5, follow the [skeleton order](#m05-walking-skeleton-subset-in-order) below; in M2, the [M2 order](#m2-harden-lifecycle-in-order); in M5, the [M5 order](#m5-wp-import-in-order).
2. Pick the next card whose dependencies are done. One card = one branch/PR [I].
3. A card is done when its acceptance criteria pass **and** the [global DoD](../definition-of-done.md#global-definition-of-done-any-task) holds.
4. Card fields:
   - **ID**: `E<epic>-<nn>`
   - **[SK]**: part of the M0.5 walking skeleton
   - **Priority**: P0 = blocks its milestone's DoD; P1 = expected in the milestone; P2 = can slip [I]
   - **Effort**: ideal days. 1 d ≈ 6 productive hours [I]
   - **Milestone**: the epic default unless the card says otherwise
5. Tags: PLAN's [V]/[S]/[I] convention applies. The split of epics into cards, per-card effort, and any number or name not stated in PLAN are [I]. Inline [I] marks the specific added details.

## Epic index

| Epic | File | Milestone(s) | PLAN effort | Card sum | Cards | [SK] |
|---|---|---|---|---|---|---|
| E00 Spikes | [E00-spikes.md](E00-spikes.md) | M0 | 4–6 wk | 23.5–27.5 d | 15 | 0 |
| E01 Platform skeleton | [E01-platform-skeleton.md](E01-platform-skeleton.md) | M0.5 | 1–2 wk | 8–10.5 d | 8 | 7 |
| E02 Auth/users | [E02-auth-users.md](E02-auth-users.md) | M0.5, M1, M5 | 2–3 wk | 11.5–13 d | 10 | 5 |
| E03 Object engine | [E03-object-engine.md](E03-object-engine.md) | M0.5, M1 | 4–6 wk | 22–23 d | 14 | 9 |
| E04 Content features | [E04-content.md](E04-content.md) | M0.5, M1 | 3–4 wk | 16.5–19 d | 13 | 2 |
| E05 Media | [E05-media.md](E05-media.md) | M1 | 1–2 wk | 7.5–8 d | 6 | 0 |
| E06 Theme engine | [E06-theme-engine.md](E06-theme-engine.md) | M0.5, M1 | 3–4 wk | 14.5–15.5 d | 10 | 5 |
| E07 Admin UI | [E07-admin-ui.md](E07-admin-ui.md) | M0.5, M1, M2 | 4–5 wk | 17.5–20 d | 12 | 6 |
| E08 Extension system | [E08-extension-system.md](E08-extension-system.md) | M0.5, M2 | 2–3 wk | 14.5–15 d | 11 | 5 |
| E09 Module host | [E09-module-host.md](E09-module-host.md) | M0.5, M2 | 4–6 wk | 19–20.5 d | 14 | 12 |
| E09b Email | [E09b-email.md](E09b-email.md) | M1 | 1 wk | 4.5–5.5 d | 5 | 0 |
| E09c Portability | [E09c-portability.md](E09c-portability.md) | M1, M2 | 1–2 wk | 6–7 d | 4 | 0 |
| E09d Persistence and safety | [E09d-persistence.md](E09d-persistence.md) | M0.5, M1 | 1–2 wk | 10.5–11 d | 9 | 5 |
| E10 Releases/migrations | [E10-releases-migrations.md](E10-releases-migrations.md) | M0.5, M1, M2 | 3–4 wk | 16.5–18 d | 11 | 6 |
| E11 Builder/sandbox | [E11-builder-sandbox.md](E11-builder-sandbox.md) | M0.5, M2 | 3–4 wk | 18–19 d | 12 | 7 |
| E12 AI agent | [E12-ai-agent.md](E12-ai-agent.md) | M0.5, M2 | 5–7 wk | 24–25 d | 16 | 9 |
| E13 MCP | [E13-mcp.md](E13-mcp.md) | M0.5, M2, M4 | 1–2 wk + 4–6 wk | ≈ 6–7 d + 15–17 d | 15 | 4 |
| E14 WP import | [E14-wp-import.md](E14-wp-import.md) | M5 (+ E02-10) | 5–7 wk | 25.5–27 d | 15 | 0 |
| E15 Performance | [E15-performance.md](E15-performance.md) | M1, M2 | 2–3 wk | 11–12.5 d | 9 | 0 |
| E16 Post-MVP (E16a split; the rest outline) | [E16-post-mvp.md](E16-post-mvp.md) | M6–M10 | — | E16a: 19 d; outline: 87–114 d | 27 | 0 |

### Effort reconciliation

- **Card sums are floors.** They cover the listed work only. Integration, rework and unknowns take up the gap to the PLAN epic range. Several epics (E09, E12) land at or just below the bottom of their PLAN range. Keep the PLAN range for planning [I].
- **MVP epics (E00–E15) per PLAN §16 sum to ~54–79 wk.** The roadmap's MVP figure is ~42–58 wk + 25% buffer. The card sums for E00–E15 total ~292–319 d ≈ 58–64 wk. These figures disagree; see [PLAN inconsistencies](#plan-inconsistencies).
- **The [SK] subset sums to 119.5–128.5 d (≈ 24–26 wk)** after thinning. It was 127–136 d (≈ 25–27 wk) as first specified, against PLAN's original M0.5 estimate of 10–13 wk.
- **Thinning (PLAN open decision 6, resolved 2026-10-13).** Seven cards the M0.5 DoD doesn't need left the skeleton. This saves 7.5 d, and the work moves later rather than disappearing, so the MVP total is unchanged:
  - to M1: E03-06 TS codegen, E04-03 Tiptap editor widget, E07-04 command actions, E10-06 manual rollback;
  - to M2: E08-06 lifecycle phases, E08-11 per-invocation tracing, E11-04 warm build cache.
- **Why not thinner [I].** Every remaining card is needed for a criterion in [DoD M0.5](../definition-of-done.md#m05-walking-skeleton). Cutting further means dropping a differentiator from the first demo: the behaviour module, auto-rollback, MCP or the rebuild-survival gate. The faster route to *a* demo is the checkpoint below.
- **Checkpoint A (no new scope).** If the cards are ordered so that the WASM module-host cards (E09-03…E09-12, about 15 d) come last, the agent can already ship a schema-and-template-only change (Event type, admin CRUD, public page, release swap, auto-rollback) about 3 weeks before the full skeleton. That's a useful internal demo; the S1 spike has already de-risked the module host by then [I].

## M0.5 walking skeleton subset, in order

Order follows dependencies. Within a group, cards can run in parallel where their dependencies allow. Exit = [DoD M0.5](../definition-of-done.md#m05-walking-skeleton).

**A. Foundation**
1. [E01-01](E01-platform-skeleton.md#e01-01-cargo-workspace-and-crate-layout-sk) Cargo workspace
2. E01-02 `cms` binary (axum, config, tracing)
3. E01-03 Postgres + core migrations runner
4. E01-06 CI pipeline
5. E03-01 Shared system tables
6. E09d-01 Data-root layout
7. E01-07 Compose file and images
8. E09d-02 Read-only containers, fixed UIDs
9. E01-05 Site repo template + `cms init`

**B. Object engine and auth**
10. E03-02 Schema loader + validation
11. E03-03 DDL generator
12. E03-04 Schema diff + expand-only classifier
13. E03-05 `site-types` codegen
14. E03-07 Typed query compiler
15. E02-01 Users + argon2id
16. E02-02 Login/sessions
17. E02-03 CSRF
18. E02-05 Roles and permission sets
19. E03-08 Permission predicates
20. E03-09 CRUD service + optimistic lock + audit
21. E03-10 Routes + radix lookup

**C. Extension system and module host**
22. E08-01 Job queue
23. E08-02 Registry builder
24. E08-03 Commands
25. E08-04 Queries
26. E08-05 Event outbox + dispatcher
27. E09-02 `cms:host@1` WIT
28. E09-01 Engine config
29. E09-05 Payload codec
30. E09-03 Capability linker: imports
31. E09-04 Capability linker: grants/egress
32. E09-06 Host impls: objects, jobs, settings, log
33. E09-07 Email stub transport
34. E09-08 `cms-sdk` macros
35. E09-09 Native test `Ctx`
36. E09-10 `test-host`
37. E09-11 Deployer compile + HMAC cache
38. E09-12 SDK docs bundle

**D. Rendering and admin**
39. E06-01 minijinja env
40. E06-02 Section front-matter
41. E06-03 Declared queries + prefetch
42. E06-04 JSON templates + resolver
43. E04-02 `cms-richtext`
44. E04-01 Article type + route
45. E06-05 Default theme (skeleton)
46. E01-04 Admin package + OpenAPI client
47. E07-01 Admin shell
48. E07-02 Generated list
49. E07-03 Generated edit form

**E. Releases**
50. E10-01 Release artifact
51. E02-04 Step-up re-auth
52. E10-02 Approval tokens
53. E10-03 Deployer pipeline
54. E10-04 Additive migration apply
55. E10-05 Health monitor + auto-rollback
56. E10-07 Startup recovery (basic)
57. E07-07 Releases timeline

**F. Builder and sandbox**
58. E11-01 Builder service
59. E11-02 Worktrees
60. E11-03 Sandbox job API
61. E11-05 Preview DB + synthetic seed
62. E11-06 Preview URL
63. E11-07 Checks gate (skeleton set)
64. E11-08 Merge with trailers

**G. AI agent**
65. E12-01 `cms-llm`
66. E12-02 Recorded-LLM fixture
67. E12-03 Change-request state machine
68. E12-05 Context builder
69. E12-06 Read/write tools
70. E12-04 Intake + plan
71. E12-07 Execute tools + implement loop
72. E07-05 AI chat panel
73. E07-06 Change-request card
74. E12-08 Approve & deploy
75. E12-09 Follow-up change on existing data
76. E09d-04 Builder resume of interrupted change requests

**H. MCP**
77. E13-01 rmcp server
78. E13-02 Tools from registry
79. E13-03 PATs
80. E13-04 MCP audit

**I. Skeleton gates**
81. E09d-03 Install-ID interlock
82. E09d-09 Rebuild-survival e2e (required on every core PR from here on)

## M2 harden lifecycle, in order

Added 2026-10-16 [I]. Order follows dependencies and the roadmap's critical path (checks gate + perf budget → eval suite → DoD 2.1). Within a group, cards can run in parallel where their dependencies allow. Exit = [DoD M2](../definition-of-done.md#m2-harden-lifecycle).

**A. Primitives (DoD 2.8)**
1. E08-09 Ordering solver (done 2026-10-16)
2. E08-07 Interceptors inside transactions (done 2026-10-17)
3. E08-08 Filters (done 2026-10-18), then the deferred filter points `navigation.items.transform@1` (E04-09) and `seo.meta.transform@1` (E04-11)
4. E08-06 Lifecycle phases (done 2026-10-18)
5. E08-10 Contract versioning and `cms contracts diff` (done 2026-10-18)
6. E08-11 Per-invocation tracing (done 2026-10-18)
7. E09-13 WIT cross-version CI (done 2026-10-18)
8. E09-14 WASM coredumps (done 2026-10-19)

**B. Migrations (DoD 2.3)**
9. E10-08 Backfill jobs
10. E10-09 Multi-release jobs and events (N and N-1)
11. E11-12 Production-clone migration dry-run
12. E10-10 Physical cleanup action

**C. Sandbox, supply chain and checks (DoD 2.5, 2.6)**
13. E11-04 Warm build cache (done 2026-10-19)
14. E11-09 Crate mirror with allow-list and 7-day cooldown (done 2026-10-19)
15. E11-10 Egress proxy and masked preview subset (done 2026-10-19)
16. E11-11 Full checks gate: audit, axe, perf budget, Semgrep (done 2026-10-19)

**D. Git (DoD 2.2)**
17. E09c-03 Remote Git push/pull
18. E09c-04 External-commit gate

**E. Agent (DoD 2.4, 2.7, then 2.1)**
19. E12-10 Quarantined reader (done 2026-10-19)
20. E12-12 PII guard test (done 2026-10-19)
21. E12-11 Cost meter, budget cap and data-exposure panel (done 2026-10-19)
22. E12-13 Diagnose tools (done 2026-10-19)
23. E12-14 `deps.add` with approval (needs E11-09) (done 2026-10-19)
24. E12-16 Drift check (done 2026-10-19)
25. E13-05 Change-request creation over MCP (done 2026-10-19)
26. E07-12 Developer → Contracts and Performance pages (needs E08-10) (done 2026-10-19)
27. E12-15 10-task agent eval suite (harness done 2026-10-19; the live runs need the owner's approval to spend, and a local model runtime)

## M5 WP import, in order

Added 2026-10-19 [I]. Order follows the roadmap's critical path (WXR parser → transforms → media → parity crawler → report). M4 (E13 OAuth) can run alongside it. Exit = [DoD M5](../definition-of-done.md#m5-wp-import-basic).

**A. Fixtures and parsing**
1. E14-01 Fixture WordPress site generator (also produces E02-10's real-hash fixtures) (done 2026-10-20)
2. E14-02 WXR streaming parser (quick-xml) (done 2026-10-20)
3. E14-03 Safe PHP unserializer (done 2026-10-20)
4. E14-04 Inventory and mapping plan (done 2026-10-20)
5. E14-05 Dry-run import into a staging DB with ID remap (done 2026-10-20)

**B. Transforms**
6. E14-06 Block → section/AST transform (done 2026-10-20)
7. E14-07 Classic content: `wpautop` normaliser and shortcode mappers (done 2026-10-20)
8. E14-08 URL rewrite with lol_html (done 2026-10-20)

**C. Media, users and URLs (DoD 5.1, 5.4)**
9. E14-09 Media fetch, dedupe and variants (done 2026-10-20)
10. E02-10 WordPress hash verifiers with rehash (done 2026-10-20)
11. E14-10 Users import with hash verification (done 2026-10-20)
12. E14-11 URL map, redirects and permalink → routes (done 2026-10-21)

**D. Parity and report (DoD 5.2, 5.3)**
13. E14-12 Parity crawler (done 2026-10-21; no axe, Lighthouse or visual diff)
14. E14-13 Import report UI and migration wizard (done 2026-10-21)
15. E14-14 Delta import and cutover runbook (P1) (done 2026-10-21)
16. E14-15 REST + application-password source (P2) (done 2026-10-21)

## PLAN inconsistencies

These were recorded when the backlog was written. PLAN §20 and §21 resolve items 3–7.

1. **Example card size.** PLAN §16's example "E9-03 Capability linker" is 3–4 d, but §16 says cards are ≤ 2 d. It is split into [E09-03](E09-module-host.md) and [E09-04](E09-module-host.md).
2. **Epic naming.** PLAN uses `E0`, `E1`, …. Files use zero-padded `E00`, `E01` as requested. Card IDs follow the files (`E09-03`, not `E9-03`).
3. **Effort totals.** PLAN §16 epic efforts sum to more than the §15 MVP figure. The M0.5 skeleton scope also exceeds 10–13 wk by PLAN's own epic estimates. See [Effort reconciliation](#effort-reconciliation).
4. **Compose path.** PLAN §18 says `docs/compose.yml`. §19 doesn't list a compose file under `docs/`, and a compose file is not documentation. Cards assume `deploy/compose.yml` [I]. **Resolved:** the file is at [`deploy/compose.yml`](../../deploy/compose.yml) (E01-07).
5. **Email in the skeleton.** The M0.5 Event module emits an email event (S3, §18), but the email subsystem (E9b) is M1. E09-07 adds a log/capture transport [I].
6. **Visual-editor draft in the rebuild-survival e2e.** It is required at M0.5, but the visual editor is M6. E09d-09 uses a `drafts/<user>` commit fixture until E16a-05 [I]. **Resolved (2026-10-26):** both layers now save a real editor draft (E16a-08).
7. **"MRTR"** (M4, E13) is undefined in PLAN. See the note in [E13](E13-mcp.md).
