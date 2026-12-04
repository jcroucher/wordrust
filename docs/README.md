# wordrust: AI-native CMS documentation

**Status:** architecture and plan approved 2026-10-13. M0 spikes, the M0.5 walking skeleton and M1 are built (2026-10-16), M2 (2026-10-19), M5 (2026-10-21) and M4 (2026-10-23; DoD 4.1 waits on a claude.ai session). Post-MVP, M6 (the visual editor) and M7 (theme import, render-capture and design-from-URL) are built (2026-10-26), M8 (plugin conversion: T0 importers, forms, the licensing gate, the oracle, the goldens gate and the conversion pipeline; DoD 8.2/8.3 wait on live agent runs) and M9 (commerce: products and variants, carts and checkout, the pricing pipeline held to WooCommerce's totals, Stripe Checkout with idempotent webhooks, order emails, the WooCommerce importer; DoD 9.1 waits on a Stripe test-mode run, 9.5 on the reference box) (2026-10-27). What's still open in each milestone is in the card statuses and the milestone notes in [`definition-of-done.md`](definition-of-done.md).
**Name:** "wordrust" is a working name.

## Executive summary

wordrust is an open-source, self-hosted CMS. A WordPress user should feel at home in it from day one. It also has an AI software engineer built into the admin, and that engineer extends each site with **real, tested, reversible code the owner keeps**.

### Stack

- **Core:** Rust (axum, sqlx/Postgres, minijinja).
- **Site modules:** written in Rust and compiled to **WebAssembly components** that run in Wasmtime sandboxes.
- **Fast changes:** most AI-built features are schemas and templates that need no compiling. Behaviour modules compile in a sandbox and go live through an atomic in-process release swap, with no restart.

### What sets it apart

The space now has EmDash (Cloudflare, TypeScript) and WordPress 7.x with its own AI features. Against those, wordrust offers:

1. A governed AI change process: plan → worktree → sandboxed tests → diff and preview → human approval → release → rollback.
2. Performance on high-traffic sites and on pages that can't be cached.
3. Typed business objects.
4. Honest, measurable migration from WordPress.
5. No dependency on a vendor's cloud.

### Non-negotiables

- The site works fully when AI is offline.
- AI never edits the core.
- Approval tokens are minted only in a human session, never by the agent.
- **Docker rebuilds never lose changes or uploads.**

### MVP

| Item | Estimate |
|---|---|
| Full MVP, brief §14 demo items 1–8 | ~58–79 weeks for a solo developer working with AI agents, plus a 25% buffer (about 1.5–2 years) |
| First differentiated demo | ~28–32 weeks, after thinning the skeleton (PLAN §21) |

## Reading order

1. [`PLAN.md`](PLAN.md): the approved master plan, including the challenges to the brief, the ADR summaries and every section.
2. [`adr/`](adr/README.md): decision records. Start with ADR-001 (Rust + WASM) and ADR-013 (persistence).
3. [`architecture/overview.md`](architecture/overview.md) and [`architecture/diagrams.md`](architecture/diagrams.md).
4. Specs:
   - [`data-model.md`](data-model.md)
   - [`extension-api.md`](extension-api.md)
   - [`module-theme-formats.md`](module-theme-formats.md)
   - [`ai-agent.md`](ai-agent.md)
   - [`performance.md`](performance.md)
5. [`security/threat-model.md`](security/threat-model.md)
6. Migration:
   - [`migration/site.md`](migration/site.md)
   - [`migration/themes.md`](migration/themes.md)
   - [`migration/plugins.md`](migration/plugins.md)
   - [`migration/commerce.md`](migration/commerce.md)
7. UX: [`ux/`](ux/)
8. Ops:
   - [`ops/docker.md`](ops/docker.md)
   - [`ops/persistence.md`](ops/persistence.md)
   - [`ops/releases.md`](ops/releases.md)
   - [`ops/backups.md`](ops/backups.md)
   - [`ops/ci.md`](ops/ci.md)
   - [`ops/mcp.md`](ops/mcp.md): MCP endpoint, PATs, Claude Code setup
   - [`ops/email.md`](ops/email.md): SMTP and capture transports, delivery, password reset, registration, users admin
   - [`ops/media.md`](ops/media.md): uploads, EXIF stripping, variants and `picture()`, private media, SVG sanitising, integrity job
   - [`ops/cutover.md`](ops/cutover.md): switching a domain from WordPress: delta import, `legacy.<domain>`, the strangler, DNS, cut-back
   - [`ops/git-remote.md`](ops/git-remote.md): pushing the site repo to a remote, pulling, and the external-commit gate
9. Delivery:
   - [`roadmap.md`](roadmap.md)
   - [`slices/content-slice.md`](slices/content-slice.md): the WordPress import + page editing slice (built 2026-10-13; its "Known gaps" list is historical)
   - [`content-features.md`](content-features.md): M1 content features as built (scheduling, revisions, previews, menus, redirects, sitemap and feeds)
   - [`backlog/`](backlog/README.md)
   - [`risks.md`](risks.md)
   - [`definition-of-done.md`](definition-of-done.md)
   - [`maintainers.md`](maintainers.md): runs and decisions only the maintainer can do (spikes, live evals, reference-box runs)
10. Research evidence:
    - [`research/wordpress-audit.md`](research/wordpress-audit.md)
    - [`research/woocommerce.md`](research/woocommerce.md)
    - [`research/technology.md`](research/technology.md)
    - [`research/rust-ecosystem.md`](research/rust-ecosystem.md)
    - [`research/wasm-runtime.md`](research/wasm-runtime.md)
    - [`research/php-runtimes.md`](research/php-runtimes.md)
    - [`research/mcp.md`](research/mcp.md)
    - [`research/competitors.md`](research/competitors.md)
    - [`research/licensing.md`](research/licensing.md)
    - [`research/spikes/s0-emdash.md`](research/spikes/s0-emdash.md): S0 EmDash design study
    - [`research/spikes/s4-render.md`](research/spikes/s4-render.md): S4 verdict (sections and Tiptap renderer)
    - [`research/spikes/s5-mcp.md`](research/spikes/s5-mcp.md): S5 verdict (MCP + PATs)
    - [`research/spikes/s1-wasmtime-host.md`](research/spikes/s1-wasmtime-host.md): S1 verdict (Wasmtime host gate)
    - [`research/spikes/s2-schema.md`](research/spikes/s2-schema.md): S2 verdict (schemas, DDL, classifier, codegen)
    - [`research/spikes/s3-agent.md`](research/spikes/s3-agent.md): S3 verdict (agent loop, `cms-sdk`, RSVP module, eval harness)
    - [`research/spikes/s6-perf.md`](research/spikes/s6-perf.md): S6 verdict (perf harness and baseline)
    - [`research/sources.md`](research/sources.md): the register of sources for every [V] claim

## Evidence tags

| Tag | Meaning |
|---|---|
| **[V]** | Verified against the primary source, a registry, or GitHub data on 2026-10-13 |
| **[S]** | Secondary source |
| **[I]** / **[A]** | Inference or assumption, to be resolved by a spike |

Summary docs often restate a [V] fact without its URL. Its source is in [`research/sources.md`](research/sources.md) or the matching research file.

The source brief is [`../AI_Native_CMS_Project_Overview.md`](../AI_Native_CMS_Project_Overview.md).
