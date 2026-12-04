# E07 Admin UI

- **Goal.** A Vue admin shell with schema-generated CRUD, settings, health/logs, and the change-request and release UIs (PLAN §13).
- **Milestones.**
  - M0.5: shell, generated CRUD, change-request card, releases timeline.
  - M1: settings, health/logs, install wizard, updates UI.
  - M2: Developer pages (contracts, performance).
- **Dependencies.**
  - E01-04
  - E03-06 (TS types, M1; the skeleton reads runtime schema JSON)
  - E02 (auth)
  - E10/E11/E12 APIs for the change-request and release UIs
- **Effort.** 4–5 wk (PLAN §16). Task sum 17.5–20 d (≈ 3.5–4 wk).

---

### E07-01 Admin shell, auth flow, routing [SK]
**Description:** Login page. Left nav (Dashboard, Content per type, Media, Menus, Appearance, Modules, Users, Settings, Developer). Persistent right-hand AI panel placeholder. The nav is generated from the registry and module manifests (`admin.nav`).
**Acceptance criteria:**
- Login → dashboard.
- A new object type appears in the nav after a release, with no admin rebuild.
- Keyboard navigation works.
**Test plan:** Playwright `admin/shell.spec` + axe.
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** —

### E07-02 Generated list view [SK]
**Description:** List screen from the schema: columns, sorting, filters (by indexed fields, status, terms), search, cursor pagination, bulk actions.
**Acceptance criteria:**
- The Event list shows `title` and `starts_at`, filters by status, and paginates through 1k events.
**Test plan:** Playwright with the seeded fixture.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —

### E07-03 Generated edit form [SK]
**Description:** Edit screen from the schema and field metadata: widgets per type (text, slug, datetime, ref picker, terms, richtext, json, media), declarative-rule validation client-side and server-side, optimistic-lock conflict UI.
**Acceptance criteria:**
- Every PLAN §6.1 field type renders and saves.
- A server 422 maps to field errors.
- A 409 shows a reload/merge prompt.
**Test plan:** Playwright `admin/edit-form.spec` over a fixture type with every field type.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —

### E07-04 Command actions in admin [M1]
**Description:** Commands from the registry render as permissioned actions on list and edit screens, with forms generated from their input schema.
**Acceptance criteria:**
- `events.rsvp@1` appears as an action.
- A user without permission doesn't see it, and the API also refuses it.
**Test plan:** Playwright + an API test.
**Priority:** P1 · **Effort:** 1 d · **Milestone:** M1
**Deferred from the skeleton** (PLAN open decision 6, resolved 2026-10-13): the RSVP command is exercised through its generated REST endpoint and the public section.
**Assumptions:** —

**Status:** done 2026-10-14. [V] Manifests can give a command a `label` and input `fields` (extension-api §5.2), validated at registry build and carried into `registry.json` (`label`, `input_fields`, only when declared, so existing registries are unchanged) and into the MCP tool's input schema. [V] `GET /api/v1/commands?type=<id>` lists the commands the caller's role passes, with their forms and the screens they belong on (the target of each `ref` field, else the owning module's types); `POST /api/v1/commands/{name}` refuses the rest as before (`crates/cms-core/tests/admin_commands.rs`: author sees `events.rsvp@1` only, editor also an `events.manage` command, admin everything; the author's POST to the hidden one is 403). [V] The admin's `CommandActions` panel sits on list and edit screens: one disclosure button per action, a generated form (ref pickers, enum selects, number/date/email inputs, help text, client-side required check), the edit screen's item prefilled and fixed, an `Idempotency-Key` per run, `window.confirm` for destructive commands, module errors (422) shown in an alert and announced (`admin/tests/commands.test.ts`, axe clean). The example events module declares `events.rsvp@1` as "RSVP" with an `event_id` ref to `events.event`. Not done: no Playwright spec yet (Vitest + API test only); the builder's plan schema doesn't let the agent declare `label`/`fields` for new commands yet; per-permission-set filtering waits on named permission sets (today a named permission means editor, as for every command).

### E07-05 AI chat panel [SK]
**Description:** A right-hand panel: chat thread, streaming responses, intake questions, "Approve plan" inline. Bound to E12 change-request APIs.
**Acceptance criteria:**
- A prompt streams a response.
- A plan card appears with an [Approve plan] button.
- Reload restores the thread.
**Test plan:** Playwright with the recorded-LLM fixture.
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** —

### E07-06 Change-request card [SK]
**Description:** Per PLAN §13:
- plan, impact, capability diff, "compile needed?" badge, cost estimate
- live steps and checks
- responsive preview iframe
- diff grouped by module with a plain-language summary per hunk
- test and perf report; migration badge
- [Request changes] / [Approve & deploy] with step-up
**Acceptance criteria:**
- Every element listed is present for the recorded Event change request.
- Approve without step-up prompts for re-auth.
- Capability additions are visually highlighted.
**Test plan:** Playwright `ai/change-request-card.spec` (recorded LLM).
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —

