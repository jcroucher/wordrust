# Visual editor

Source: [PLAN §13](../PLAN.md#13-ux-flows-wireframe-descriptions-in-docsux), [C7](../PLAN.md#1-challenges-to-the-brief), [ADR-005](../adr/0005-one-composition-model.md), [§9 themes](../PLAN.md#9-module-and-theme-formats). Milestone M6. Related: [ai-chat-change-request.md](ai-chat-change-request.md), [git-releases-timeline.md](git-releases-timeline.md), [../migration/themes.md](../migration/themes.md).

## Purpose

The visual editor lets a user select an element in a live preview and adjust spacing, colour, typography, layout, visibility and responsive behaviour directly.

**C7 constraint:** it edits only *declared data*:

- design tokens (`tokens.json`)
- section and block settings
- layout JSON (JSON templates are ordered section lists)
- scoped overrides in `overrides.json`, keyed by `data-cms-id`

It **never edits template source**. Because chat editing and visual editing write to the same model, a visual edit survives when the AI regenerates a section. Contract tests enforce that settings and slots are preserved (M6 DoD).

Publishing produces **1 commit and 1 theme release** (M6 DoD).

## As built (M6, 2026-10-26)

The admin's **Design** screen (`/admin/design`, admins only), built to the wireframe below. Where it differs, and how the pieces work:

- **Drafts.** A draft is the set of declared-data files the admin changed, stored in `theme_drafts` and checked on every save: the theme must load with it. The builder commits it to `drafts/<user id>` after each save. Another tab's save is a conflict (409), not a silent overwrite. A draft started before the live release changed is flagged as stale.
- **Canvas.** The canvas is `/_cms/editor/preview/<template>`: a sample page for the template (the newest published item that uses it, the home page, an archive, search, the 404 page) rendered with the draft. It is `no-store` and `noindex`. The picker listens in the frame's document, which is same-origin, and draws its outline and label chip in the editor, so nothing is injected into the page. A save that changes only tokens or styles swaps the canvas stylesheet in place; a template change reloads the canvas.
- **Layers** is an ARIA tree with arrow keys, Home/End and Enter. Move up, Move down and Remove are buttons in the inspector, because buttons inside tree items break the tree pattern. Escape in the inspector returns focus to the tree.
- **Parts.** Header and footer sections are parts. Their settings change in every template that has them, and the inspector says how many templates that is.
- **Style tab.** Settings apply at the current breakpoint and wider (mobile first). Each field shows its own value, or where an inherited value comes from.
- **Tokens drawer.** It warns when text, muted or accent colours drop below 4.5:1 on the background, in either scheme.
- **Undo/redo** covers 50 states per session, with Ctrl/Cmd+Z and Shift+Z for redo. Each undo or redo saves the draft it lands on.
- **Publish** shows which files change, asks for the password (step-up), and makes one release and one commit (E16a-09).
- **Ask AI about this** opens a change request scoped to the selection. The checks gate fails any file outside the scope until the scope is widened from the change request.
- **Not built yet** [I]:
  - the three-way merge view for conflicts (a stale draft can be published over the change, or discarded);
  - reattaching orphaned styles (they can be deleted);
  - section presets in [+ Add section];
  - editing rich-text settings of template sections;
  - the "affects N sections" count, which counts only direct uses (overrides and colour-token settings).

## Wireframe

```
┌───────────────────────────────────────────────────────────────────────────────┐
│ ‹ Back   Template: Home ▾   [🖥 1280|▭ 768|▯ 375]   ↶ ↷   Draft saved 10:42   │
│                                            [Preview link] [Discard] [Publish] │
├────────────────┬──────────────────────────────────────────┬───────────────────┤
│ Layers         │                                          │ Hero › Heading    │
│ ▾ header (part)│   ┌──────────────────────────────────┐   │ [Settings|Style]  │
│ ▾ hero      ●  │   │ ╔══════════════════════╗ hero    │   │                   │
│    heading  ●  │   │ ║  Big heading  [sel]  ║◂ picker │   │ Settings          │
│    button      │   │ ╚══════════════════════╝         │   │  Text  [______]   │
│ ▸ featured     │   │  ┌────┐ ┌────┐ ┌────┐ featured   │   │  Level [h1 ▾]     │
│ ▸ footer (part)│   │  └────┘ └────┘ └────┘            │   │ Style (scoped)    │
│ [+ Add section]│   └──────────────────────────────────┘   │  Size  [token ▾]  │
│                │                                          │  Color [primary▾] │
│ Tokens ▸       │                                          │  Spacing ◻ ◻ ◻ ◻  │
│                │                                          │  Visible on ☑☑☐   │
│                │                                          │  ⓘ applies @768+  │
│                │                                          │ [Ask AI about this]│
└────────────────┴──────────────────────────────────────────┴───────────────────┘
```

**Regions**

- **Toolbar:** template selector, breakpoint toggle, undo/redo, draft status, preview link, Discard, Publish.
- **Layers:** the section → block tree of the current JSON template, with template parts marked. [+ Add section] lists the section types the active theme declares, plus section presets (imported patterns become presets, [../migration/themes.md](../migration/themes.md)).
- **Canvas:** the real rendered preview. The element picker maps a click to the nearest element that carries a `data-cms-id` and resolves it to a **section, block or token**. Elements that aren't declared can't be selected, and the picker tells the user so.
- **Inspector:**
  - **Settings tab:** the fields the section or block declares in its schema front-matter.
  - **Style tab:** scoped overrides for the current breakpoint, where values pick tokens first. Raw values are allowed within the declared ranges [I].
  - **[Ask AI about this]** opens the AI panel scoped to the selection (e.g. "make this card stack on mobile"). Its output is either a declared-data edit straight into the draft, or, when it needs template changes, a normal change request [I].
- **Tokens drawer:** global colour, type, spacing, radii and breakpoints. A change shows "affects N sections" [I].

## States

| State | What the user sees / can do |
|---|---|
| Clean | No draft. Publish is disabled. |
| Draft (autosaved) | "Draft saved hh:mm". The draft is stored in the DB plus draft commits on `drafts/<user>`, **never only in browser storage** (PLAN §14). It survives a rebuild (rebuild-survival e2e). |
| Selected element | Inspector populated, breadcrumb shown (Hero › Heading). |
| Undeclared element clicked | Inline note: "This part of the template isn't editable visually. Ask AI to make it a setting." [I], with a button that opens a CR. |
| Breakpoint edit | Style values show which breakpoint they apply at, and inherited values show their source. |
| Undo/redo | A per-session history of declared-data operations [I]. |
| Publishing | A diff summary of tokens, settings and overrides, then a commit and a theme release. The steps are shown. No compile is needed (C16). |
| Published | "Live in r44", linking to the timeline. |
| Conflict | Someone published, or an AI CR changed the same template, after the draft started. A three-way merge view per setting [I]. |
| Section regenerated by AI with renamed setting | A contract test fails in the CR and the CR can't be approved. Overrides keep their `data-cms-id`. The user never sees silent loss. |

## Edge cases

- **An override targets a `data-cms-id` that a later release removes.** The override is kept, flagged "orphaned" in Layers, and can be reattached or deleted [I].
- **Two users editing the same template.** Each has their own `drafts/<user>` branch. Publishing the second one triggers the conflict state.
- **Template parts** (header, footer) are shared across templates. The inspector warns "used on N templates".
- **Cacheability.** Changing a per-user section's settings doesn't change its declared cacheability. Only a CR can (PLAN §9).
- **Island JS sections** render in the preview, but their scripts are only those already approved, under CSP (ADR-005).
- **Contrast.** A token change that drops theme contrast below AA shows a warning. The axe check runs on publish [I].
- **Undo after publish** isn't undo. It's a new edit, or a rollback from the timeline.

## Accessibility notes (WCAG 2.2 AA)

- **Keyboard selection without the mouse.** The Layers tree is a `tree` with arrow-key navigation, and selecting a tree node selects the element in the canvas. The canvas picker is a convenience, never the only path (2.1.1).
- **Dragging:** reordering sections by drag also has move up/down buttons (2.5.7 Dragging Movements).
- **Focus:** selecting an element moves focus to the inspector heading. Esc returns to the tree [I]. The canvas iframe is titled.
- **Live regions:** a polite region announces "Draft saved" and "Published r44". Validation errors are linked to their fields.
- **Not colour-only:** selection outlines have a 3:1 contrast, a ≥ 2 px stroke and a text label chip. The colour pickers show the token name and hex value [I].
- **Breakpoint toggle** is a radio group with text labels, not icons alone.
- **Reduced motion:** no animated outline transitions.
- **Target size ≥ 24 px** for spacing steppers and layer toggles.
- **Editor vs output:** the editor UI must be AA. The theme output is checked separately by axe.
