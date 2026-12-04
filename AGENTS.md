# Agent instructions (wordrust)

This repo is the **wordrust** AI-native CMS. M0 spikes, the M0.5 walking skeleton, M1 (widen the CMS), M2 (harden the lifecycle), M5 (WordPress import), M4 (MCP OAuth) and, after the MVP, M6 (the visual editor), M7 (theme import and design-from-URL), M8 (plugin conversion) and M9 (commerce) are built. Criteria that wait on the owner: M2's DoD 2.1 and M8's 8.2/8.3 need live agent runs, M4's 4.1 needs a claude.ai session on a public HTTPS domain, M9's 9.1 needs a run against Stripe's test mode with the owner's keys, and 9.5 needs the reference box (see the milestone notes in the definition of done). Card statuses in [`docs/backlog/`](docs/backlog/README.md) say what is done and what is still open.

## Before doing anything

1. Read [`docs/README.md`](docs/README.md), then [`docs/PLAN.md`](docs/PLAN.md).
2. Work in milestone order ([`docs/roadmap.md`](docs/roadmap.md)): **M0 spikes → M0.5 walking skeleton → M1 → M2 → M5 / M4**.
3. Take tasks from [`docs/backlog/`](docs/backlog/README.md). Tasks tagged `[SK]` make up the walking skeleton (thinned to 82 cards; follow the order in the backlog README).
4. A milestone is finished only when its criteria in [`docs/definition-of-done.md`](docs/definition-of-done.md) pass.

## Fixed decisions

Don't re-litigate these. If you think one is wrong, raise an ADR.

- **Core and modules**
  - Rust core: axum, sqlx/Postgres, minijinja.
  - Site modules are Rust compiled to `wasm32-wasip2` components and hosted by Wasmtime ([ADR-001](docs/adr/README.md)).
  - Guests are synchronous. The host does async I/O.
- **Data and schema**
  - Postgres only for the MVP.
  - Object types are TOML schema files.
  - Migrations are expand-only. There are no physical drops in the MVP.
- **Execution and safety**
  - The builder never executes repo code. All builds, tests and lint runs happen in the `sandbox`.
  - The deployer never accepts precompiled `.cwasm` from outside the host.
  - Approval tokens come only from human step-up sessions.
- **Persistence**
  - Containers are stateless and run read-only.
  - All state lives under the bind-mounted `./data/` root.
  - The rebuild-survival e2e test must pass ([ADR-013](docs/adr/README.md), [`docs/ops/persistence.md`](docs/ops/persistence.md)).
- **MCP**: personal access tokens for the MVP. OAuth comes later, behind a trait.
- **Licence and stack pins** ([PLAN §21](docs/PLAN.md#21-decisions-resolved-2026-10-13)):
  - Core and SDKs are Apache-2.0, except `crates/cms-wp`, which ports WordPress code and is GPL-2.0-or-later ([ADR-007](docs/adr/0007-licence.md), amended 2026-12-03). Don't port WordPress code into any other crate. Modules converted from WordPress plugins are GPL-2.0-or-later and stay in the site repo.
  - The admin is Vue 3 + Vite.
  - Wasmtime is pinned to the 48.x LTS line. Don't bump to non-LTS releases.

## Working rules

- Distinguish verified facts from assumptions. Use the tags [V]/[S]/[I].
- Every change needs tests. Respect the perf budgets ([`docs/performance.md`](docs/performance.md)) and accessibility (WCAG 2.2 AA).
- Never commit secrets, user data, uploads or `./data/`.
