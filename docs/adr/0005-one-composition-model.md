# ADR-005: One composition model (themes, sections, rich text)

- **Status:** Accepted, 2026-10-13
- **Related:** [PLAN §1 C7](../PLAN.md), [PLAN §9](../PLAN.md), [PLAN §12.2](../PLAN.md)

## Context

The brief expects visual edits to survive when the AI regenerates code. That only works if the visual editor and the AI edit different things. WordPress mixes several composition models: blocks in `post_content`, block themes (`theme.json` v3, `templates/*.html`, `parts/`), classic PHP templates, and the Customizer [V]. The Gutenberg editor is GPL, heavy, and depends on the `wp` global [V]. The Rust Liquid crate hasn't shipped a release in 20 months [V]. There is no Rust renderer for Tiptap JSON [V].

## Decision

- **Themes** are minijinja templates, JSON templates and design tokens (`tokens.json`).
- **Templates and pages** are ordered *section lists* (`sections: [{type, settings, blocks}]`). Each section declares its settings, blocks, slots and **cacheability** in front matter.
- **Rich text** is a Tiptap AST. It appears only inside section/block settings and `richtext` fields, and is rendered by our `cms-richtext` crate, golden-tested against `@tiptap/html`.
- **The visual editor edits only declared data:** tokens, section/block settings, layout JSON, and scoped overrides keyed by `data-cms-id` (`overrides.json`). It never edits template source (C7). Shopify Online Store 2.0 uses the same pattern.
- **WordPress block import** targets sections. Anything unmapped becomes a `legacy-html` block.
- **Data access:** sections call **declared queries**, which core prefetches and batches once per request. This prevents N+1 queries.
- **minijinja** runs with fuel, a recursion limit, strict undefined and auto-escape.
- **Island JS** is allowed only after review, served under a hashed CSP.

## Options considered

| Option | Verdict |
|---|---|
| **minijinja + JSON section templates + tokens + Tiptap AST** | **Chosen** |
| Liquid templates | Rejected: `liquid-rust` is stale (no release in 20 months) [V] |
| Gutenberg blocks as the native model | Rejected: GPL, heavy, assumes the `wp` global [V] |
| Puck / page-builder JSON | Rejected: React page builder; doesn't fit the sections model |
| Leptos / Dioxus admin | Rejected: still 0.x; the editor ecosystem is JS |

## Consequences

**Positive**

- Visual overrides and AI template edits don't collide. Contract tests enforce that settings and slots are preserved.
- Per-section cacheability enables fragment caching on logged-in pages ([PLAN §7](../PLAN.md)).
- Declared queries make the data each page needs visible to the planner and the query-plan gate.
- WordPress `theme.json` maps onto tokens, and block templates map onto JSON templates.

**Negative**

- We write and maintain our own Tiptap renderer (~1 week, ~300–500 lines) [I].
- Classic PHP themes can't be converted structurally, only through render-capture.
- Free-form layout inside a section is limited to what its settings expose.

**Mitigations**

- Golden tests of `cms-richtext` against `@tiptap/html` in CI.
- Every unmapped block or shortcode becomes `legacy-html` and is listed in the migration report.
- The agent can add new section types with no core change.

## Verification / revisit triggers

- Spike S4: minijinja sections + JSON templates + the Tiptap Rust renderer.
- M6: visual overrides survive AI regeneration of a section (contract test).
- M7: Twenty Twenty-Five converts with ≥ 90% of templates mapped.

## References

- [research/rust-ecosystem.md](../research/rust-ecosystem.md): minijinja, Liquid, the Tiptap renderer gap
- [research/competitors.md](../research/competitors.md): editors (Tiptap, Gutenberg, Lexical, Puck)
- [research/wordpress-audit.md](../research/wordpress-audit.md): block storage, block themes
- minijinja: https://docs.rs/minijinja/latest/minijinja/
- Tiptap static renderer: https://tiptap.dev/docs/editor/api/utilities/static-renderer
