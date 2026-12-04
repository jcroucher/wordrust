# Git and releases timeline

Source: [PLAN §13](../PLAN.md#13-ux-flows-wireframe-descriptions-in-docsux), [ADR-009](../adr/0009-releases.md), [§6.3](../PLAN.md#63-schema-evolution), [§14 Releases](../PLAN.md#releases). Related: [ai-chat-change-request.md](ai-chat-change-request.md), [admin-shell.md](admin-shell.md), [ADR-011](../adr/0011-human-developer-path-remote-git.md).

## Purpose

Developer → Releases shows the site's history. Every commit and release appears with its originating change request, author or agent, tests, perf and deploy status. The user can also:

- **revert** a change, which creates a new CR
- **roll back** a release, which repoints production to an earlier release

**The difference between code and data is the core message.** A Git revert doesn't reverse a migration or user data changes. Migrations are expand-only, so a code rollback never requires a DB rollback (PLAN §6.3), and the UI says so.

## Wireframe

```
┌ Developer › Releases ─────────────────────────────────────────────────────────┐
│ ⓘ Rolling back changes code only. Content, orders and other data stay as they │
│   are. Migrations are additive, so older code still works.  [Backups →]       │
├───────────────────────────────────────────────────────────────────────────────┤
│ Filter: [All|AI|Human|External] [Releases only ☐]       Remote: origin ✓ synced│
│                                                                               │
│ ● r44  LIVE  10:42 today   Visual edit: hero spacing          [Roll back to ▾] │
│ │   commit 9f3c… by jane (visual editor)  tests ✓ 0 changed  perf –            │
│ ● r43  rolled back automatically 09:58  "Add events RSVP"                      │
│ │   commit 1ab2… agent:builder model:<model>  CR cr_01J…  tests 14/14 ✓        │
│ │   perf p95 +3%  migration: additive  error rate ↑ 4.1% → auto-rollback       │
│ │                                     [View CR] [Diff] [Revert…] [Diagnose]    │
│ ● r42  09:10   "Add Event type"   CR cr_01H…  tests ✓  perf ✓   [Roll back to] │
│ ○ —    commit 77de… external (git push by dev@…)  gate: pending  [View CR]     │
│ ┊ older than rollback window (last N releases): revert only                   │
└───────────────────────────────────────────────────────────────────────────────┘
```

**Regions**

- **Data banner:** always visible on this page. It links to backups (`cms backup`, PLAN §14 Backups).
- **Filters:** origin (AI, human visual or content edit, external commit) and releases-only.
- **Rows:** release id, status (LIVE, superseded, rolled back automatically, failed health check, rolled back manually), commit sha, author or agent and model, commit trailers (Change-Request, Agent, Model, Tests; PLAN §10.1), test result, perf delta, migration class and deploy status.
- **Actions:**
  - **[Revert…]** creates a *new change request* that undoes the commit. It goes through the full gate and approval.
  - **[Roll back to rN]** repoints the release pointer to a release still inside the rollback window (last N releases). It needs step-up re-auth [I: re-auth requirement mirrors deploy].
  - **[Diagnose]** asks the AI to investigate a failure.
- **Remote status:** optional push/pull state for a configured remote (ADR-011).

## States

| State | What the user sees / can do |
|---|---|
| Healthy, live | The LIVE release is highlighted, with health and the time it went live. |
| Deploying | A row with live deployer steps: verify token + hash → expand migrations → compile → shadow smoke → pointer swap → registry swap. |
| Monitoring | The new release is in its 10-minute watch, with a countdown and error-rate sparkline (with a text value). |
| Auto-rolled back | The row is marked with the reason and the metrics. The pointer is back on the previous release. An alert banner appears in the shell. |
| Rollback target outside window | [Roll back to] disabled with the reason "outside rollback window". Revert is still offered. |
| Rollback confirm dialog | Lists what changes (modules, theme, templates) and what doesn't (data, migrations stay applied, deprecated fields stay hidden). Then step-up. |
| External commit pending | Shown as a CR awaiting the same checks gate and approval (ADR-011). |
| Remote diverged | Warning with [Pull into CR] [I]. Force-push is never offered (PLAN §10.7 "never"). |

## Edge cases

- **Rolling back past a release that added a field.** The older code ignores the new column (expand-only). Data entered into the field is kept and reappears when the user rolls forward.
- **Rolling back past a backfill job still running.** Jobs record the release id they run against, and N and N-1 stay loaded (PLAN §14 deployer step 7). The dialog shows "1 backfill job will continue on r43 code" [I].
- **Physical column cleanup** isn't possible while any release in the rollback window references the field. It is a separate admin action with a snapshot (PLAN §6.3).
- **Reverting a visual-editor publish** produces a CR with no compile, via the fast path.
- **Rollback of a core upgrade** is not on this page. Core upgrades revert automatically on failure through `cms upgrade` (PLAN §14 Core upgrades).
- **Untrusted text.** Commit messages from external commits are untrusted and rendered as text.

## Accessibility notes (WCAG 2.2 AA)

- **Semantic list:** the timeline is an ordered list (`ol`) with each release as a `li` headed by an `h3`. Screen-reader users can jump between releases by heading.
- **Status text:** status is text (LIVE, rolled back automatically). Dots and colour are decorative (1.4.1). Sparklines have a text alternative ("error rate 4.1%, threshold 2%" [I]).
- **The data banner** is static text near the top, not a dismissible toast, so it is always perceivable. It isn't a live region.
- **Live regions:** deploy progress and rollback completion are announced politely, and auto-rollback assertively.
- **Dialogs:** confirm dialogs trap focus, have a descriptive title, and put focus on Cancel first for destructive repointing [I].
- **Keyboard:** row actions are reachable without hover. No hover-only menus.
- **Target size ≥ 24 px. Reduced motion:** no animated timeline drawing.
