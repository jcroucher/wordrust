# E06 Theme engine

- **Goal.** One composition model (ADR-005, PLAN §9): minijinja sections with front-matter schemas and cacheability, JSON templates, tokens → CSS variables, plus a default and a second theme meeting WCAG 2.2 AA.
- **Milestones.**
  - M0.5: env, sections, JSON templates, default theme (minimal).
  - M1: tokens, layouts/snippets, the second theme, a11y, theme switch.
- **Dependencies.**
  - E00-11 prototype
  - E03 (queries)
  - E04-02 (rich text)
  - E10 (themes ship inside releases)
- **Effort.** 3–4 wk (PLAN §16). Task sum 14.5–15.5 d (≈ 2.9–3.1 wk).

---

### E06-01 minijinja environment with limits [SK]
**Description:** A shared env with fuel, a recursion limit, strict undefined and auto-escape. Templates are compiled once per release and cached. Helpers: `url`, `media`, `richtext`, `t` (i18n), `asset` (hashed).
**Acceptance criteria:**
- A runaway template stops on fuel with a 500 page plus a logged error, and the host stays healthy.
- An undefined variable errors in dev and preview [I: and logs in prod].
- Auto-escape is on.
- minijinja features pinned to `fuel`, `json`, `serde`. Fuel is per section render with a 50,000 starting budget ([S4](../research/spikes/s4-render.md)).
**Test plan:** Unit tests. A chaos test with a hostile template.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —

### E06-02 Section files with front-matter schema and cacheability [SK]
**Description:** Each `sections/*.jinja` declares settings, blocks, slots and cacheability (`public`, `per-role`, `per-user`, `none`) in a front-matter block. Parse and validate it at release build. Settings are typed (text, richtext, media, select, color-token, ref).
**Acceptance criteria:**
- An invalid section schema fails the release build with file:line.
- Missing cacheability defaults to `none` and warns [I].
**Test plan:** Fixture sections.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —

### E06-03 Declared queries per section with prefetch [SK]
**Description:** Sections declare named queries (`events.upcoming@1`, `content.latest`). Core prefetches them once per request (basic batching; full dataloader in E03-14).
**Acceptance criteria:**
- A page with 3 sections using 2 distinct queries runs exactly 2 queries.
- A section can't run undeclared queries.
- Queries are deduplicated on name plus canonical arguments (sorted keys), as in [S4](../research/spikes/s4-render.md).
- Rich-text values in the section context are cached HTML strings (E04-02), not Tiptap AST ([S6](../research/spikes/s6-perf.md)).
**Test plan:** Integration test with a query counter.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —

### E06-04 JSON templates and the template resolver [SK]
**Description:** `templates/*.json` = an ordered section list per template (index, single-<type>, archive-<type>, page, 404). Resolution order is per type, then a fallback [I]. Page-level section lists (from `core.page`) override template sections.
**Acceptance criteria:**
- Events use `single-events.event.json` if it exists, otherwise `single.json`.
- A missing template fails the release build.
**Test plan:** Resolver unit tests.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —

### E06-05 Default theme, skeleton version [SK]
**Description:** `themes/default` with header, footer, article single/list, a generic object single/list, 404. Semantic HTML.
**Acceptance criteria:**
- Article and Event pages render.
- axe shows 0 serious issues on the fixture pages.
**Test plan:** Playwright + axe on the fixture routes.
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** Polished in E06-09.

### E06-06 Tokens → CSS variables
**Description:** `tokens.json` (colour, type, spacing, radii, breakpoints) compiles to `:root` CSS variables in a hashed stylesheet. Token references are allowed in section settings.
**Acceptance criteria:**
- A token change updates the CSS and the hash in the next release.
- Unknown token references fail the build.
**Test plan:** Snapshot of the generated CSS.
**Priority:** P0 · **Effort:** 1 d · **Milestone:** M1
**Assumptions:** The `theme.json` → tokens mapping lives in M7.

