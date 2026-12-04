# ADR-011: Human developer path and remote Git

- **Status:** Accepted, 2026-10-13
- **Related:** [PLAN §9](../PLAN.md), [PLAN §10.1](../PLAN.md), [PLAN §14 Portability](../PLAN.md), [ADR-009](0009-releases.md), [ADR-013](0013-stateless-images-data-root.md)

## Context

Every install has a site Git repo (`/data/site`) holding modules, themes, schemas and config. The brief promises that code is owned, reviewable and still works when the AI is offline. Human developers and agencies will want to work in their own editors and CI. If external commits skipped the gate the agent's changes go through, they would become a back door around approval, checks and capability review.

## Decision

- **Optional push/pull to any Git remote**, including auto-push as an extra backup target (ADR-013).
- **External commits pass the same checks gate and approval before release** as agent change requests: clippy, tests, contract tests, migration dry-run, `cargo-deny`/`cargo-audit`, gitleaks, axe and the perf budget.
- **`cms export` / `cms import`** produce and restore a portable bundle: repo + DB dump + uploads.

## Options considered

| Option | Verdict |
|---|---|
| **Optional remote; external commits share the agent's gate** | **Chosen** |
| Agent-only repo (no external commits) | Rejected: breaks ownership and the "works without AI" promise [I] |
| External commits deploy directly | Rejected: bypasses approval tokens and capability review |

## Consequences

**Positive**

- Humans and the AI work through one release path, with the same audit trail.
- Sites can move between hosts. A remote provides an off-host copy of the history.

**Negative**

- Merge conflicts between external commits and in-flight agent worktrees [I].
- A remote is another place where secrets could leak if they're ever committed.

**Mitigations**

- gitleaks in the checks gate.
- `.gitignore` covers `uploads/`, `.env*`, `*.sql` and `target/`.
- Secrets live in the DB, never in the repo.

## Verification / revisit triggers

- M1: `cms export` → `cms import` reproduces the site.
- M2: an external commit gets the same gate.
- CI includes a restore drill.

## References

- [PLAN §14](../PLAN.md)
- [research/rust-ecosystem.md](../research/rust-ecosystem.md): git2 / gix
