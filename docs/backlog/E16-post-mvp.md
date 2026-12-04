# E16 Post-MVP outline epics (M6–M9, M10)

- **Goal.** Outline the post-MVP epics in enough detail to sequence and estimate them:
  - E16a visual editor (M6)
  - E16b theme import + design-from-URL (M7)
  - E16c plugin conversion (M8)
  - E16d commerce (M9)
  - E16e parity and scale (M10)
- **Dependencies.** MVP complete. Per-milestone dependencies are in [roadmap.md](../roadmap.md#post-mvp-outline-epics-in-e16).
- **Card format.** These are **outline cards** [I]. Most are larger than 2 d, and each must be split into ≤ 2 d cards (same format as E00–E15) when its milestone starts. Each card still carries testable acceptance criteria tied to [definition-of-done.md](../definition-of-done.md).

---

## E16a Visual editor (M6, 6–10 wk)

**Principle (C7, ADR-005):** the editor edits only *declared* data: tokens, section/block settings, layout JSON, and scoped overrides keyed by `data-cms-id`. It never edits template source.

**Split (2026-10-26).** The eight outline cards are split into eleven cards of ≤ 2 d each, below. Four outline points changed while splitting, all [I]:

- **`data-cms-id` stays in production output.** The outline said production HTML carries no `data-cms-id`, but `overrides.json` compiles to `[data-cms-id="…"]` rules in the live stylesheet ([module-theme-formats §4.6](../module-theme-formats.md#46-overridesjson)), so the attribute has to be there. It's an opaque id with no content in it.
- **Id format:** `<template>/<section>` for a template's sections, `part/<section>` for header and footer sections (they appear in every template and are edited once, as parts), `page:<uuid>/<section>` for a page's own sections, and `<section id>/<block id>` for blocks.
- **Who edits:** admins. A publish is a theme release, approved by the admin's step-up, as a theme switch is (E06-10, §4.7). Theme-only releases need no compile (C16).
- **Publishing copies the theme switch (§4.7):** `cms` assembles and deploys the release itself, then enqueues a builder job that writes the same files to `main` in one commit. Drafts reach `drafts/<user>` the same way: `cms` stores them, and the builder commits them.

### E16a-01 `data-cms-id`s: template, part, page and block ids
**Description:** The renderer gives every section and block a stable `cms_id` in the format above and passes it to templates (`section.cms_id`, `block.cms_id`). Element ids in the bundled themes use `section.id`, so a `/` never lands in an HTML id. Fragment keys use the `cms_id`, so two pages' sections never share a fragment.
**Acceptance criteria:**
- The ids are stable across re-renders and releases that keep the section ids.
- Every bundled section and block emits its `data-cms-id`.
- Page sections render as `page:<uuid>/<id>`.
**Test plan:** cms-theme unit and integration tests; `e2e/tests/content/page.spec.ts` updated.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —
**Status:** done 2026-10-26. `crates/cms-theme/src/theme.rs` (`cms_id`, `PlannedSection::cms_id`, `BlockInstance::cms_id`); ids reach templates unescaped (`id_value`), fragment keys use them, the bundled themes use `section.id` for element ids and their blocks emit `block.cms_id`. Tests: `theme::tests::cms_ids_name_the_template_part_or_page`, `tests/page_sections.rs`, `tests/engine.rs`, `e2e/tests/content/page.spec.ts`.

### E16a-02 `overrides.json`: validate and compile
**Description:** The loader reads an optional `overrides.json` (format 1): ids → breakpoints (`base` plus the `breakpoint` tokens) → allow-listed properties. A value is a token reference (`{space.4}`) or a bounded literal; colours must be tokens. Compiled into the hashed stylesheet as `[data-cms-id="…"]` rules, with `@media (min-width: …)` for breakpoints. Ids the theme's templates don't have are reported as orphaned, not dropped.
**Acceptance criteria:**
- An override applies only to its target, and a breakpoint value only from its breakpoint up.
- A property off the allow-list, a raw colour, an unknown token, `url(`, `;` or `}` in a value all fail the load, naming the key.
**Test plan:** Unit tests plus a render test.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** The bundled themes gain `breakpoint` tokens (`md` 768px, `lg` 1280px).
**Status:** done 2026-10-26. `crates/cms-theme/src/overrides.rs`; both bundled themes have `breakpoint` tokens. Rules compile as `:root [data-cms-id="…"]` (one class-plus-attribute specificity, so an override beats the theme's single-class rules) after the theme's CSS. Tests: unit tests there, `crates/cms-theme/tests/overrides.rs`.

### E16a-03 Draft themes: overlay loading and the editor preview
**Description:** `Theme::load_with` loads a theme with some files replaced in memory (tokens, templates, overrides). `Renderer::draft(files)` returns a renderer for that draft, cached by content hash. `GET /_cms/editor/preview/<template>` renders a sample page for the template (latest article, a page, an archive, home, search, 404) with the admin's draft, `no-store` and `noindex`. Its stylesheet is served from `/_cms/editor/asset/…`.
**Acceptance criteria:**
- The preview shows the draft and the live site doesn't change.
- Only admins can open the preview.
- An invalid draft is a 422 naming the file and key.
**Test plan:** cms-theme and cms integration tests.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. `Theme::load_with`, `Renderer::draft` and `Renderer::editor`, `crates/cms-core/src/editor.rs` (the draft-renderer cache, the preview and asset routes). Draft renderers skip the fragment cache. The sample page for `<base>.<variant>` is the newest published item of the type, shown with that variant. Tests: `crates/cms-theme/tests/overrides.rs`, `crates/cms-theme/tests/editor.rs`.

### E16a-04 The draft store and editor API
**Description:** The `theme_drafts` table holds one row per (user, theme): the edited files and the live release it started from, autosaved. The editor API:
- `GET /api/v1/editor`: the theme, its templates, the layers tree (sections, blocks, parts, the section types with settings), tokens, overrides, breakpoints and the draft.
- `PUT /api/v1/editor/draft`: replaces the draft's files after validating them with `Renderer::draft`, and returns the new stylesheet URL.
- `DELETE /api/v1/editor/draft`: discards the draft.
**Acceptance criteria:**
- The draft survives a restart.
- An invalid draft isn't saved.
- A draft started before another release is flagged as stale (the conflict state).
**Test plan:** cms-core integration tests.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. Migration `0055_theme_drafts.sql`, `crates/cms-core/src/editor.rs`, `crates/cms-core/src/api/editor.rs`. Files equal to the live theme's are dropped, so a draft holds only real changes; a draft of 1 MB at most. Tests: `crates/cms-theme/tests/editor.rs`.

### E16a-05 Editor shell: layers, canvas picker, Settings tab
**Description:** The admin's `Design` view has:
- a toolbar: template, breakpoint radio group, undo and redo, draft status, Discard, Publish;
- the Layers tree: an ARIA `tree` with arrow keys and move up/down buttons;
- the canvas: a titled iframe. A picker draws its outline in the parent, so nothing is injected into the page;
- the inspector's Settings tab, built from the section and block schemas.
Selecting an element moves focus to the inspector heading. A polite live region announces saves.
**Acceptance criteria:**
- Clicking an element in the canvas selects its section or block, and so does the keyboard alone.
- A settings change autosaves and re-renders the canvas.
- axe finds no serious issues in the editor.
**Test plan:** Playwright.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. `admin/src/views/DesignView.vue` (route `/design`, admins), `admin/src/design/` (`model.ts`, `LayersTree.vue`, `SettingsForm.vue`). The picker listens in the same-origin canvas document and draws its outline in the editor; nothing is injected into the page. Move up/down and Remove live in the inspector, because controls inside tree items break the tree pattern. Rich-text settings in templates aren't editable in the editor yet [I]. Tests: `admin/tests/design-view.test.ts` (keyboard selection, axe), `e2e/tests/editor/undo-breakpoints.spec.ts`.

### E16a-06 Style tab, tokens drawer, breakpoints
**Description:** The Style tab writes the selection's overrides for the current breakpoint. Values pick tokens first and show their source when inherited. The tokens drawer edits colour, type, spacing and radius tokens, and warns when text on background drops below AA contrast. A token or style change swaps the canvas stylesheet without reloading the page.
**Acceptance criteria:**
- A token change updates the preview without a reload.
- A value set at 768 applies at 768 and 1280, not at 375.
**Test plan:** Playwright.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. `admin/src/design/StylePanel.vue`, `TokensPanel.vue`. Breakpoints are mobile-first (`base`, then `md` from 768px, `lg` from 1280px), so a value applies from its breakpoint up, and the panel shows where an inherited value comes from. A save that changes only tokens or overrides swaps the canvas stylesheet; template changes reload it. The contrast warning checks text, muted and accent on the background in both schemes [I]. Tests: `admin/tests/design-model.test.ts`, `e2e/tests/editor/undo-breakpoints.spec.ts`.

### E16a-07 Undo/redo
**Description:** A per-session history of up to 50 draft states. Undo and redo restore the exact prior draft and save it.
**Acceptance criteria:**
- Undo/redo restores exact prior states across 50 operations.
- Per-breakpoint values apply only at their breakpoint (DoD 6.2, `e2e/tests/editor/undo-breakpoints.spec.ts`).
**Test plan:** Unit tests plus Playwright.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —
**Status:** done 2026-10-26. `History` in `admin/src/design/model.ts`: 50 states, and each undo or redo saves the draft it lands on. Ctrl/Cmd+Z and Shift for redo outside text fields. Tests: `admin/tests/design-model.test.ts` (exact states across 50 operations), `e2e/tests/editor/undo-breakpoints.spec.ts`.

### E16a-08 Drafts on `drafts/<user>` branches
**Description:** Saving a draft enqueues `builder.draft.commit` (at most one queued per user). The builder commits the draft's files onto `main`'s tree on `refs/heads/drafts/<user id>`. Discarding or publishing deletes the branch. The rebuild-survival e2e saves a real editor draft at step 5, replacing the placeholder commit.
**Acceptance criteria:** A draft survives a rebuild, in the database and on its branch (DoD 6.4).
**Test plan:** A builder test; `crates/cms/tests/rebuild_survival.rs` and `scripts/rebuild-survival.sh`.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** done 2026-10-26. `builder.draft.commit` (`crates/builder/src/drafts.rs`): the branch is `refs/heads/drafts/<user id>`, one commit on `main` (moved, not stacked, on each save). Both rebuild-survival layers save a real editor draft at step 5 and check it after every restart (`theme_drafts` is in their content snapshot). Tests: `crates/builder/tests/design_publish.rs`, `crates/cms/tests/rebuild_survival.rs`, `scripts/rebuild-survival.sh`.

### E16a-09 Publish = 1 commit + 1 theme release
**Description:** Publish shows a diff summary. With a fresh step-up, `cms` assembles a release from the live release plus the draft, opens a change request and deploys it. It then enqueues `builder.theme.commit` with the edited files, which the builder copies from the release into `themes/<id>/` on `main` in one commit. The draft and its branch go.
**Acceptance criteria:** Publishing produces exactly one commit and one release (DoD 6.3, `e2e/tests/editor/publish.spec.ts` plus a builder test).
**Test plan:** e2e plus a builder test.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. `editor::publish`, which shares `appearance::release_theme_dir` with a theme switch; `builder.theme.commit` takes `files`. The change request is titled "Publish design changes: …" and the audit row is `appearance.design_published`. Tests: `crates/builder/tests/design_publish.rs` (one release, exactly one commit with exactly the draft's files, the branch deleted, step-up required), `e2e/tests/editor/publish.spec.ts`.

### E16a-10 Override-survival contract (checks gate)
**Description:** A `theme-contract` step in the checks gate compares the change request's theme with `main`'s. Every section must keep:
- its setting keys (or declare `[migrate] <old> = "<new>"`);
- its allowed block types and slots;
- its `data-cms-id="{{ section.cms_id }}"`.
Every override and template section id must still resolve, and settings saved in templates must still validate.
**Acceptance criteria:** Visual overrides survive AI regeneration of a section; a regeneration that drops a setting or the id fails the gate (DoD 6.1, `crates/builder/tests/override_survival.rs`).
**Test plan:** A builder integration test.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. `crates/builder/src/theme_contract.rs`, the `theme-contract` step after `contracts`; front-matter gains `[migrate]`. The builder parses and compiles the templates (as a release does) but never renders them. Tests: `crates/builder/tests/override_survival.rs`.

### E16a-11 "Ask AI" scoped to the selection
**Description:** [Ask AI about this] opens a change request whose first message carries the selection (template, section or block, its type and its files). The CR records the scope, and the checks gate fails any change outside the scope's files unless the user widens it.
**Acceptance criteria:** A scoped request that edits a file outside the selection fails the gate. A recorded scoped request edits only the selected section's files or settings.
**Test plan:** Builder tests. The recorded-LLM e2e waits for an owner-recorded fixture [I].
**Priority:** P1 · **Effort:** 2 d
**Assumptions:** —
**Status:** built 2026-10-26, except the recorded-LLM e2e, which needs an owner-recorded fixture. `POST /change-requests {message, scope}` (`agent::create_scoped`, `editor::scope_for`), `DELETE /change-requests/{id}/scope`, migration `0056_change_request_scope.sql`, and the `scope` step in `Builder::run_checks` (`crates/builder/src/scope.rs`). A scope holds the section's file and its block types', the templates that have it, `overrides.json` and `assets/theme.css` [I]. Tests: `crates/builder/tests/scoped_ai.rs`, `admin/tests/design-view.test.ts`.

---

## E16b Theme import + design-from-URL (M7, 6–8 wk)

**Split (2026-10-26).** The five outline cards are split into eleven, below. Where they go beyond [migration/themes.md](../migration/themes.md), the choices are [I]:

- **The converter is deterministic code** (`crates/cms-themeconv`) that runs in the builder, so a conversion is reviewable and repeatable. The agent refines the converted theme afterwards in an ordinary change request.
- **Pattern PHP is evaluated statically, never run.** A small evaluator understands string literals, concatenation, `echo`/`printf`/`sprintf` and a whitelist of pure translation and escaping functions (`__`, `esc_html_e`, `esc_url`, `get_template_directory_uri`, …). A pattern with any other PHP is reported as needing the Playground oracle (E16c-03, M8).
- **Nested layout is kept as declared data:** a new section setting type, `tree`, holds a validated block tree (group, row, stack, columns, heading, paragraph, image, buttons, site title/tagline/logo, navigation, search, spacer, separator). A recursive theme snippet renders it. So converted headers, footers and static groups stay native sections, editable as data and styled through tokens, instead of becoming `legacy-html`.
- **Render-capture and design-from-URL share one pipeline:** capture (Playwright in the sandbox), then extraction, then generation. Extraction is deterministic: computed styles, landmark geometry and colour and font histograms become the abstract description (§5's schema). It reads no page text, so prompt injection can't reach it. Generation picks its own palette and fonts for the roles and AA contrast, and lays out sections from the component inventory.
- **The Twenty Twenty-One capture is generated with Docker WordPress and committed** (`fixtures/theme-capture/`), like the M5 fixture site, so CI needs no PHP. The capture tool itself runs in e2e against a page wordrust serves.

### E16b-01 `theme.json` → tokens and base CSS
**Description:** Map `theme.json` v3 (after the merge order: theme, style variation, user global styles) onto `tokens.json`:
- the palette, gradients, font families, font sizes (fluid ones become `clamp()`), spacing sizes, layout sizes, shadows and radii;
- `styles` (root, elements, per block) become CSS over those tokens;
- `var:preset|…` and `var(--wp--preset--…)` references are rewritten;
- every key not mapped is listed.
**Acceptance criteria:** Twenty Twenty-Five's tokens map, with the unmapped keys listed; the result loads as a theme's tokens.
**Test plan:** Golden test.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. `crates/cms-themeconv/src/tokens.rs`. Roles (`bg`, `text`, `accent`, …) are added so the converted-section library can style any palette. A converted CSS value may call only an allow-list of functions (calc, clamp, var, colour and gradient functions). Tests: unit tests, `tests/tt5_patterns.rs` (`twenty_twenty_five_tokens_map`).

### E16b-02 Pattern PHP evaluator and pattern inlining
**Description:** Read pattern headers (Title, Slug, Categories, Block Types, Inserter). Evaluate their PHP statically (see the split notes); `wp:pattern` blocks inline the pattern's markup.
**Acceptance criteria:** Every Twenty Twenty-Five pattern the templates use evaluates. PHP outside the whitelist is refused and reported, never run.
**Test plan:** Unit tests, plus the TT5 patterns.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** done 2026-10-26. `crates/cms-themeconv/src/php.rs`; all 98 Twenty Twenty-Five patterns evaluate. Tests: unit tests, `tests/tt5_patterns.rs`.

### E16b-03 `tree` settings and the converted-section library
**Description:** Add the `tree` setting type: validated JSON, a closed node vocabulary, depth and size limits, links checked like `url` settings, text sanitised. Add the snippet that renders it. Add the `wp-*` section library converted themes are built from: header and footer parts (with menu queries), a group, a query loop (a declared query), post title, content, featured image, meta and terms, query title, term description, search, post navigation, comments.
**Acceptance criteria:** A tree renders accessibly under the strict CSP (classes from tokens, no inline styles). An invalid tree fails the load, naming the node.
**Test plan:** Unit and render tests.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. `crates/cms-theme/src/tree.rs`, plus the library in `crates/cms-themeconv/library/`. Trees render in Rust through the `tree()` template function: a recursive template include ran into minijinja's recursion limit at about five levels. One `site_path`/`safe_url` check now covers every theme URL. Tests: `tree` unit tests, `crates/cms-theme/tests/converted.rs`.

### E16b-04 Templates and parts → JSON templates and sections
**Description:** Parse `templates/*.html` and `parts/*.html` with the block parser. A `main` group is flattened to its children. Each top-level block becomes a section: parts become header or footer sections, `core/query` a query-loop section with a declared query (`inherit` → the route's), `core/post-*` the entry sections, static subtrees `wp-group` trees, anything else `legacy-html` (counted as unmapped). Template names map per §2.2's table, and `customTemplates` become variants.
**Acceptance criteria:** Every Twenty Twenty-Five template maps, and the converted theme loads and renders every route.
**Test plan:** A conversion test plus render tests.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. `crates/cms-themeconv/src/templates.rs`. Parts are converted once and keep their slug as id, so the visual editor treats them as parts. Tests: `tests/tt5.rs`, `crates/cms-theme/tests/converted.rs`.

### E16b-05 Theme fonts
**Description:** The theme loader serves `assets/fonts/**.woff2` hashed (`/_theme/<name>.<hash>.woff2`), and `@font-face` rules in the theme CSS refer to them as `font:<path>`. The converter copies OFL and Apache font files and their licences; any other licence needs confirmation and is reported.
**Acceptance criteria:** Twenty Twenty-Five's Manrope and Fira Code load from the site itself, never from a remote host.
**Test plan:** Unit tests plus a render test.
**Priority:** P1 · **Effort:** 1 d
**Assumptions:** —
**Status:** done 2026-10-26. `link_fonts` in `crates/cms-theme/src/theme.rs`, and the licence check in `cms_themeconv::convert_block_theme`. `@font-face` values from `theme.json` are allow-listed. Tests: `crates/cms-theme/tests/converted.rs`, the e2e `block-theme` spec (only same-origin fonts).

### E16b-06 Compatibility report, CLI and conversion into a change request
**Description:** Produce `theme-report.json` (§4): summary, templates (mapped, partial, unmapped), parts and menus, tokens, patterns, assets, fonts, not migrated, manual steps. Add `cms theme convert <dir|zip> --out <dir>`. In the admin, Appearance gets "Import a WordPress theme": an upload becomes the builder job `builder.theme.import`, which converts in the CR's worktree, so the theme arrives as a change request with its report on the card.
**Acceptance criteria:** Every unmapped construct is listed (E16b-05 outline). An import arrives as a change request.
**Test plan:** Snapshot, builder test, e2e.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. `cms theme convert`, `POST /api/v1/appearance/import`, migration `0057_theme_uploads.sql`, `builder.theme.import`. Zips are unpacked defensively: relative paths only, no symlinks, size caps on the bytes actually read, files created new. The report summary goes into the change request's request text. Tests: `crates/builder/tests/theme_import.rs`, `cms_themeconv::archive` tests, the e2e `block-theme` spec.

### E16b-07 Twenty Twenty-Five acceptance (DoD 7.1)
**Description:** Convert the vendored TT5, require ≥ 90% of templates mapped, deploy the converted theme, and check it with axe on every route.
**Acceptance criteria:** Twenty Twenty-Five converts with ≥ 90% of templates mapped; the converted theme has no serious axe issues.
**Test plan:** `crates/cms-themeconv/tests/tt5.rs` plus `e2e/tests/theme-import/block-theme.spec.ts`.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —
**Status:** done 2026-10-26: 8 of 8 templates map (100%, none unmapped), and every route of the converted theme has no serious axe issues. Tests: `crates/cms-themeconv/tests/tt5.rs`, `e2e/tests/theme-import/block-theme.spec.ts`.

### E16b-08 Render-capture
**Description:** A Playwright capture tool (`tools/capture/`) runs in the sandbox, with no egress except the oracle. For one URL per template type, at 375, 768 and 1440 px, it records landmarks and their geometry, computed styles, colour and font histograms, the spacing scale, the component inventory and the asset list. Add the Docker generator for the committed Twenty Twenty-One capture.
**Acceptance criteria:** The capture is reproducible: two runs give the same abstract description. Screenshots are not committed.
**Test plan:** e2e against a page wordrust serves; the fixture generator's own checks.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. `e2e/capture/capture.mjs`; `fixtures/theme-capture/generate.sh` builds the committed capture (74 KB). Two runs give the same description. Tests: `e2e/tests/theme-import/render-capture.spec.ts` (the tool against this server).

### E16b-09 Extraction and the original-theme generator
**Description:** Turn a capture into §5's abstract description (roles and classifications, no hex values, font names or text). Generate an original theme from it: a palette chosen for the roles at AA contrast, system font stacks for the classifications, the spacing scale and layout, and sections from the component inventory. Write a gap report.
**Acceptance criteria:** Twenty Twenty-One converts through render-capture with a gap report (DoD 7.2), and the generated theme meets AA.
**Test plan:** `crates/cms-themeconv/tests/tt1_capture.rs`, `e2e/tests/theme-import/render-capture.spec.ts`.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26. `cms_themeconv::extract` (strings from the capture are allow-listed: it is untrusted) and `cms_themeconv::generate`; `cms theme generate --capture`. Tests: unit tests (AA for every palette role), `tests/tt1_capture.rs`, the e2e `render-capture` spec.

### E16b-10 Design-from-URL with safeguards
**Description:** Fetch only public pages: through the egress proxy, honouring `robots.txt`, at most 20 pages and 1 request a second, with no cookies. Stop on 401/403, a login form or a bot challenge. Capture, extract and generate as in E16b-08/09. Safeguards, as a `design-safety` checks step:
- no remote asset URLs;
- no file whose hash matches a fetched asset;
- no 8-word text overlap with fetched text;
- no CSS rule block copied verbatim;
- no brand name or title in the output;
- a refusal when the site's name resembles the source's.
**Acceptance criteria:** The output contains no remote assets or verbatim copy (DoD 7.3).
**Test plan:** `e2e/tests/theme-import/design-from-url-safety.spec.ts` (against a fixture site the e2e server serves); unit tests per safeguard.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-26, except fetching from production. `capture.mjs --public-site`, `cms_themeconv::safety`, `cms_themeconv::design`, `cms theme design`, and the `design-safety` checks step. Open [I]: the sandbox image has no browser, so production needs a capture container (Playwright, egress only through the proxy) before the admin can start this. Until then it runs from a workstation with the capture tool. Tests: `safety` unit tests, `crates/builder/tests/design_safety.rs`, `e2e/tests/theme-import/design-from-url-safety.spec.ts`.

### E16b-11 Admin: theme import and design-from-URL
**Description:** The Appearance screen gets "Import a WordPress theme" (an upload) and "Start from a site you like" (URLs plus an attestation). Both open change requests whose cards show the compatibility report and the safeguards' outcome.
**Acceptance criteria:** Keyboard-only flows; no serious axe issues.
**Test plan:** vitest and Playwright.
**Priority:** P1 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** in part, 2026-10-26. Appearance's "Import a WordPress theme" (an upload) is done; tests: `admin/tests/appearance.test.ts`, the e2e `block-theme` spec. "Start from a site you like" waits on the capture container (see E16b-10).

---

## E16c Plugin conversion (M8, 10–14 wk)

**Split (2026-10-26).** The five outline cards are split into twelve, below. Choices beyond [migration/plugins.md](../migration/plugins.md) are [I]:

- **The oracle runs WordPress in Docker** (the image the M5 fixture site uses), driven by WP-CLI and HTTP. Playground in the sandbox is the production target and needs a PHP-capable sandbox image, like design-from-URL's capture container. Until one exists, goldens are recorded where Docker runs (dev, CI) and committed with the module; the gate replays them anywhere.
- **T0 importers are deterministic Rust in `cms-core`'s import.** They run in a site migration, and their schema changes (new types and fields) arrive as one change request, because types come from releases.
- **A minimal first-party forms feature** (form definitions, a theme section, public submissions with a honeypot, a time trap and rate limits, and email through the email subsystem) is built here for CF7, as the outline allowed.
- **AI conversions (T1/T2) are measured by running the pipeline with a model.** That needs live agent runs (or recorded ones), so DoD 8.2 and 8.3 wait on the owner, as M2's eval does. Everything those runs need is built and tested: the licensing gate, the inventory, the oracle, the goldens and their replay in the gate, the scoring, and the conversion report.

### E16c-01 Plugin fixture site (T0)
**Description:** A Docker WordPress fixture (`fixtures/wp-plugins/`) with ACF, CPT UI, Yoast, Rank Math, Redirection, CF7 and Flamingo installed at pinned, checksummed versions, and data created through each plugin's own API. Exported as a WXR plus a full SQL dump.
**Acceptance criteria:** `generate.sh` rebuilds it, checking the data shapes it relies on; committed output.
**Test plan:** The generator's own assertions.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-27. `fixtures/wp-plugins/` (WordPress 7.1.3; versions and checksums in `plugins.txt`); `generate.sh` runs `assert-fixture.php` before replacing `site.xml` and `site.sql`. Secrets that plugins generate are blanked in the dump. Flamingo messages are filed under their form's channel, as CF7 would file them.

### E16c-02 Dump reader for any table
**Description:** `cms_wp::dump` reads rows of any table in a dump (`posts`, `postmeta`, `options`, `termmeta`, plugin tables), with the dump's prefix.
**Acceptance criteria:** Every table of the plugin fixture reads. Serialised values unserialise.
**Test plan:** Unit tests plus the fixture.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —
**Status:** done 2026-10-27. `cms_wp::dump::read_dump` (`Dump::rows`, `option`, `postmeta`). Tests: `crates/cms-wp/tests/plugin_dump.rs`.

### E16c-03 T0: CPT UI and ACF → schemas and fields
**Description:**
- CPT UI post types and taxonomies become object types (`schemas/<name>.toml`).
- ACF field groups (location rules) become fields on those types and the core ones, with types mapped per §6.1; repeaters and flexible content become `json`.
- The schemas arrive as one change request.
- Values are imported through the mapping plan's field rules.
**Acceptance criteria:** Every fixture field group, field and value is mapped or reported.
**Test plan:** Fixture tests.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-27. `plugins/cpt_acf.rs`. A migration keeps what the importers found as `plugins.json` (owner-only); `POST /api/v1/migrations/{id}/plugin-schemas` opens one change request (`builder.schemas.add`, which writes only new `schemas/site.*.toml` files) that the checks gate reviews. Until it's released the types' items are skipped, saying why; then the plan maps them and their ACF values (rich text converted like a body, a single relationship to the item it became, an image to its media). Several related items, repeaters, flexible content and clones stay a json list or are reported [I]: `refs` fields aren't writable yet. Tests: `crates/cms-core/tests/plugins_t0.rs`, `crates/cms-core/tests/plugins_import.rs`, `crates/builder/tests/migration_schemas.rs`.

### E16c-04 T0: Yoast and Rank Math
**Description:** Per-object titles and descriptions go to `seo_title` and `seo_description`, with template variables translated; robots, canonical, OG and focus keyphrase go into a `seo` json field. Site-level title templates become `seo` settings. Premium redirects go through E16c-05. Indexable tables are skipped.
**Acceptance criteria:** Every fixture SEO value is mapped or reported.
**Test plan:** Fixture tests.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** done 2026-10-27. `plugins/seo.rs`: per item, `seo_title`, `seo_description` and `noindex` where the type has them and the rest in `ext.seo`. The site's title and description templates go to the `seo.templates` setting, keyed by the type each post type became, and title the items the editor gave no SEO title (`cms-theme` context; rendered as text, fuel-limited, read with the site identity so a page costs no extra statement). Literal `{` in a source template is escaped. Tests: `plugins_t0.rs`, `plugins_import.rs`, `e2e/tests/plugins/t0-importers.spec.ts`.

### E16c-05 T0: Redirection
**Description:** Exact URL items become redirect rules; regexes of the form `^/a/(.*)$` become prefix rules; other regexes, non-URL match types and 404/410 actions are reported. Disabled items are imported disabled. Chains are collapsed and loops rejected.
**Acceptance criteria:** Every fixture item is mapped or reported.
**Test plan:** Fixture tests.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —
**Status:** done 2026-10-27. `plugins/redirection.rs`, written by `plugins::apply` through the rule API (its loop check included); a rule already there is left alone on a re-run. Disabled items are reported, not imported: redirect rules have no disabled state [I]. Tests: `plugins_t0.rs`, `plugins_import.rs`, `e2e/tests/plugins/t0-importers.spec.ts`.

### E16c-06 Forms (minimal first-party)
**Description:**
- `core.form`: fields, mail, messages.
- `core.form_submission`: append-only, PII-flagged, with retention.
- The theme `form` section.
- `POST /forms/{id}`: validation, a honeypot, a time trap, a per-IP rate limit, private file uploads.
- Mail through email templates.
- An admin list of submissions.
**Acceptance criteria:** Submit → stored → email captured. Spam traps refuse without telling the sender why.
**Test plan:** Integration tests plus e2e.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** built 2026-10-27, except the e2e (with E16c-07's). Forms are tables (`forms`, `form_submissions`, migration `0058_forms.sql`), not object types: submissions are append-only personal data with their own retention, and neither needs revisions or routes [I]. `crates/cms-core/src/forms.rs` (`POST /forms/{slug}` in `forms/http.rs`), the `core.form-mail` email template, the `forms.form@1` section query and the `form` section in both bundled themes (no script: the result notes show through `:target`), `/api/v1/forms` and `/api/v1/form-submissions`, `admin/src/views/FormsView.vue`, the daily `core.forms.purge` job. Tests: `crates/cms-core/tests/forms.rs`, `crates/cms-theme/tests/forms.rs`, `admin/tests/forms.test.ts`.

### E16c-07 T0: Contact Form 7 + Flamingo
**Description:** CF7 forms become `core.form` (tags per §6.5, mail with mail-tags translated), shortcodes become form blocks, and Flamingo inbound messages become submissions.
**Acceptance criteria:** Every fixture form, mail and submission is mapped or reported (DoD 8.1 with E16c-03–05).
**Test plan:** Fixture tests plus `e2e/tests/plugins/t0-importers.spec.ts`.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-27. `plugins/cf7.rs`: forms are created before the content (found again by `origin` on a re-run, keeping their slug), and Flamingo messages are stored under their form, or unfiled. `[contact-form-7 id=…]` converts to the theme's form section naming the form its id became (`cms-wp`'s converter makes the section, the import names it); where the form didn't come over, or the item can't hold sections, the shortcode stays as text and is listed as before. Tests: `plugins_t0.rs`, `plugins_import.rs`, `e2e/tests/plugins/t0-importers.spec.ts`.

### E16c-08 Licensing gate
**Description:** Upload a plugin zip; detect its licence (header, licence files, `composer.json`). An attestation is always required. GPL and compatible licences get source-informed mode (GPL-2.0-or-later output, attribution); unknown or proprietary licences get spec-only mode or a decline. The decision goes to the audit log and to `origin`. Licence-key and update-server code is flagged.
**Acceptance criteria:** A proprietary plugin is blocked unless spec-only mode is chosen (DoD 8.4).
**Test plan:** Fixture plugins per licence class plus `e2e/tests/plugins/licensing-gate.spec.ts`.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** done 2026-10-27. `crates/cms-plugconv` (`licence`: header, `readme.txt`, licence files and `composer.json`; proprietary evidence beside GPL is a conflict and blocks source-informed), `crates/cms-core/src/plugin_conversions.rs` (migration `0060_plugin_conversions.sql`), `/api/v1/plugin-conversions`, `admin/src/views/PluginsView.vue`. The decision and the attestation go to the audit log (`plugin.licence_decision`) and to the conversion's `origin`; a spec-only conversion takes Apache-2.0, MIT or a GPL as the admin chooses [I]. Tests: `crates/cms-plugconv/tests/fixtures.rs` (fixture plugins per licence class in `fixtures/plugins/`), `crates/cms-core/tests/plugin_gate.rs`, `admin/tests/plugins.test.ts`, `e2e/tests/plugins/licensing-gate.spec.ts` (DoD 8.4).

### E16c-09 Static inventory and tier proposal
**Description:** Scan the plugin's PHP without running it, collecting:
- hooks and priorities, shortcodes and blocks;
- post types and taxonomies, options and tables;
- REST routes, cron, mail and remote hosts;
- admin pages and enqueued assets;
- licence-key and update code.
Each hook is classed against the §8.4 map (mapped, or a gap). Propose a tier.
**Acceptance criteria:** Every hook is mapped or listed as a gap; the representative plugins get their documented tiers.
**Test plan:** Unit tests plus the fixture plugins.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** built 2026-10-27. The documented tiers are checked on fixture plugins shaped like the representative ones. On the real ones [V, 2026-10-27]: Hello Dolly 1.7.2 is T1 (and its zip states no licence, so the gate reads it as unknown: the wordpress.org listing isn't consulted [I]); Table of Contents Plus 202609.1, now maintained by AIOSEO, is T2 on its own code (a REST route, calls to its vendor, Action Scheduler tables), not the T1 the tier table names. Bundled libraries (`vendor/…`, a vendored Action Scheduler) are dependencies: only their licence and update code counts. `cargo run -p cms-plugconv --example inspect -- plugin.zip` prints what the scan finds. `crates/cms-plugconv` (`inventory`: a comment-stripping lexer and an argument reader over the WordPress declaration calls; `hooks`: the extension-api §10/§11 map, each hook mapped, the plugin's own, or a gap; `tier`). A settings screen alone keeps a plugin T1 [I]: the representative T1 plugins have one. Tests: unit tests, `crates/cms-plugconv/tests/fixtures.rs`.

### E16c-10 Oracle harness
**Description:** The recorder mu-plugin (captures mail, blocks HTTP, freezes the clock, dumps cron), the scenario format, and the runner (Docker WordPress, the plugin activated, the scenarios run). Goldens record HTTP, the DB diff, email, cron and blocked egress, with the §3.4 normalisers.
**Acceptance criteria:** Goldens are reproducible across 3 runs.
**Test plan:** The harness's self-test on Hello Dolly and Table of Contents Plus.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-27. `tools/oracle/` (compose, `oracle-recorder.php`, `runner.php`, `run.sh`, `selftest.sh`), `cms_plugconv::goldens` (the §3.4 normalisers). Hello Dolly 1.7.2 and Table of Contents Plus 202609.1 record the same normalised goldens in 3 fresh runs, and match the committed `tools/oracle/fixtures/*/goldens`; the nightly workflow runs it. Docker WordPress, not Playground, as M8 decided; scenarios are JSON [I]. Tests: `goldens` unit tests, `tools/oracle/selftest.sh`.

### E16c-11 Goldens replay, scoring and the gate
**Description:** Replay goldens against the test host running the converted module, comparing exact, structural or by effect, with waivers. The score goes in the checks gate (`goldens`) and on the card. `cms plugins eval` runs the representative suite and reports per-tier scores.
**Acceptance criteria:** A reference conversion scores 100%; a broken one is caught.
**Test plan:** Builder tests.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** built 2026-10-27, except `cms plugins eval` (with E16c-12's pipeline). `cms_plugconv::replay` (structural, exact and effect modes; waivers; the score), `test-host --goldens` (the module's `tests/goldens/`: the oracle's goldens, `setup.json` for the same content, optional `waivers.json`), and the `goldens` step in the checks gate (a failing golden that isn't waived fails it). The reference conversion is `examples/modules/press-titles` (Press Titles, `fixtures/plugins/press-titles`, through `seo.meta.transform@1`); the oracle self-test keeps its goldens true to WordPress. Only anonymous requests replay for now [I]. Tests: `replay` unit tests, `crates/builder/tests/goldens_gate.rs` (100% for the reference, a broken one caught).

### E16c-12 Conversion pipeline and report
**Description:** Upload → licence → inventory → scenarios → a change request for the agent (the context carries the inventory, spec, goldens and allowed capabilities) → goldens in the gate → `CONVERSION.md`. Spec-only mode runs two agents: the implementer never gets a source-derived artefact (the builder checks its context).
**Acceptance criteria:** The pipeline runs end to end with a recorded model. T1 ≥ 95% and T2 ≥ 80% wait on live runs (DoD 8.2/8.3).
**Test plan:** Builder tests with a recorded LLM; owner-run evals.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** built 2026-10-27; T1 ≥ 95% and T2 ≥ 80% wait on live runs (DoD 8.2/8.3), and `cms plugins eval` with them. `POST /api/v1/plugin-conversions/{id}/convert` opens the change request with the brief (`plugin_conversions::brief`); `PUT …/goldens` attaches the oracle's goldens. The agent gets `plugin_source` only in source-informed mode; a spec-only brief holds the public description and interoperability names only. The scaffold gives the module the conversion's licence and origin (in the manifest the human approves), its goldens and `CONVERSION.md` (`builder::conversion`); the `conversion` checks step requires the report and, for spec-only, fails on any line of the plugin's code in the change. The second, spec-writing agent of §4.1 isn't separate yet: one agent works from the brief and the goldens without the code [I]. Tests: `crates/builder/tests/agent.rs` (`a_wordpress_plugin_converts_through_the_pipeline`, recorded model `fixtures/llm/press-titles-conversion.jsonl`: Press Titles from upload to a ready change request, goldens 100%), `conversion` unit tests, `crates/cms-core/tests/plugin_gate.rs`, `admin/tests/plugins.test.ts`.


### E16c-13 The `render.content.transform@1` filter
**Description:** The contract `the_content` maps to (extension-api §10.2) isn't implemented: only the navigation and SEO filters are. A module filter that transforms an item's rich-text AST before it renders, fail-open or fail-closed like the others, with its output validated as a document and the rendered-HTML cache keyed by the active filters.
**Acceptance criteria:** A converted Table of Contents Plus can add its table to long pages and pass its oracle goldens.
**Test plan:** Host tests, a theme render test, the oracle goldens of Table of Contents Plus.
**Priority:** P0 (T1 conversions of content plugins need it, DoD 8.2) · **Effort:** 2 d
**Assumptions:** Found while building E16c-11 [V, 2026-10-27].
**Status:** done 2026-10-27. The contract in the registry and the SDK (`ContentDoc`), run by `cms-theme` on an item's body; heading anchors and plain-identifier ids in `cms-richtext`. `examples/modules/toc-plus` passes Table of Contents Plus's 4 oracle goldens (anchors on the first and last heading, the table on a long page, none on a short one); a copy without anchors scores 50%. Tests: `cms-richtext` unit tests, `crates/builder/tests/goldens_gate.rs`.
---

## E16d Commerce (M9, 12–20 wk)

### E16d-01 Commerce data model
**Description:** First-party native module: products, variants, inventory, carts, orders, customers. Integer minor units.
**Acceptance criteria:** Schema + invariants (no negative stock [I]) under concurrent checkout.
**Test plan:** Concurrency tests.
**Priority:** P0 · **Effort:** 8–10 d (outline)
**Assumptions:** —
**Status:** done 2026-10-27. Products and variants are object types (`schemas/commerce`); settings, tax rates, zones, coupons, customers, stock (with an append-only movement log), carts, orders and their events are tables (migration 0062). Stock is reserved when an order is placed, committed when it's paid, released when it's cancelled or lapses; under `deny` a check constraint stops two checkouts taking the last one (eight at once in `crates/cms-core/tests/commerce.rs`), and order-driven changes are keyed so they apply once. The storefront (`/cart`, `/checkout`, `/order`) is plain forms in both themes; the store's admin is Orders, Coupons and stock, and Store settings.

### E16d-02 Pricing pipeline, tax rules + provider hook, shipping, discounts
**Description:** The `commerce.pricing.pipeline@1` steps.
**Acceptance criteria:** Golden totals match a WooCommerce oracle on 50 carts (M9 DoD).
**Test plan:** Oracle goldens.
**Priority:** P0 · **Effort:** 8–10 d (outline)
**Assumptions:** —
**Status:** done 2026-10-27 except the extension points. `crates/cms-commerce`: integer minor units throughout; coupons (percent, fixed cart, fixed product, individual use, sale exclusions), tax by priority with compound rates, zones with postcode patterns, free shipping by minimum or coupon, per-line rounding; matches WooCommerce 11.2.1 on all 50 golden carts. Not built: the tax provider hook (§4.3) and the filter steps site modules attach to (stages 2 and 4); prices entered with tax and rounding at the subtotal are refused rather than priced without goldens.

### E16d-03 Stripe Checkout / Payment Element provider
**Description:** The `commerce.payment-provider@1` contract. Hosted payments only. Idempotent webhooks.
**Acceptance criteria:** Webhook replay is idempotent. A test-mode checkout completes (M9 DoD).
**Test plan:** e2e with Stripe test mode + replay.
**Priority:** P0 · **Effort:** 5–7 d (outline)
**Assumptions:** SAQ-A eligibility is documented, not claimed (C3).
**Status:** done 2026-10-27 for Checkout (the Payment Element isn't built). Hosted session for the exact total with an idempotency key; webhooks verified, stored once by event id, processed by a job through a forward-only status machine; mismatched amounts and payments after a cancel are held and audited; reconciliation on the return page and in the sweep; refunds through Stripe, dashboard refunds picked up once. Keys are sealed and set only after step-up. Checked against a stand-in (`e2e/stripe-standin.ts`); a run against Stripe's test mode needs the owner's keys. The checkout page's CSP allows only Stripe Checkout's origin as a form target. SAQ-A eligibility is stated in Store settings as the merchant's to confirm, not claimed.

### E16d-04 Order emails
**Description:** Order confirmation, refund and shipping emails.
**Acceptance criteria:** Variant product → cart → checkout → order email (M9 DoD).
**Test plan:** e2e.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-27. `commerce.order-confirmation`, `commerce.order-notify` (to the store), `commerce.order-shipped` and `commerce.order-refunded`, each queued once by key, so a replayed webhook sends nothing more.

### E16d-05 WooCommerce importer (HPOS + legacy)
**Description:** Products, variations and `pa_*` attributes, customers, coupons, and order history, from both HPOS and legacy `shop_order` storage.
**Acceptance criteria:** Both storage modes import the fixture store with matching totals.
**Test plan:** Fixture stores in both modes.
**Priority:** P0 · **Effort:** 8–10 d (outline)
**Assumptions:** —
**Status:** done 2026-10-27. `commerce::woo` reads the dump (HPOS or legacy by the store's own option; drift against the other store reported) and imports settings, tax, zones, coupons, customers, simple and variable products with stock, and orders as recorded (checked, never repriced). What has no equivalent is reported: postcode-limited tax, cost formulas, other shipping methods, "any"-value variations, grouped and external products, scheduled sales; restricted coupons come in switched off. `fixtures/woo-store` holds the same 12 orders in each storage; both import to match (`woo_import.rs`, `e2e/tests/commerce/woo-import.spec.ts`). It's an admin action (Store settings, or `POST /api/v1/commerce/import/woocommerce`), not yet a step of the site migration.

### E16d-06 Cart/checkout performance
**Description:** Cart and checkout meet the dynamic-page target (§7).
**Acceptance criteria:** ≥ 1.5k req/s, p95 ≤ 20 ms on the reference box [I: same targets as the logged-in dynamic page].
**Test plan:** A perf scenario.
**Priority:** P1 · **Effort:** 3–4 d (outline)
**Assumptions:** —
**Status:** built 2026-10-27; the measurement waits on the reference box. `scripts/perf/run.sh checkout` seeds a store and 100 priced carts and times the cart page, the checkout page and a cart update against P3.

---

## E16e Parity and scale (M10, ongoing)

These are outline only, one card each when scheduled:

- comments/moderation
- forms builder
- privacy export/erase
- multilingual
- read replicas + multi-node
- tantivy
- TOTP/passkeys
- custom admin components (sandboxed iframe, postMessage bridge)
- SQLite option
- TS guest language
- `wp/v2` read shim
- also from the deferral list: hook inspector, OpenTelemetry export, hash-chained audit, cosign/SBOM, polished installer, full i18n UI

Each card gets acceptance criteria when it is scheduled.
