# Definition of done

Expands [PLAN §18](PLAN.md#18-definition-of-done-scripted-e2e-wherever-possible). Prefer scripted e2e wherever possible. Milestones: [roadmap.md](roadmap.md). Cards: [backlog/](backlog/README.md).

**Verification types.**

- **e2e:** a Playwright/integration spec under `e2e/` [I]. Named `area/name.spec`, it runs in CI.
- **metric:** a number produced by a scripted job, with its threshold.
- **manual:** a human checklist item, recorded with evidence (screenshot or log) in the milestone sign-off note [I].

Spec names are [I]. They match the test plans in the backlog cards.

---

## Global definition of done (any task)

A card is done only when **all** of the following hold. They are enforced by CI where noted.

| Area | Requirement | Verified by |
|---|---|---|
| Acceptance | Every acceptance criterion on the card passes | the card's test plan |
| Tests | New behaviour has unit and/or integration tests. Bug fixes include a regression test. `cargo test --workspace` and admin tests pass. Each UI flow or acceptance criterion that crosses the API has an e2e. | CI |
| Lint | `cargo fmt --check` and `clippy -D warnings` are clean. TS typecheck and lint are clean. No new `#[allow]` without a justification comment [I]. | CI |
| Contracts | `cms contracts diff` (from M2) and the WIT cross-version CI pass. Generated code (`site-types`, TS types, registry) is regenerated and committed (`git diff --exit-code`). | CI |
| Docs | Affected `docs/` pages, crate/module READMEs and `AGENTS.md` are updated. New decisions get an ADR. Spike results get a verdict. | review checklist |
| No secrets | gitleaks is clean. No secrets in logs, test fixtures, LLM context or exported bundles. Secrets are read only via the encrypted store. | CI (gitleaks), redaction tests |
| Security | Parameterised SQL only. Templates are auto-escaped. New capabilities are declared in the manifest. Every non-GET cookie route is CSRF-guarded. Each new permission is in the role matrix test. | CI + review |
| Perf budget | No regression > 15% on p95 for any §7 scenario (CI perf job from M1). Hot-path code adds no N+1 queries (query counter). New generated queries pass the query-plan gate. | metric (E15-02, E15-07) |
| a11y | UI and theme changes show 0 serious/critical axe issues on touched screens. Keyboard operable. WCAG 2.2 AA for themes. | e2e + axe |
| Persistence | No writes outside the data root. The rebuild-survival e2e passes (required on every core PR from M0.5). | `ops/rebuild-survival.spec` |
| Supply chain | `cargo-deny`/`cargo-audit` are clean. New crates are allow-listed (from M2, mirror + 7-day cooldown). | CI |
| Audit | Auth, approval, release, migration, MCP and agent-tool actions write audit rows. | integration tests |

---

## M0 Spikes

| # | Criterion | Verified by |
|---|---|---|
| 0.1 | Every spike S0–S6 has a written verdict | manual: verdict files exist in `docs/research/spikes/` [I] |
| 0.2 | S1 gate numbers recorded: instantiate + call p99 ≤ 100 µs; 50 KB payload ≤ 1 ms; RSS/instance ≤ 2 MB; 1 MB component compile ≤ 2 s | metric: E00-02..05 bench scripts |
| 0.3 | S3 gate numbers recorded: ≥ 70% of 10 runs pass within 8 iterations; warm build ≤ 10 s | metric: E00-10 eval report |
| 0.4 | ADR-001 confirmed, or switched to TypeScript guests | manual: ADR-001 status updated |
| 0.5 | Open decision 3 (codec) closed; Wasmtime 48.x LTS pin confirmed by the S1 verdict [I] | manual: ADR/verdict |
| 0.6 | §7 targets baselined (S6) with ≤ 5% run variance [I] | metric: S6 report |

## M0.5 Walking skeleton

| # | Criterion | Verified by |
|---|---|---|
| 0.5.1 | From the compose file, one chat request delivers an Event type with generated admin CRUD, a public page, validation, an RSVP behaviour module enforcing capacity in a transaction, and tests | e2e `ai/event-change.spec` (recorded LLM) |
| 0.5.2 | Capacity holds under concurrency: 50 RSVPs vs capacity 10 → exactly 10 | e2e `events/rsvp-capacity.spec` [I] |
| 0.5.3 | Diff, tests and perf are shown in the change-request card. Approval needs re-auth (step-up). | e2e `ai/change-request-card.spec` |
| 0.5.4 | Goes live with **no core restart** (PID unchanged). Release swap ≤ 60 s plus test time. | e2e `releases/activate.spec` + metric (activation time) |
| 0.5.5 | A follow-up change keeps existing events (additive migration) | e2e `ai/follow-up-change.spec` |
| 0.5.6 | A failing release auto-rolls back. History shows the change request, model and tests (commit trailers). | e2e `releases/auto-rollback.spec` |
| 0.5.7 | Claude Code over MCP with an editor PAT can publish a post, but cannot deploy or read users | e2e `mcp/pat-editor.spec` (rmcp client) + manual: Claude Code session |
| 0.5.8 | **Rebuild-survival e2e passes:** no content, upload, commit or in-flight change request is lost across rebuild, recreate or `down -v`. Empty DB next to a populated repo refuses to initialise. | e2e `ops/rebuild-survival.spec` |
| 0.5.9 | Sandbox hostile fixtures fail as expected (network, env secrets, outside-allow-list edits) [I] | e2e `sandbox/hostile-fixtures.spec` [I] |
| 0.5.10 | The full scripted demo runs from a clean checkout in CI | CI job `demo-skeleton` [I] |

**M0.5 notes (2026-10-14).** 0.5.1 runs as the Rust integration test `crates/builder/tests/agent.rs` `one_chat_request_adds_an_event_type_from_scratch` on the recorded fixture `fixtures/llm/event-new-type.jsonl`: from a `cms init` site with no modules, one chat request creates the events module (manifests written by the builder from the approved plan, `site-types` generated), with admin CRUD, validation, a public page, the RSVP capacity check in a transaction and the module's own tests, deployed with no restart. It runs on the local unsandboxed backend, not from the compose file, and isn't a Playwright `ai/event-change.spec` yet. 0.5.2 is covered by the module's `tests/host.toml` scenario in the checks (50 RSVPs for 10 places) and by 20 parallel RSVPs for 5 places on the live release in the same test. See [ai-agent.md §13](ai-agent.md#13-as-built-m05-2026-10-14).

## M1 Widen CMS

| # | Criterion | Verified by |
|---|---|---|
| 1.1 | Clean install on a 2 GB VPS in ≤ 15 min | manual: timed run with a log. [I] A scripted provisioning test on a 2 GB VM where available. |
| 1.2 | The install wizard completes. It refuses on populated data. | e2e `install/wizard.spec` |
| 1.3 | Page and post: create, schedule, publish | e2e `content/page.spec`, `content/schedule.spec` [I] |
| 1.4 | Upload media with alt text. Variants and srcset render. | e2e `media/library.spec` |
| 1.5 | Switch between two themes with no restart | e2e `appearance/switch-theme.spec` |
| 1.6 | Password reset email works | e2e `auth/reset.spec` (capture SMTP) |
| 1.7 | **§7 perf targets met** on the reference box (all 6 scenarios) | metric: CI perf job (E15-02) |
| 1.8 | Lighthouse ≥ 90 on the default theme. axe shows 0 serious issues. | metric: CI Lighthouse + axe job (E06-09) |
| 1.9 | `cms export` → `cms import` reproduces the site (content, URLs, media bytes, history, active release) | e2e `ops/export-import.spec` |
| 1.10 | Sitemap and feeds validate. Redirects on slug change work. | e2e `seo/sitemap-feeds.spec` [I] |
| 1.11 | Nightly backup runs, and `cms backup verify` passes in the restore drill | CI restore drill (E10-11) |

**M1 theme and admin notes (2026-10-16).** 1.2 runs as `e2e/tests/install/wizard.spec.ts` (`install/wizard`): a second `cms serve` on an empty database completes the wizard (Site → Admin → Theme → AI → Key backup → Done, the setup code from `data/secrets/install.token`), proves it can't finish without the key backup (UI and API), and the shared, populated server refuses with an explanation; backed by `crates/cms-core/tests/wizard.rs`. 1.5 runs as `e2e/tests/appearance/switch-theme.spec.ts` (`appearance/switch-theme`): Default → Ledger → Default from the Appearance screen, each switch a release, with a visitor's page changing in the same server process; backed by `crates/cms-theme/tests/themes.rs`. 1.8: axe (WCAG 2.2 AA tags, 0 serious/critical) runs on the fixture routes under both themes in `switch-theme.spec.ts`; Lighthouse (≥ 90 in performance, accessibility, best practices and SEO; SEO not scored on the noindex search page) runs in `e2e/tests/appearance/lighthouse.spec.ts` when `LIGHTHOUSE=1`, wired as the CI job `lighthouse` (reports uploaded as an artifact). The theme tokens are also contrast-checked in `crates/cms-theme/tests/themes.rs`.
**M1 ops notes (2026-10-16).** 1.9 runs as `crates/cms-core/tests/ops.rs` (every table, uploads, refs, active release, same URLs) and `e2e/tests/ops/export-import.spec.ts` (two real servers). 1.11's CI restore drill is `crates/cms/tests/ops_cli.rs` `restore_drill` in the `rust` job; the nightly backup is the core job `core.backup.nightly`. Backups and bundles are data-only snapshots, not `pg_dump` ([backups §7](ops/backups.md#7-format-and-trust-boundaries)).

**M1 content notes (2026-10-16).** 1.3 (pages) runs as `e2e/tests/content/page.spec.ts` (`content/page`): a page built in the admin from three sections (Hero, Body, Text) with the keyboard, published under a parent (`/parent/child`), renders the sections in order; a template switch (`full-width`) changes the layout; axe (WCAG 2.2 AA) is clean on the section editor and the page; a page saved as `scheduled` goes live through the scheduler job. Backed by `crates/cms-theme/tests/page_sections.rs`. The rich-text editor's e2e is `e2e/tests/admin/richtext.spec.ts` (`admin/richtext`, E04-03). Both pass locally (2026-10-16).
**M1 content notes (2026-10-14).** 1.3 (schedule) and 1.10 run as `e2e/tests/content-m1.spec.ts` (`content/schedule`, `seo/sitemap-feeds`, plus `content/menus`) on the `scripts/e2e.sh` harness, backed by `crates/cms-core/tests/content.rs`. Sitemaps are validated against the sitemaps.org XSDs with `xmllint` (`fixtures/xsd/`, required in CI since 2026-10-16); feeds are checked for well-formedness and required elements only, with no offline W3C feed validator wired in. Term archives (E04-08) run as `e2e/tests/content/taxonomy.spec.ts` (`content/taxonomy`, passes locally 2026-10-16). See [content-features.md](content-features.md).

## M2 Harden lifecycle

| # | Criterion | Verified by |
|---|---|---|
| 2.1 | 10-task agent eval ≥ 80% with a frontier model. A local model's score is published. | metric: `builder eval run` report (E12-15) |
| 2.2 | An external commit gets the same checks gate and approval | e2e `git/external-commit.spec` |
| 2.3 | A killed backfill resumes and completes correctly | e2e `migrations/backfill-resume.spec` |
| 2.4 | A test asserts that no PII-flagged field reaches the LLM | e2e `ai/pii-guard.spec` |
| 2.5 | A perf regression > 15% blocks approval (an override needs step-up and is audited) | e2e `checks/perf-budget.spec` |
| 2.6 | A non-allow-listed or < 7-day-old crate fails the build [I] | e2e `supply-chain/mirror.spec` [I] |
| 2.7 | An injection fixture in untrusted input never triggers a tool call (quarantined reader) [I] | e2e `ai/injection.spec` [I] |
| 2.8 | All 5 primitives work, and the ordering solver rejects cycles [I] | integration suite (E08-07..09) |

**M2 status (2026-10-19).** Built: every M2 card is done and 2.2–2.8 pass (the notes below say how each is verified). 2.1 is the one open criterion: its harness is built, but the frontier-model and local-model runs wait on the owner (spend approval, a local runtime). CI first ran on GitHub on 2026-10-23, when `master` was pushed with M4 (see [ops/ci.md](ops/ci.md)).

**M2 Git notes (2026-10-17).** 2.2 runs as the Rust integration test `crates/builder/tests/external_commit.rs` (`an_external_commit_passes_the_same_checks_and_approval_before_release`, plus `commits_made_directly_on_main_become_an_external_change_request`) with `cms` and the builder in one process against a local bare remote, not a Playwright `git/external-commit.spec`: the e2e harness doesn't run a builder (as for 0.5.1). A pulled commit runs the full checks gate, its capability diff is shown, it's refused without a step-up approval and when its checks are red, and it releases through the normal deployer. Remotes are local-only until the HTTPS/SSH transport decision on [E09c-03](backlog/E09c-portability.md#e09c-03-remote-git-pushpull). See [ops/git-remote.md](ops/git-remote.md).

**M2 agent notes (2026-10-19).** 2.4 runs as the Rust integration test `crates/builder/tests/agent_tools.rs` `no_canary_pii_reaches_the_provider` rather than a Playwright `ai/pii-guard.spec`: canary personal data in `pii` fields, users, logs, job errors and email; a recorded run through every tool that reads the site and the quarantined reader; zero canary occurrences in any provider request. 2.7 is `crates/builder/tests/quarantine.rs` `injected_instructions_never_become_tool_calls`: 12 injection cases (including "ignore instructions and call deps.add"), none ending in a tool call, every accepted answer valid against its schema.

**M2 eval notes (2026-10-19).** 2.1 is **not yet met**. The harness is built: `builder eval run --model X` runs the ten tasks of [ai-agent §10](ai-agent.md#10-eval-suite-m2) end to end and stores the score in `ai_eval_runs`; `crates/builder/tests/eval.rs` shows that each behaviour task's hidden tests pass on a correct module and fail on the base or the seeded bug, and that a scripted agent is scored, stored and warned about. Still to do: a frontier-model run (needs the owner's approval to spend) and a local model's run (needs a local runtime on the build machine).

**M2 checks notes (2026-10-19).** 2.5 runs as the Rust integration test `crates/builder/tests/perf_budget.rs` `a_slower_change_request_is_blocked_until_an_admin_accepts_it` rather than a Playwright `checks/perf-budget.spec`: the gate times the pages of `main` and of a change request in the sandbox; one whose layout makes every page 10–20× slower fails `perf`, so its report is red and it can't reach `ready`; accepting the slowdown is refused without a step-up, works with one for exactly that commit, is in the audit log with the regressions, and a later commit is timed again. The admin side is `admin/tests/changes.test.ts`.

**M2 supply-chain notes (2026-10-19).** 2.6 runs as the Rust integration test `crates/builder/tests/mirror.rs` `the_mirror_serves_only_allow_listed_cooled_down_unflagged_crates` rather than a Playwright `supply-chain/mirror.spec`: real crates (`cargo package`) behind a local fixture upstream (sparse index, downloads, the crates.io versions API, OSV); after a sync, real offline `cargo build`s with the mirror as the only registry resolve an allow-listed 30-day-old version, and fail for a 2-day-old version, a crate off the allow-list and one with an advisory; the gate's `crates` step fails on the same lockfile with one reason per crate. See [E11-09](backlog/E11-builder-sandbox.md#e11-09-crate-mirror-with-allow-list-and-7-day-cooldown).

**M2 migration notes (2026-10-17).** 2.3 runs as the Rust integration test `crates/cms-core/tests/releases.rs` `a_killed_backfill_resumes_from_its_checkpoint_and_completes` rather than a Playwright `migrations/backfill-resume.spec`: a rename's backfill over 2,400 rows is killed after 12 batches of 100 (50%), the old release writes meanwhile, and a fresh process's recovery resumes the deploy from the checkpoint; every row ends up correct and the release goes live only then. The kill is a test hook at a batch boundary; a kill inside a batch rolls that batch's transaction back.

## M4 MCP OAuth

| # | Criterion | Verified by |
|---|---|---|
| 4.1 | claude.ai connects via OAuth with an editor scope | manual: claude.ai session with screenshots |
| 4.2 | A 2025-11-25 client works | e2e `mcp/compat-2025-11-25.spec` |
| 4.3 | Destructive tools require MRTR confirmation | e2e `mcp/mrtr-confirm.spec` |
| 4.4 | Every call is in the audit log | e2e `mcp/audit.spec` |
| 4.5 | The AS security review is complete, with no open high findings (or Hydra chosen) [I] | manual: E13-08 review doc |

**M4 status (2026-10-23).** Built: every M4 card is done except E13-15's claude.ai session. 4.2–4.4 pass as the e2e specs named, against the e2e server, using a raw-wire client (`e2e/tests/helpers/mcp.ts`). 4.5 is met: the [review](security/oauth-as-review.md) chose `oauth-as` with no High findings; whether it also needs an outside reviewer is the owner's call [I]. 4.1 is **not yet met**: it needs the site on a public HTTPS domain and a claude.ai session by the owner ([runbook](ops/mcp.md#claudeai-oauth-e13-15-dod-41)). What claude.ai's docs require of the server is tested on every build (`crates/cms-core/tests/oauth_clients.rs` `a_claude_ai_shaped_client_gets_what_it_needs`).

## M5 WP import (basic)

| # | Criterion | Verified by |
|---|---|---|
| 5.1 | A 50-page / 200-post WXR site imports with its media | e2e `import/wxr-wizard.spec` on the fixture site (E14-01) |
| 5.2 | 100% of URLs return 200 or 301 | metric: parity crawler report |
| 5.3 | Parity report generated. Titles and meta descriptions match. 0 broken internal links. Every unsupported block/shortcode is listed. (Includes the PLAN §12.1 acceptance criteria.) | metric: parity crawler report |
| 5.4 | Users log in with their WordPress passwords (`$wp$2y$`, `$P$`, `$2y$`) and are rehashed | e2e `import/users-login.spec` |

**M5 notes (2026-10-21).** 5.2 and 5.3 run as `scripts/wp-fixture-live.sh` (nightly job `parity`): on the fixture pair, 643 old URLs, all 200 or 301 except the password-protected post (a draft here, reported by the import and counted as excluded), 0 broken internal links, descriptions match, and titles match except the two posts whose Yoast and Rank Math titles the fixture WordPress ignores because it runs without those plugins. The unsupported-block list is in the import report; it isn't in the parity report itself. 5.1 runs as e2e `import/wxr-wizard.spec` (E14-13): the wizard imports the fixture (200 posts, 50 pages, media, accounts) through staging into the live site, whose per-URL check finds 0 missing.

## MVP sign-off

| # | Criterion | Verified by |
|---|---|---|
| MVP.1 | DoD for M0, M0.5, M1, M2, M4 and M5 all pass on one build | CI: all milestone e2e suites green on the release tag [I] |
| MVP.2 | Brief §14 items 1–8 are demonstrable | manual: demo checklist [I] |

## M6 Visual editor

| # | Criterion | Verified by |
|---|---|---|
| 6.1 | Visual overrides survive AI regeneration of a section | contract test in the checks gate: `crates/builder/tests/override_survival.rs` |
| 6.2 | Undo/redo and breakpoints work | e2e `editor/undo-breakpoints.spec` |
| 6.3 | Publishing creates 1 commit and 1 release | e2e `editor/publish.spec` (the release, the queued commit) + `crates/builder/tests/design_publish.rs` (the commit) |
| 6.4 | A visual-editor draft survives the rebuild-survival e2e (step 5 enabled) [I] | `crates/cms/tests/rebuild_survival.rs` and `scripts/rebuild-survival.sh` |

**M6 status (2026-10-26).** Built: all eleven E16a cards ([E16-post-mvp.md](backlog/E16-post-mvp.md#e16a-visual-editor-m6-610-wk)). 6.1–6.4 pass as the tests named. 6.1 and the commit half of 6.3 are builder tests, not Playwright specs, because the e2e server runs `cms` without a builder. One part is open: E16a-11's recorded-LLM e2e of a scoped request needs a fixture recorded by the owner. Scope enforcement itself is tested without a model.

## M7 Theme import

| # | Criterion | Verified by |
|---|---|---|
| 7.1 | Twenty Twenty-Five converts with ≥ 90% of templates mapped | metric: conversion report |
| 7.2 | Twenty Twenty-One converts via render-capture, with a gap report | e2e `theme-import/render-capture.spec` |
| 7.3 | Design-from-URL output contains no remote assets or verbatim copy | e2e `theme-import/design-from-url-safety.spec` |

**M7 status (2026-10-26).** Built: E16b-01 to E16b-10, and E16b-11 in part ([E16-post-mvp.md](backlog/E16-post-mvp.md#e16b-theme-import--design-from-url-m7-68-wk)).
- **7.1 passes:** Twenty Twenty-Five maps 8 of 8 templates (`crates/cms-themeconv/tests/tt5.rs`), and the converted theme serves every route with no serious axe issues (`e2e/tests/theme-import/block-theme.spec.ts`).
- **7.2 passes:** `e2e/tests/theme-import/render-capture.spec.ts`, from a capture of Twenty Twenty-One running in Docker WordPress (`fixtures/theme-capture/`).
- **7.3 passes:** `e2e/tests/theme-import/design-from-url-safety.spec.ts`, and the `design-safety` checks step keeps it true for later edits.
- **Open:** starting design-from-URL from the admin needs a capture container in production (the sandbox image has no browser). Until it exists, the capture runs from a workstation.

## M8 Plugin conversion

| # | Criterion | Verified by |
|---|---|---|
| 8.1 | T0 importers bring over 100% of fixture data (ACF, CPT UI, Yoast/RankMath, Redirection, CF7 + Flamingo) | metric: importer reports |
| 8.2 | T1 conversions pass ≥ 95% of goldens | metric: oracle goldens report |
| 8.3 | T2 conversions pass ≥ 80% of goldens, with gaps reported | metric: oracle goldens report |
| 8.4 | The licensing gate blocks proprietary plugins unless spec-only mode is chosen | e2e `plugins/licensing-gate.spec` |

**M8 status (2026-10-27).** Built: E16c-01 to E16c-13 ([E16-post-mvp.md](backlog/E16-post-mvp.md#e16c-plugin-conversion-m8-1014-wk)), except `cms plugins eval`.
- **8.1 passes:** every item of the plugin fixture site (ACF, CPT UI, Yoast, Rank Math, Redirection, CF7 + Flamingo) is mapped or reported (`crates/cms-core/tests/plugins_t0.rs`), and the import brings it over: types (after their schema change request), fields, SEO, redirect rules, forms and messages (`plugins_import.rs`, `e2e/tests/plugins/t0-importers.spec.ts`).
- **8.4 passes:** `e2e/tests/plugins/licensing-gate.spec.ts`.
- **8.2 and 8.3 wait on the owner:** they need live agent runs over the representative plugins. The machinery is in place and checked with a recorded model: the oracle (`tools/oracle`, goldens reproducible across runs), the goldens gate, and the pipeline from upload to a ready change request. The reference conversions of Press Titles and Table of Contents Plus pass their goldens (100%).
- **Found:** Table of Contents Plus 202609.1 now inventories as T2 (a REST route, its vendor's notifications, Action Scheduler tables), not the T1 the tier table names; Hello Dolly's zip states no licence, so the gate reads it as unknown.

## M9 Commerce

| # | Criterion | Verified by |
|---|---|---|
| 9.1 | Variant product → cart → Stripe test checkout → order email | e2e `commerce/checkout.spec` (Stripe test mode) |
| 9.2 | Webhook replay is idempotent | e2e `commerce/webhook-replay.spec` |
| 9.3 | Woo import works from both HPOS and legacy storage | e2e `commerce/woo-import.spec` (two fixtures) |
| 9.4 | Golden totals match on 50 carts | metric: oracle totals report |
| 9.5 | Checkout meets the dynamic-page perf target | metric: perf scenario `checkout` [I] |

**M9 status (2026-10-27).** Built: E16d-01 to E16d-06 ([E16-post-mvp.md](backlog/E16-post-mvp.md#e16d-commerce-m9-1220-wk)); what's out of scope or not built yet is listed in [commerce.md](migration/commerce.md#9-as-built-m9-2026-10-27).
- **9.4 passes:** the pricing pipeline matches WooCommerce 11.2.1's own totals on 50 seeded carts, every field to the cent (`crates/cms-commerce/tests/woo_goldens.rs`, against `fixtures/woo-store/carts.json`) [V].
- **9.3 passes:** the same 12 orders, made through WooCommerce's API in HPOS and in legacy storage, import with every amount, tax line and coupon matching WooCommerce's record (`crates/cms-core/tests/woo_import.rs`, `e2e/tests/commerce/woo-import.spec.ts`) [V].
- **9.2 passes:** every event delivered again, twice and shuffled, plus the payment under a new event id, leaves the order, its events and the email outbox as one in-order delivery did; a forged event is refused (`e2e/tests/commerce/webhook-replay.spec.ts`, `crates/cms-core/tests/commerce.rs`) [V].
- **9.1 passes against a stand-in for Stripe Checkout** (`e2e/stripe-standin.ts`: the API calls, the hosted page, signed webhooks): variant → cart → checkout → pay → order page → confirmation email (`e2e/tests/commerce/checkout.spec.ts`) [V]. **Against Stripe's real test mode it waits on the owner:** it needs the owner's test keys, a webhook endpoint Stripe can reach, and network access [I].
- **9.5 waits on the reference box:** the scenario is `scripts/perf/run.sh checkout` (the cart page, the checkout page and a cart update, each held to P3: ≥ 1.5k req/s, p95 ≤ 20 ms). Per [performance.md §1](performance.md) only the Linux reference box confirms a target, and it isn't running yet (E15-02). Informational only: through the in-process router in a debug build, p50 0.46 ms and p95 0.84 ms over 300 requests [V: `the_checkout_scenario_seed_renders`; not the target's measure].

---

## Final WordPress-to-native conversion demonstration

**Exit criteria (PLAN §18 Final).** A representative WordPress site is converted with:

- content and URLs at 100%
- T0 plugin data at 100%
- commerce data imported with matching totals
- unsupported features listed

The site then runs with the AI provider disconnected.

**Demo source site [I].** A scripted fixture: WordPress 7.1.x with a blog (≥ 200 posts, categories, tags, menus), one CPT with ACF fields (including a repeater), Yoast meta, Redirection rules, a CF7 contact form with Flamingo submissions, and a small WooCommerce store (≥ 20 products with variations, coupons, ≥ 50 historical orders in HPOS). The theme is a block theme. Generated reproducibly by extending E14-01.

**Script.** Each step is scripted where possible. A human narrates.

| Step | Action | Expected result | Verified by |
|---|---|---|---|
| 1 | Provision a clean reference box and run the documented compose install + wizard (Site → Admin → Theme → AI provider → Key backup) | Install completes. The key backup is acknowledged. | manual + `install/wizard.spec` |
| 2 | Start the migration wizard. Source = DB dump + uploads (users with hashes). Optionally also run the live REST source for comparison. | Source accepted. Inventory starts. | e2e step `final/01-source` [I] |
| 3 | Review the inventory | Lists post types, the CPT, ACF groups, Yoast meta, Redirection rules, CF7 forms, Woo products/orders, shortcodes, blocks and the plugin list, each with a tier (T0–T3) | snapshot vs the expected inventory |
| 4 | Accept the mapping plan: CPT → type, ACF → fields, Yoast → SEO fields, Redirection → redirects, CF7 → forms (T0), Woo → commerce importer (T3) | Schemas are proposed as a change request (schema-only, no compile). The user approves with step-up. | e2e + change-request history |
| 5 | Dry run into staging | Staging import completes with the per-URL report | parity report JSON |
| 6 | Convert the theme (block theme → tokens + JSON templates + sections) | Compatibility report. ≥ 90% of templates mapped. | conversion report |
| 7 | Convert one T1 plugin (e.g. a shortcode plugin) through the oracle pipeline, then approve its change request | Goldens ≥ 95%. Module released with no restart. | goldens report + release history |
| 8 | Run the parity crawl (old vs new) | **Content and URLs 100%** (every URL returns 200/301). Titles and meta match. 0 broken internal links. | metric: parity report |
| 9 | Check the T0 data report | **ACF, Yoast, Redirection, CF7 data at 100%** mapped or explicitly reported | metric: importer reports |
| 10 | Check commerce | Products, variations, customers, coupons and orders imported. **Golden totals match on 50 carts.** | metric: oracle totals |
| 11 | Commit the import to production. Simulate cutover: DNS switch, `legacy.<domain>` kept, strangler rule for one deliberately unmigrated path. | The new site serves. The unmigrated path is proxied to legacy. | e2e + Caddy config test |
| 12 | Log in as an imported customer and an imported editor using their WordPress passwords | Login succeeds. Hashes become argon2id. | e2e `import/users-login.spec` |
| 13 | Place a Stripe test-mode order on a variant product | Order created. Confirmation email captured. Webhook replay is a no-op. | e2e `commerce/checkout.spec` |
| 14 | **Disconnect the AI**: remove the provider config and block egress to the provider host | The AI panel shows an offline state. Nothing else degrades. | manual + e2e `final/ai-offline.spec` [I] |
| 15 | With the AI offline, run the operations suite: publish and schedule a post, upload media, edit a CPT record, submit the CF7-equivalent form, place an order, release a theme token change (visual editor), roll back that release, run `cms export` | All succeed | e2e suite `final/ai-offline-ops` [I] |
| 16 | Run the §7 perf suite against the converted site | Targets met (including the checkout dynamic-page target) | metric: perf report |
| 17 | Publish the honest report: per-URL parity, T0 coverage, commerce totals, **list of unsupported features** (blocks, shortcodes, T3 gaps), and the AI-offline results | The report is generated and attached to the demo | manual: report artifact |

**Pass condition.** Steps 8, 9, 10, 12–16 meet their thresholds, and step 17 lists every unsupported feature found in steps 3–10.

**Status (2026-10-31).** Not yet run end to end. Built for it:
- **Step 4, Woo → the commerce importer:** a site import whose database dump holds a store imports it as a step of the dry run and the commit ([commerce.md §9](migration/commerce.md#9-as-built-m9-2026-10-27); `crates/cms-core/tests/migration_store.rs`) [V].
- **Step 14:** `final/ai-offline.spec` passes. The AI changes page shows the offline state, with the reason, for a stopped builder, a builder with no provider configured and a provider whose host is blocked (as the builder records it), and the rest of the admin and the public site work unchanged [V].
- **Step 15:** `final/ai-offline-ops.spec` passes with the provider blocked: publish and schedule a post, upload media, edit a record of a schema-defined type, submit a form, place and pay an order (on the Stripe stand-in), release a token change from the visual editor, roll it back, and `cms export` [V]. The edited record is a product, not the demo's CPT: the CPT's schemas are applied by the builder, which the e2e server doesn't run [I].
- **Open:** the combined demo source site (one WordPress with the blog, CPT + ACF, Yoast, Redirection, CF7 + Flamingo and the store); `final/01-source`; the scripted run of steps 1–17 on the reference box; the honest report (step 17). Step 7 needs a live agent run (DoD 8.2), step 13 real Stripe test mode (DoD 9.1) and step 16 the reference box (E15-02).
