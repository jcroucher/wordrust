# Contributing to wordrust

Thanks for your interest. wordrust is a **developer preview** maintained by one person, so the process is light, and replies may take a while.

## Issues

Bug reports, install problems and feedback are the most useful contributions right now. Please include your OS, how you ran wordrust (`scripts/dev.sh` or Docker Compose), the commit you're on, and the steps to reproduce the problem. Security problems go through [`SECURITY.md`](SECURITY.md), not public issues.

## Pull requests

**Open an issue before starting anything larger than a small fix,** so we can agree on the approach first. Some decisions are fixed and won't be re-argued in a PR (see "Fixed decisions" in [`AGENTS.md`](AGENTS.md)); if you think one is wrong, propose an ADR in [`docs/adr/`](docs/adr/README.md).

Every change needs:

- tests (Rust, admin Vitest, or Playwright, whichever fits);
- passing `cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace` and, for admin changes, `cd admin && npm test && npm run typecheck`;
- to stay within the performance budgets in [`docs/performance.md`](docs/performance.md) and meet WCAG 2.2 AA for UI;
- no secrets, user data, uploads or anything from `data/`.

How to build and run the tests: [README → Development and tests](README.md#development-and-tests).

## Licence of contributions

There's no CLA and no sign-off to add. A contribution is licensed under the licence of the files it changes: [Apache-2.0](LICENSE) for almost everything, GPL-2.0-or-later for `crates/cms-wp` and the other folders listed in [`NOTICE`](NOTICE).

## AI-assisted contributions

Contributions written with AI coding agents are welcome; [`AGENTS.md`](AGENTS.md) is written for them. You are responsible for what you submit: read and test it before opening a PR.
