# Plugin converter

Source: [PLAN §13](../PLAN.md#13-ux-flows-wireframe-descriptions-in-docsux) and [§12.4](../PLAN.md#124-plugin-conversion). Spec: [../migration/plugins.md](../migration/plugins.md). Licensing: [../research/licensing.md](../research/licensing.md), [ADR-007](../adr/0007-licence.md). Related: [migration-wizard.md](migration-wizard.md), [ai-chat-change-request.md](ai-chat-change-request.md). Milestone M8.

## Purpose

The plugin converter turns a WordPress plugin into a native module, or routes it to a deterministic importer or a native equivalent. It is honest about tier and fidelity. The flow is (PLAN §13):

**Upload → Licence and rights → Inventory/spec → Oracle scenarios → Progress → Goldens report → Change request**

The output is always a normal change request, with the same gate, approval and release path. PHP runs only inside the oracle sandbox on fixture data with no egress. It never runs in production (C6, ADR-006).

## Wireframe

```
┌ Convert a WordPress plugin ───────────────────────────────────────────────────┐
│ ① Upload ─ ② Licence & rights ─ ③ Inventory/spec ─ ④ Oracle scenarios         │
│ ─ ⑤ Progress ─ ⑥ Goldens report ─ ⑦ Change request                            │
├───────────────────────────────────────────────────────────────────────────────┤
│ ② Licence and rights                                                          │
│  Detected licence: GPL-2.0-or-later  (plugin header + license.txt)            │
│  Tier estimate: T1 simple (1 shortcode, 1 settings page, no custom tables)    │
│                                                                               │
│  ◉ Source-informed conversion  → output licensed GPL-2.0-or-later,            │
│     attribution kept, lives in your site repo, never bundled into core        │
│  ○ Spec-only clean room  (agent A writes spec from docs + black-box           │
│     behaviour; agent B implements without source; logs retained)             │
│  ○ Decline                                                                    │
│                                                                               │
│  ☐ I confirm I have the right to convert this copy of the plugin.            │
│  Will be removed: licence-key checks, update server, vendor trademarks.      │
│  External services found: api.example-vendor.com → needs your own account    │
│                                              [‹ Back]      [Continue ›]       │
└───────────────────────────────────────────────────────────────────────────────┘
```

**Steps**

1. **Upload.** A zip, a repo URL, or "pick from the inventory of an imported site". Uploads get zip-slip protection and size limits (PLAN §11).
2. **Licence and rights.** Licence detection plus the user's attestation. What the user can choose depends on the licence:
   - **GPL:** source-informed conversion, with output under GPL-2.0-or-later and attribution.
   - **Unknown or proprietary:** spec-only clean room or decline. Source-informed conversion is blocked (M8 DoD).

   The step always shows: we **never** reimplement licence checks or paid-service access, and trademarks are stripped.
3. **Inventory/spec.** Hooks, shortcodes, blocks, settings, admin screens, DB usage (custom tables, options, meta), assets, REST routes, cron, external services and secrets. These are mapped to native objects and contracts using the hook map ([PLAN §8.4](../PLAN.md#84-wordpress-hook-mapping-examples-full-table-in-docs)). Unmappable hooks are listed (e.g. `posts_clauses`, pluggable overrides). A tier is assigned (T0–T3). T0 routes to the deterministic importer, and T3 routes to a native module plus a data importer instead of conversion.
4. **Oracle scenarios.** Playground CLI scenarios built from a Blueprint fixture. The user reviews and edits them. The recorded goldens are HTTP responses, DB diffs, emails and cron effects.
5. **Progress.** The live implement loop in the sandbox (same as the CR card).
6. **Goldens report.** Pass or fail per golden, against the tier target: T1 ≥ 95% goldens with ≤ 1 manual fix; T2 ≥ 80% with gaps reported. Then the conversion report: complete, partial, unsupported, risks and manual steps.
7. **Change request.** A normal CR card ([ai-chat-change-request.md](ai-chat-change-request.md)), with `license = "GPL-2.0-or-later"` in the manifest where applicable, plus the data import step.

## States

| State | What the user sees / can do |
|---|---|
| Licence unknown | Only "spec-only clean room" and "Decline" can be chosen. The source-informed option is disabled and the reason is shown. |
| Proprietary / premium detected | Same as unknown, unless the code is GPL. The conversion applies only to the user's own legitimately obtained copy, and we never redistribute it ([licensing.md](../research/licensing.md) §b). |
| Attestation missing | Continue is disabled. |
| T0 detected (ACF, CPT UI, Yoast/RankMath, Redirection, CF7 + Flamingo) | "No conversion needed. A built-in importer handles this data." The importer is configured in the migration mapping. |
| T3 detected (WooCommerce, Elementor, WPML/Polylang, The Events Calendar) | "Use the native module + data importer." Links to [../migration/commerce.md](../migration/commerce.md) where relevant. |
| Clean-room mode | Two phases are shown: Spec (agent A, with source access only to docs and recordings [I]), then Implement (agent B, no source). The logs are attached to the CR. |
| Scenarios running | Per-scenario progress with the oracle recording count. |
| Goldens below tier target | The report shows the gaps. The user can accept a partial result (the CR is labelled partial) or iterate [I]. |
| External service needs secrets | The user enters their own credentials via secrets (always human, PLAN §10.7). The agent never sees them. |
| Malicious behaviour detected in oracle (egress attempts, obfuscation) [I] | Flagged in the report. Egress is denied regardless. |

## Edge cases

- **Plugin dependencies** (the `Requires Plugins` header): either convert the dependencies first or map them to native modules.
- **Plugins that `echo` in hooks, mutate globals or alter raw SQL** get partial or unsupported entries with an explanation (PLAN §8.4 "cannot be mapped").
- **Dynamic hook names** that can't be bounded statically: the scenario coverage determines fidelity, and this is noted in the report.
- **Bundled JS/CSS with a separate licence:** these are excluded unless the user confirms the rights.
- **Plugin text contains prompt-injection content.** It is read only by the quarantined reader (PLAN §10.6), and the plugin code is untrusted.
- **The user changes their licence choice after generation:** the work is invalidated and restarts from step 2 [I].

## Accessibility notes (WCAG 2.2 AA)

- **Licence options** are a `radiogroup` with descriptions linked by `aria-describedby`. Disabled options keep a visible, readable reason (not greyed-out text below 4.5:1).
- **Attestation:** the checkbox label is the full statement, not "I agree".
- **Inventory tables** have headers. Fidelity (good / partial / unsupported) is text, not colour.
- **Live regions:** scenario and implement progress use the same throttled polite region as CR cards. Failures are announced.
- **Goldens report:** a summary sentence first ("41 of 43 goldens pass, 95%, meets T1 target"), then the detail table. The diffs in each golden are text with an expandable side-by-side view.
- **Upload:** a keyboard-accessible file input. Drag-and-drop is optional (2.5.7).
- **Target size ≥ 24 px. Reduced motion respected.**