### E07-07 Releases timeline [SK]
**Description:** Commits with change request, author/agent, model, tests, perf and deploy status. [Revert] creates a new change request; [Roll back release] repoints. A banner explains that data isn't rolled back, with a link to backups.
**Acceptance criteria:**
- Rollback repoints the release in ≤ 5 s [I].
- The banner is shown.
- The auto-rollback entry shows its reason.
**Test plan:** Playwright `releases/rollback.spec`.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —

**Status:** done 2026-10-14 (without [Revert], which needs change requests from E12). Timeline with status, change request, approver, modules, failure and rollback reasons (automatic or by whom); the data banner; [Roll back release] asks for the password when step-up has lapsed. Vitest + axe; no Playwright spec yet.

### E07-08 Settings screens
**Description:** Site settings (title, URL, permalinks, registration, timezone, locale), typed per-module settings from manifests, encrypted secret inputs (write-only).
**Acceptance criteria:**
- A secret is never returned by the API after save (only "set" or "unset").
- A module settings form is generated from its schema.
**Test plan:** API + Playwright tests.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 (`cms_core::site_settings`, `GET/PATCH /api/v1/settings`, `PUT /api/v1/settings/modules/{id}`, admin **Settings**). [V] Site settings: title, tagline, time zone, locale, registration (admins; validated; audited). The site URL is shown read-only (it's `CMS_BASE_URL`), with an admin form for the E04-13 domain change flow (old address + step-up, progress table) — the screen the E04-13 status asked for. [V] Permalink settings (the rest of E04-10): per-type patterns, re-routing with 301s, collisions refused ([content-features.md](../content-features.md#redirects-e04-10)). [V] Module settings forms are generated from each manifest's `[settings]` (`text`, `textarea`, `int` with min/max, `bool`, `select`, `url`, `email`, `secret`; other types shown read-only). [V] Secrets are write-only: sealed with `data/secrets/master.key` (ChaCha20 + HMAC-SHA256, bound to the setting name), the API returns only `set: true|false`, never the value (not in `GET /settings`, the PUT response or the audit log), `null` clears; guests get nothing from `settings.get` for a secret. Tests: `crates/cms-core/tests/settings.rs` (3), `secrets.rs` unit tests, `admin/tests/settings.test.ts` (5, axe clean). [I] Time zones are checked by shape (no tz database in core). Not done: a Playwright settings spec (vitest + API tests cover it); per-locale settings; module settings with `richtext`/`media` types.

### E07-09 Install wizard
**Description:** Site → Admin → Theme → AI provider (optional) → Key backup → Done. Forced key-backup acknowledgement. Refuses to run if E09d-03 detects existing data.
**Acceptance criteria:**
- A fresh install completes in the wizard.
- The wizard can't finish without the key-backup step.
- Against populated data it refuses with an explanation.
**Test plan:** e2e `install/wizard.spec` (part of the M1 DoD).
**Priority:** P0 · **Effort:** 1.5–2 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 (`cms_core::wizard`, `GET /api/v1/install`, `POST /api/v1/install/key`, `POST /api/v1/install`, admin `/admin/install`; [persistence.md §4.1](../ops/persistence.md#41-install-identity-check)). [V] Site → Admin → Theme → AI provider (optional) → Key backup → Done; the login page sends a fresh install to the wizard; finishing signs the new admin in and releases the chosen theme. [V] A one-time setup code guards it: generated by `cms serve` at startup on a fresh install (never by a request), written atomically (temp file, fsync, `hard_link` into place; 16 concurrent writers agree, 20 rounds), 0600, logged once, removed on completion; the check fails closed (empty, whitespace, partial or malformed codes and files are refused; tested with an empty and a truncated file). [V] It can't finish without the key-backup step: the server requires the acknowledgement and the fingerprint of the master key on disk. [V] Against populated data (any account, route or media, or a finished wizard) it refuses with an explanation and writes nothing; the install-ID interlock still refuses inconsistent stores before the server starts. Tests: `crates/cms-core/tests/wizard.rs` (2), `admin/tests/install.test.ts` (3, axe clean), e2e `install/wizard.spec.ts` (DoD 1.2; 2 tests, pass locally 2026-10-16 against a second `cms serve` on an empty database). [I] The AI step records the choice and explains where the key goes (`CMS_LLM_*` in the builder's environment); it never takes the key itself. Not done: `cms init` (the site repo) isn't run by the wizard; it stays the compose `site-init` step.

### E07-10 Health, logs and jobs screens
**Description:** Developer → Health (DB, jobs backlog, release, disk under the data root), Logs (redacted, filter by module), and jobs/dead-letter view with retry.
**Acceptance criteria:**
- A dead-lettered job can be retried from the UI.
- Logs show module attribution.
- Secrets are redacted in the log view.
**Test plan:** Playwright + a redaction unit test.
**Priority:** P1 · **Effort:** 1.5 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 (`cms_core::diagnostics`, `GET /api/v1/developer/{health,logs,jobs}`, `POST /api/v1/developer/jobs/{id}/retry`, admin **Health**, **Logs**, **Jobs**). [V] Health: database round trip and pool, job backlog (ready, scheduled, running, dead, oldest wait), the active release vs this process's, theme and module count, free space under the data root (statvfs), with plain-language warnings. [V] A dead-lettered job is retried from the UI (fresh attempts, audited, picked up by the next claim); only dead jobs qualify. [V] Logs: a `tracing` layer keeps this process's last 2 000 events (INFO and up, whatever `RUST_LOG` says) with module attribution from the `module` field, filterable by module, level and text. [V] Secrets are redacted **when captured** (secret-named fields, `password=`/`token=`/`sig=`…, Bearer tokens, `wra1.`/`wrs1.`/`wrk1-` values, provider keys, JWTs, URL credentials, the setup code); job errors are redacted too and payloads never shown. Tests: `diagnostics` unit tests (redaction corpus, the layer), `crates/cms-core/tests/developer.rs` (3), `admin/tests/developer.test.ts` (3), e2e `admin/developer.spec.ts` (passes locally 2026-10-16: a dead job retried from Jobs, its error and the logs redacted, the retry logged against the module). [I] Logs are per process and in memory (a `--role jobs` process has its own; nothing survives a restart; stdout stays the durable log).

### E07-11 Updates UI (notify)
**Description:** Show when a newer core version exists, with release notes and the `cms upgrade` instructions. Notify only; no in-UI upgrade in MVP.
**Acceptance criteria:**
- The update notice appears against a mocked feed.
- No outbound call happens when update checks are disabled.
**Test plan:** Integration test with a mocked feed.
**Priority:** P2 · **Effort:** 0.5–1 d · **Milestone:** M1
**Assumptions:** Release feed format TBD [I].

**Status:** done 2026-10-14 (`cms_core::updates`, `GET /api/v1/updates`, `UpdateNotice` on the dashboard). [I] Feed format decided: a GitHub-style releases list (`tag_name`, `name`, `body`, `html_url`, `published_at`, `draft`, `prerelease`), default `https://api.github.com/repos/jcroucher/wordrust/releases`, overridable with `CMS_UPDATE_FEED`. [V] Admins only; fetched on demand (no background polling) with a 5 s timeout, a 2 MB cap and a 12 h cache; drafts, pre-releases and older versions are dropped; a bad or unreachable feed is reported in `error` and the dashboard says so quietly. `CMS_UPDATE_CHECK=off` (also in `deploy/compose.yml` and `env.example`) returns `enabled: false` without any request. [V] `crates/cms-core/tests/updates.rs` runs a local mock feed that counts hits: the newer release, notes and `cms upgrade` instructions are returned, the second look is served from cache (1 hit), editors get 403, disabled checks make 0 hits, bad and unreachable feeds give an error without failing. `admin/tests/updates.test.ts`: the notice, plain-text notes (a `<script>` in the notes stays text), nothing when up to date or disabled, no request for non-admins, axe clean. Not done: `cms upgrade` itself is M2+ (the notice describes it); no signature check of the feed (it only drives a notice; nothing is downloaded).

### E07-12 Developer → Contracts and Performance pages
**Description:** Render `.cms/registry.json` (contracts, schemas, providers, subscribers, docs) and the perf reports from E15.
**Acceptance criteria:**
- Every registry contract is listed with its providers.
- The perf page shows the latest p95 per scenario.
**Test plan:** Playwright snapshot.
**Priority:** P2 · **Effort:** 1–1.5 d · **Milestone:** M2
**Assumptions:** —
**Status:** done 2026-10-19. [V] Developer → Contracts (`/developer/contracts`) renders the live release's `GET /registry`: every contract with its kind, permission, provider, subscribers (order, fail-closed filters), version (`@major.minor`) and deprecation, filterable by kind, plus the egress hosts. Developer → Performance (`/developer/performance`) shows the perf harness's latest p95 (and p50, p99, req/s, target) per scenario from `data/perf/report.json` (run `scripts/perf/run.sh` with `PERF_OUT` set to the data root's `perf/`; `GET /developer/perf`), and the checks gate's recent `perf` steps per change request (E11-11). Tests: `admin/tests/developer.test.ts` (Vitest with axe, as the other Developer screens: every contract with its provider; the latest p95 per scenario; the empty state) and `crates/cms-core/tests/developer.rs` `perf_shows_the_harness_report_and_the_gates_budgets`. [I] Vitest component tests stand in for the Playwright snapshot.