**Status:** done 2026-10-16 ([module-theme-formats.md §4.2](../module-theme-formats.md#42-tokensjson)). [V] `tokens.json` compiles with colour utilities, the focal-point classes and `assets/theme.css` into one stylesheet at `/_theme/theme.<sha256-16>.css` (immutable caching) instead of an inline `<style>`; a token edit changes the CSS and its name. [V] Unknown token references fail the load: every `var(--x)` must be a token or declared in the stylesheet, and `color-token` section/block settings must name a `color.light` key (file and setting named in the error). [V] `crates/cms-theme/tests/engine.rs` (served file, hash change, unknown references) and a committed snapshot of the default theme's variables (`tests/snapshots/default-tokens.css`). [I] The format stays the simple nested JSON (not W3C `$type`/`$value`); no token-to-token references, breakpoint media queries or `font_faces` yet; `theme.json` mapping stays M7.

### E06-07 Layouts, snippets, blocks, theme slots
**Description:** `layouts/`, `snippets/` and `blocks/` per PLAN §9. Typed theme slot contributions (the `wp_head`/`wp_footer` replacement) from modules. Declarative `assets`.
**Acceptance criteria:**
- A module contributes a `head` slot entry, rendered once.
- A slot can't inject `<script>` unless it's a reviewed island with a CSP hash.
**Test plan:** Integration tests.
**Priority:** P1 · **Effort:** 1.5 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 ([module-theme-formats.md §4.5](../module-theme-formats.md#45-blocks-layouts-snippets)). [V] `blocks/` (front-matter settings, validated per instance at load; allowed types must exist), `snippets/` (`include "snippet:<name>"`), `[assets] islands` in `theme.toml`, and layouts that must render `slots.head`, `slots.body_end` and `stylesheet`. [V] Typed module slot contributions (`[[theme.slots]]`: `meta`, `link`, `json_ld`, `island`) are validated at registry build, need `render:inject`, are rendered escaped by core, de-duplicated and cached per live registry: a `head` entry two modules contribute renders once (`crates/cms-theme/tests/engine.rs`). [V] A slot can't inject `<script>` except an `island` with a same-origin `src` and an SRI hash; a raw-script entry or a missing capability fails the registry build (unit tests in `crates/cms-core/src/theme_slots.rs`). [I] Module-provided sections (`theme.sections`) aren't rendered yet, and module island files have no serving path yet (they'd ship in the release's assets).

### E06-08 CSP with hashed island JS
**Description:** A strict CSP by default. Optional island JS bundled at build time in the sandbox, served with hashes. CSP nonces for any inline script.
**Acceptance criteria:**
- The default theme pages pass a CSP evaluator with no `unsafe-inline` [I].
- An island script runs; an injected inline script is blocked.
**Test plan:** Playwright console-violation check.
**Priority:** P1 · **Effort:** 1–1.5 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 ([module-theme-formats.md §6](../module-theme-formats.md#6-islands)). [V] Public pages carry `script-src 'self'; style-src 'self'`, `object-src 'none'`, `base-uri 'self'`, `frame-ancestors 'self'` and the rich-text iframe hosts, with no `unsafe-inline`/`unsafe-eval` (no inline styles left: focal points became classes). [V] Theme islands are served hashed with SRI (`sha384`, checked against the served bytes); a per-request nonce is offered as `csp_nonce` and added to the header only when the page uses it (`crates/cms-theme/tests/engine.rs`). [V] e2e `appearance/switch-theme.spec.ts` (run 2026-10-16, Chromium): the default theme's navigation island runs (Menu button on a 375 px viewport), an injected inline script doesn't run and Chrome logs the CSP violation. [I] No external CSP evaluator run; the policy was checked by hand against the evaluator's rules (no `unsafe-inline`, `object-src 'none'`, `base-uri` set). Not built: island bundling in the sandbox (islands ship as written, ≤ 64 KiB); nonce pages must not be shared-cached (noted for E15).

### E06-09 Default theme polish to WCAG 2.2 AA and Lighthouse ≥ 90
**Description:** Complete the default theme: responsive layout, focus styles, skip link, contrast tokens, menus, term archives, search results, pagination.
**Acceptance criteria:**
- Lighthouse ≥ 90 (all categories) and axe shows 0 serious issues on the M1 fixture routes.
**Test plan:** A CI Lighthouse + axe job.
**Priority:** P0 · **Effort:** 2 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16, Lighthouse partly verified (see below). [V] Default theme: responsive layout, visible focus styles, skip link, menus with `aria-current`, term archives, search results with a labelled search landmark, pagination, a nav island for small screens, footer-link blocks, a meta description on every indexable page (home and archives now fall back to a generated one). [V] Token contrast is tested for every theme (`crates/cms-theme/tests/themes.rs`, ≥ 4.5:1 text pairs, ≥ 3:1 focus/borders, light and dark). [V] axe (WCAG 2.2 AA tags) shows 0 serious/critical issues on home, a post, a page, search and 404 under both themes in `e2e/tests/appearance/switch-theme.spec.ts` (run locally 2026-10-16). [V] The CI job `lighthouse` runs `e2e/tests/appearance/lighthouse.spec.ts` (`LIGHTHOUSE=1`, Lighthouse 13.4.1 on Playwright's Chromium, mobile preset; ≥ 90 in performance, accessibility, best practices, SEO on home, a post, a page, a category archive and search, under both themes; reports uploaded). [V] Run locally 2026-10-16 (macOS, Playwright Chromium): every route ≥ 90 in all four categories under both themes (accessibility and SEO 100, best practices 96). The first run found performance 86–88 from a layout shift (CLS 0.25–0.29) when the navigation island folded the menu on mobile; the menu now keeps one row of the same height and the opened list overlays the page. [I] CI numbers on GitHub runners may differ; the job hasn't run there yet. `bf-cache` is reported as failing (not scored).

### E06-10 Second theme and theme switching
**Description:** A visually distinct second theme on the same section contracts. Switching the active theme in Appearance creates a release.
**Acceptance criteria:**
- The switch takes effect with no restart.
- All fixture routes render under both themes.
- Lighthouse and axe gates pass for both.
**Test plan:** e2e `appearance/switch-theme.spec`.
**Priority:** P0 · **Effort:** 2 d · **Milestone:** M1
**Assumptions:** —

**Status:** done 2026-10-16 ([module-theme-formats.md §4](../module-theme-formats.md#4-theme-format)). [V] `themes/ledger` (Ledger: dark masthead with search, sans-serif body, serif display headings, post cards) on the same section contracts as the default theme (`themes_share_the_section_contracts`). [V] Switching in Appearance (`POST /api/v1/appearance/theme`, admins with a fresh step-up) creates a release: assembled from the live release plus the theme, sealed, a change request "Switch theme to …", the approval minted from the step-up, deployed in-process. [V] No restart: `crates/cms-theme/tests/themes.rs` switches, rolls back and switches again in one process; every fixture route renders under both themes. [V] e2e `appearance/switch-theme.spec.ts` (DoD 1.5) passes locally (2026-10-16): Default → Ledger → Default from the admin, a visitor's page changes, the release is in the timeline, axe clean under both. [V] Email templates follow the live theme's directory (`Renderer::info`), falling back to the built-ins (Ledger ships none). [I] The release's commit id is synthetic. ~~The site repo's `site.toml [theme] active` isn't updated~~ Fixed 2026-10-16: the switch enqueues `builder.theme.commit`, and the builder records it on `main` (`site.toml` plus the vendored theme), so later builder releases keep it ([module-theme-formats §4.7](../module-theme-formats.md#47-switching-themes-and-the-site-repo-decision-2026-10-16); test `crates/builder/tests/theme_switch.rs`). A server with local modules (`CMS_MODULES_DIR`, outside a release) refuses to switch. Lighthouse gate: see E06-09.
