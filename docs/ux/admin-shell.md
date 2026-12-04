# Admin shell

Source: [PLAN §13](../PLAN.md#13-ux-flows-wireframe-descriptions-in-docsux). Related: [ai-chat-change-request.md](ai-chat-change-request.md), [git-releases-timeline.md](git-releases-timeline.md), [mcp-tokens.md](mcp-tokens.md), [PLAN §9 Admin](../PLAN.md#9-module-and-theme-formats).

## Purpose

The admin shell is the frame around every admin screen. A WordPress user should recognise it straight away: a left nav, the content in the middle and a dashboard as the home page. It adds two things WordPress doesn't have:

- a **Developer** area for changes, releases, contracts, logs, health and performance
- a **persistent AI panel** on the right that stays open while the user navigates

The admin is a Vue 3 + Vite SPA with a typed client generated from the utoipa OpenAPI spec (PLAN §4). For the MVP, the screens are generated from schemas: list, edit, filters and command actions (PLAN §9). The site works fully without the AI, so the shell must be complete with the panel hidden or the AI provider disconnected.

## Wireframe

```
┌───────────────────────────────────────────────────────────────────────────────┐
│ [≡] Site name ▾   (search ⌘K [I])          [release r42 ● healthy]  [?] [me ▾]│
├──────────────┬───────────────────────────────────────────┬────────────────────┤
│ Dashboard    │  Breadcrumb › Content › Articles           │ AI engineer   [–]  │
│ Content    ▾ │  ┌──────────────────────────────────────┐  │ ────────────────── │
│   Pages      │  │ [+ New]  Filter ▾  Status ▾  Search  │  │ context: Articles  │
│   Articles   │  ├──────────────────────────────────────┤  │                    │
│   Events     │  │ ☐ Title          Status   Updated    │  │ > "Add a field..." │
│ Media        │  │ ☐ Hello world    Published 2h ago    │  │                    │
│ Menus        │  │ ☐ Draft post     Draft     1d ago    │  │ [CR card cr_01J..] │
│ Appearance   │  │ ...                                   │  │                    │
│ Modules      │  └──────────────────────────────────────┘  │                    │
│ Users        │  [Bulk actions ▾]  ‹ cursor pagination ›    │ ┌────────────────┐ │
│ Settings     │                                            │ │ Message...  [↵]│ │
│ Developer  ▾ │                                            │ └────────────────┘ │
│   Changes  3 │                                            │ cost: $0.42 / $5   │
│   Releases   │                                            │ provider: Anthropic│
│   Contracts  │                                            │ [data exposure ⓘ]  │
│   Logs       │                                            │                    │
│   Health     │                                            │                    │
│   Performance│                                            │                    │
└──────────────┴───────────────────────────────────────────┴────────────────────┘
```

**Regions**

- **Top bar:** site switcher (single site in the MVP, since multisite is a non-goal), the release badge (current release id + health, linking to [Releases](git-releases-timeline.md)), help and the user menu (profile, sessions, sign out).
- **Left nav** (order fixed by PLAN §13): Dashboard, Content (one entry per object type, generated from schemas and module `admin.nav` entries in the manifest, PLAN §8.3), Media, Menus, Appearance, Modules, Users, Settings, Developer (Changes, Releases, Contracts, Logs, Health, Performance). Entries are hidden when the user lacks the permission. They are never shown and then refused [I].
- **Main:** generated CRUD screens (list, edit, filters, command actions). Commands declared in the registry show up as row and bulk actions (PLAN §8.1).
- **AI panel:** chat plus inline change-request cards ([ai-chat-change-request.md](ai-chat-change-request.md)). It is aware of the current screen (e.g. "context: Articles"), and its footer shows the cost meter against the budget cap and a data-exposure link (PLAN §10.5). It can be collapsed to a rail, and its open or closed state is remembered per user [I].
- **Developer → Contracts** renders `.cms/registry.json`: every contract, its schema, providers, subscribers and docs (PLAN §8.3).
- **Developer → Changes** shows a count badge for change requests that are waiting for the user's approval [I].

## States

| State | What the user sees / can do |
|---|---|
| Normal | Full nav. AI panel available. Release badge green with text "healthy". |
| AI provider not configured | The AI panel shows "AI is off. The site works normally." [I] with [Configure provider] for admins. Developer → Changes still lists any human or external-commit change requests (ADR-011). |
| AI provider unreachable or over budget | The panel is read-only and shows the reason. In-flight change requests are marked paused. Nothing else in the admin is affected (principle 5). |
| Role-limited user (e.g. editor) | Developer area hidden, or limited to read-only Logs if granted [I]. The AI panel offers only what the user's permissions allow (autonomy policy, PLAN §10.7). |
| Release deploying | The badge reads "deploying r43…", with a link to live steps. |
| Release auto-rolled back | A persistent top banner: "Release r43 was rolled back automatically: error rate rose. You're on r42." [I], with links to the change request and the timeline. |
| Interrupted change request after restart | A toast plus a Changes badge: "1 change was interrupted. Resume or discard." (PLAN §14: the builder resumes interrupted runs). |
| Install-ID mismatch | The shell doesn't load. `cms` refuses to start and the operator sees the interlock error page ([install-wizard.md](install-wizard.md)). |
| Session expired | A modal re-login that keeps the unsaved form state in memory, plus a DB autosave for content (PLAN §6). |

## Edge cases

- **Many object types.** Content groups collapse after N types and gain a filter box [I]. Module-provided nav is grouped under its module label.
- **Narrow viewport.** The left nav becomes a drawer, and the AI panel becomes a full-screen sheet opened from a floating button [I]. The admin must stay usable at 320 CSS px (WCAG reflow).
- **Deprecated (hidden) fields** from expand-only migrations (PLAN §6.3) don't appear in generated forms. Developer → Contracts still lists them, marked deprecated.
- **Two admins act on the same change request.** Approval is a single-use token minted by step-up, so the second click sees "already approved by X" [I].
- **Optimistic-lock conflict** (`version int`) on save. Show a diff-and-merge dialog and never overwrite silently.
- **Untrusted content.** Module labels, content titles and log lines are untrusted. They are always text-escaped, and log lines are never rendered as HTML.
- **The core is immutable.** No screen offers "edit core". Proposals that need a core change are shown as "upstream proposal" (C4).

## Accessibility notes (WCAG 2.2 AA)

- **Landmarks:** `header`, `nav[aria-label="Main"]`, `main`, `aside[aria-label="AI engineer"]`. A "Skip to main content" link comes first, plus a second skip link to the AI panel [I].
- **Focus order:** top bar → left nav → main → AI panel. Opening or closing the panel never steals focus. When the panel is opened from a shortcut, focus moves to its input.
- **Keyboard:** every nav item is reachable by Tab. Expandable groups use `aria-expanded` with Enter/Space. Any keyboard shortcuts [I] can be remapped or turned off (2.1.4 Character Key Shortcuts).
- **Status badges** (release health, change-request counts) pair colour with text or an icon plus an accessible name, e.g. "Release r42, healthy". They are never colour-only (1.4.1).
- **Live regions:** the deploy and rollback banners use `role="status"`, and auto-rollback uses `role="alert"`. Streaming AI text has its own polite region ([ai-chat-change-request.md](ai-chat-change-request.md)), so the shell doesn't double-announce it.
- **Contrast:** text ≥ 4.5:1, UI components and focus rings ≥ 3:1. The focus indicator is never hidden by sticky headers or the panel (2.4.11 Focus Not Obscured).
- **Target size:** interactive targets ≥ 24×24 CSS px (2.5.8), including row checkboxes and the panel collapse control.
- **Reduced motion:** drawer and panel transitions are turned off under `prefers-reduced-motion`.
- The axe check in the gate covers the admin as well as themes (PLAN §10.1 checks gate) [I].
