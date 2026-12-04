# AI chat and change request card

Source: [PLAN §13](../PLAN.md#13-ux-flows-wireframe-descriptions-in-docsux) and [§10.1 lifecycle](../PLAN.md#101-change-request-lifecycle). Related: [§10.5 providers](../PLAN.md#105-providers), [§10.7 autonomy](../PLAN.md#107-autonomy-policy), [§7 perf budgets](../PLAN.md#7-performance-architecture-high-traffic-and-dynamic-pages), [admin-shell.md](admin-shell.md), [git-releases-timeline.md](git-releases-timeline.md).

## Purpose

The site owner uses this flow to ask the embedded AI engineer for a change and then govern that change all the way to production. Every conversation that leads to code produces a **change request** (CR), shown as a card that is updated live. The card carries the lifecycle from PLAN §10.1:

```
chat → intake (≤3 questions) → PLAN → [approve plan] → worktree + preview DB
 → implement loop (≤8 iterations) → checks gate → preview + diff + reports
 → [approve + step-up] → merge commit → release → monitor 10 min → auto-rollback on regression
```

The design has to work against approval fatigue (R10). It does this with plain-language summaries, a highlighted capability diff, risk badges, auto-rollback, and no destructive migrations.

## Wireframe

```
┌ AI panel ───────────────────────────────────────────────┐
│ you: Add events with RSVP and a capacity limit           │
│ AI:  Two questions: (1) Can guests RSVP without an       │
│      account? (2) Waitlist when full?   [answer chips]   │
│ ┌ Change request cr_01J… ─────────────── [Planning ▸] ┐ │
│ │ PLAN                                                 │ │
│ │  What: Event type + RSVP command + upcoming section  │ │
│ │  Impact: new type events.event, new route /events/…  │ │
│ │  Files: modules/events/**, themes/default/sections/… │ │
│ │  Schema diff: +events.event (additive)  [migration ⓘ]│ │
│ │  Capability diff: ⚠ +email:send  ⚠ +http:api.mapbox  │ │
│ │  [compile needed: yes]   Cost est.: ~$0.80 (cap $5)  │ │
│ │  [Approve plan]  [Edit request]  [Cancel]            │ │
│ ├──────────────────────────────────────────────────────┤ │
│ │ STEPS  ✓ worktree  ✓ edit (3 files)  ⟳ build 2/8     │ │
│ │ CHECKS ✓ clippy ✓ tests ✓ contracts ✓ migration dry  │ │
│ │        ✓ deny/audit ✓ gitleaks ✗ axe (1) ⟳ perf      │ │
│ ├──────────────────────────────────────────────────────┤ │
│ │ PREVIEW [desktop|tablet|mobile]  ┌───────────────┐   │ │
│ │                                  │  iframe       │   │ │
│ │ DIFF by module ▾ events (+212 −0)└───────────────┘   │ │
│ │   src/lib.rs  "Adds RSVP that refuses when full" ▸   │ │
│ │ TESTS 14/14  PERF p95 +3% /events   MIGRATION additive│ │
│ │ [Request changes]            [Approve & deploy 🔒]   │ │
│ └──────────────────────────────────────────────────────┘ │
│ ┌ Message ...                                     [↵] ┐ │
│ cost this CR $0.61 / $5 cap · [What is sent to provider] │
└──────────────────────────────────────────────────────────┘
```

The card can be popped out to full width under Developer → Changes → cr_… [I], with the same content.

**Regions**

- **Plan block:** impact, files, schema diff, capability diff, "compile needed?" badge and cost estimate (PLAN §10.1, §13). Schema-only features show "no compile", so the user learns the cheap path exists (C16).
- **Capability diff** is listed first and visually emphasised. Each new capability, egress domain or crate is its own line, with a short explanation of what it lets the module do [I].
- **Steps and checks:** live progress of the implement loop and the checks gate. The gate is clippy `-D warnings`, tests, contract tests, migration dry-run, cargo-deny/audit, gitleaks, axe and the perf budget.
- **Preview:** a responsive preview URL with breakpoint toggles.
- **Diff:** grouped by module, with a plain-language summary per hunk and the raw diff expandable.
- **Reports:** tests, perf (p95 per changed route), and a migration class badge (additive, backfill). Destructive migrations aren't allowed in the MVP.
- **Footer:** the cost meter for this CR against its budget cap, and a data-exposure panel that lists the files, logs and samples sent to the provider. Secrets and PII-flagged fields are never sent (PLAN §10.5, §11).

## States

| State | What the user sees / can do |
|---|---|
| Intake | At most 3 focused questions, with suggested answers as chips. The user can say "just decide" [I]. |
| Plan ready | The plan block. [Approve plan] / [Edit request] / [Cancel]. Nothing is built before plan approval. |
| Implementing | Live steps, with an iteration counter n/8. [Pause] / [Cancel] [I]. |
| Iteration limit hit (8) | "Couldn't get tests passing in 8 attempts", the last errors, and options: [Give guidance and retry] / [Discard]. |
| Checks failed | Failing checks expanded. Approval is disabled. The AI may propose a fix iteration. |
| Perf regression > 15% p95 | Approval is blocked. A typed explicit override exists ("Approve despite regression") and is recorded in the audit log (PLAN §7). |
| Needs approval (normal) | [Approve & deploy] opens step-up re-auth. Merges, migrations, new crates, new capabilities or egress domains and sending to real recipients always land here (PLAN §10.7). |
| Always-human items | Roles and permissions, payment/auth config, secrets and backup restore are shown as "you must do this yourself" with a link to the screen. The agent can't apply them (PLAN §10.7). |
| Deploying | Release steps (deployer, PLAN §14 Releases). |
| Monitoring (10 min) | A countdown and live health and error rate. |
| Live | "Live in r43". The commit links to the timeline with its trailers (Change-Request, Agent, Model, Tests). |
| Auto-rolled back | An alert with the reason and metrics, and [Ask AI to diagnose] / [Revert]. Data written meanwhile is not rolled back (the banner links to [timeline](git-releases-timeline.md)). |
| Budget cap reached | The agent stops and the card shows spend. Raising the cap is an admin action [I]. |
| Interrupted (restart) | "Interrupted at step X", with [Resume] / [Discard] (PLAN §14). |
| Request changes | Free-text feedback goes back into the implement loop on the same worktree. |

## Edge cases

- **Concurrency.** CRs queue FIFO with one sandbox job per CR. A queued card shows its position (PLAN §10.2).
- **Untrusted text.** The user's message may contain pasted untrusted text. Fetched pages, repo files and logs go through the quarantined reader. The UI marks AI claims sourced from external content [I] (PLAN §10.6).
- **MCP-created CRs** show their origin ("from MCP token *laptop-claude*") and can only be approved here, never over MCP (C11).
- **External commits** (ADR-011) appear as CRs without a chat, and they pass the same gate.
- **"Compile needed" turns from no to yes** mid-run, for example when the agent decides validation needs an interceptor. The plan must be re-approved [I].
- **Requests that need a core change** are presented as an upstream proposal, not a CR (C4).
- **Low-scoring model.** Warn on the plan card when the configured model's eval score is low (PLAN §10.5).
- **Long diffs.** Collapse generated files (`crates/site-types/`, `.cms/registry.json`) behind "generated" toggles [I].
- **Stale preview.** If production content changed, a preview built on a synthetic seed may differ. Label the data source (synthetic or masked subset) (PLAN §10.2).

## Accessibility notes (WCAG 2.2 AA)

- **Live regions:**
  - The chat transcript is a `log` region (`role="log"`, `aria-live="polite"`). Streaming tokens are buffered and announced per sentence or paragraph, not per token [I].
  - Step and check transitions are announced through a separate polite status region, at most one announcement per step.
  - Failures and auto-rollback use `role="alert"`.
- **Status icons** (✓ ✗ ⟳) always have text labels ("passed", "failed", "running"). Badges such as "compile needed: yes" and "migration: additive" are text, not colour.
- **Keyboard:** the card is a sequence of headings (Plan, Steps, Checks, Preview, Diff, Reports) that can be navigated with heading keys. Diff hunks are disclosure buttons. The approval buttons come last in tab order, after all evidence (focus order follows the reading order).
- **Step-up dialog:** a modal with a focus trap and `aria-modal`. It returns focus to the approve button. It supports password managers and passkeys and needs no cognitive test (3.3.8 Accessible Authentication).
- **Preview iframe** has a title ("Preview of change cr_…, mobile width"). The breakpoint toggle is a radio group.
- **Target size ≥ 24 px.** The answer chips are buttons, not links.
- **Reduced motion:** spinners become static "running" text.
- **Timing:** the 10-minute monitor never forces any user action (2.2.1).
