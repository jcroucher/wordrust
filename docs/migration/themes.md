# Theme conversion and design-from-URL

Expands [PLAN §12.2 and §12.3](../PLAN.md). Milestone **M7** (theme import + design-from-URL), after M6 (visual editor). See also [site.md](site.md) (content block mapping), [ADR-005 composition model](../adr/0005-one-composition-model.md), [ADR-007 licence](../adr/0007-licence.md), [research/wordpress-audit.md §6](../research/wordpress-audit.md#6-block-editor-and-themes-v), [research/licensing.md](../research/licensing.md), [UX: migration wizard](../ux/migration-wizard.md), [UX: visual editor](../ux/visual-editor.md).

Tags: **[V]** verified · **[S]** secondary · **[I]** inference or detail added here.

---

## As built (M7, 2026-10-26)

Code: `crates/cms-themeconv` (with the converted-section library in `library/`), the `tree` setting type in `crates/cms-theme`, the capture tool `e2e/capture/capture.mjs`, and the commands `cms theme convert`, `cms theme generate` and `cms theme design`. Where the build differs from the plan below:

- **Conversion is deterministic code, not the agent.** The converter runs in the builder for uploads (`builder.theme.import`); the agent refines the result afterwards in an ordinary change request.
- **Patterns are evaluated statically, never rendered in the oracle.** A whitelist evaluator handles translation and escaping calls, string concatenation and `printf`/`sprintf`. A pattern with any other PHP is reported as needing the oracle (E16c-03).
- **Converted sections keep nested layout as data.** A `tree` setting holds a validated tree of a closed node vocabulary, so headers, footers and static groups are native sections rather than `legacy-html`. It renders in Rust, and is styled with token classes (the CSP has no `unsafe-inline`).
- **Extraction is deterministic, not a quarantined model.** It reads computed styles, geometry and usage counts, and outputs roles and classifications only (§5's schema). It never sees page text, so prompt injection doesn't apply. Strings in the capture are allow-listed.
- **Safeguards (§5.1).** They run when a theme is generated, and again on every later change through the `design-safety` checks step, using the source's fingerprints kept as `design-source.json`. That file holds hashes and the source's names only.
- **Classic themes** come through render-capture. The capture of Twenty Twenty-One is generated from Docker WordPress and committed, so CI runs no PHP.
- **Not yet:**
  - a capture container for production;
  - style variations offered in the admin (the CLI's `--variation` exists);
  - fluid sizes without explicit `min`/`max`;
  - per-corner radii, duotone filters and block `css` strings (all reported);
  - featured images in post lists;
  - previous/next post links;
  - comments.

## 1. Target format (recap of PLAN §9)

```
themes/<id>/{theme.toml, tokens.json, templates/*.json, sections/*.jinja, blocks/*.jinja,
             layouts/, snippets/, assets/, locales/, overrides.json}
```

- `tokens.json`: colour, type, spacing, radii, breakpoints. Emitted as CSS custom properties.
- `templates/*.json`: ordered section lists.
- `sections/*.jinja`: minijinja with a schema front-matter block (settings, blocks, slots, **cacheability**).
- `overrides.json`: visual-editor scoped styles keyed by `data-cms-id`.
- Converted themes are **ordinary themes** afterwards: editable visually and by chat (C7).

All conversion runs in the `sandbox`. Theme PHP is never executed outside the oracle (ADR-006).

---

## 2. Block theme conversion

Input: the theme directory (zip or from the DB-dump run's `wp-content/themes/<slug>`), plus user customisations from the source DB (`wp_global_styles`, `wp_template`, `wp_template_part` posts, which override the files [V audit §6]).

### 2.1 `theme.json` → `tokens.json`

`theme.json` schema v3 (`LATEST_SCHEMA = 3`), top-level keys `blockTypes`, `customTemplates`, `description`, `patterns`, `settings`, `slug`, `styles`, `templateParts`, `title`, `version` [V audit §6]. Older v1/v2 files are upgraded first using the documented key migrations [I].

Merge order before mapping: core defaults (from the oracle) → theme `theme.json` → child theme → `wp_global_styles` user post → selected style variation (`styles/*.json`) [I].

| `theme.json` path | Target | Notes [I unless stated] |
|---|---|---|
| `settings.color.palette[]` `{slug,color,name}` | `tokens.color.<slug>` | slug kept so `var:preset\|color\|<slug>` references in content resolve (site.md §5.1) |
| `settings.color.gradients[]` | `tokens.gradient.<slug>` | |
| `settings.color.duotone[]` | `tokens.duotone.<slug>` | rendered as SVG filters only if used |
| `settings.typography.fontFamilies[]` (+ `fontFace[]`) | `tokens.font.<slug>` + `assets/fonts/` | font files copied only after the licence check (§2.5) |
| `settings.typography.fontSizes[]` (incl. `fluid`) | `tokens.fontSize.<slug>` | fluid → `clamp()` |
| `settings.spacing.spacingSizes[]` / `spacingScale` | `tokens.space.<slug>` | scale expanded to explicit steps |
| `settings.layout.contentSize` / `wideSize` | `tokens.layout.content` / `tokens.layout.wide` | |
| `settings.shadow.presets[]` | `tokens.shadow.<slug>` | |
| `settings.border.*` presets / radius | `tokens.radius.*` | |
| `settings.custom.*` | `tokens.custom.*` | passes through as CSS vars |
| `settings.*` feature flags (`appearanceTools`, `color.custom`, …) | editor capability flags in `theme.toml` | limits what the visual editor offers |
| `styles.color` / `styles.typography` / `styles.spacing` (root) | base styles in `assets/theme.css` referencing tokens | |
| `styles.elements.{link,heading,h1–h6,button,caption,cite}` | element styles | `:hover`/`:focus` states preserved |
| `styles.blocks.<core/name>` | default style of the mapped section/block (site.md table) | unmapped block types → report |
| `styles.variations` / block style variations | section `style` setting options | |
| `customTemplates[]` | additional `templates/<name>.json` + label | assignable per page |
| `templateParts[]` `{name,area}` | `layouts/` parts with area (`header`, `footer`, `uncategorized`) | area also from the `wp_template_part_area` taxonomy [V audit §6] |
| `patterns[]` (directory slugs) | pattern fetch list → section presets (§2.3) | remote directory fetch only through the egress proxy, with approval [I] |
| `blockTypes` | ignored, reported | |
| `title`, `slug`, `description`, `version` | `theme.toml` | name changed if it contains a trademark (licensing) |

### 2.2 Templates and parts → JSON templates and sections

`templates/*.html` and `parts/*.html` are block markup [V audit §6]. They are parsed with the same tokenizer as content ([site.md §5.1](site.md#51-blocks--sections--tiptap-ast)).

- Top-level blocks → sections. `core/template-part` → a layout slot referencing the converted part.
- `core/query` + `core/post-template` → a list section with a **declared query** (post type, order, per-page, taxonomy filters, `inherit` → the route's main query). Pagination blocks → the section's pagination setting.
- `core/post-*` blocks → fields bound to the page context.
- `core/navigation` → a menu slot; `core/site-*` → snippets.

Template name mapping (WordPress hierarchy names → our templates) [I]:

| WordPress template | Target | Route / object binding |
|---|---|---|
| `index` | `index.json` | fallback |
| `home` | `blog.json` | posts index |
| `front-page` | `front-page.json` | `/` |
| `single`, `single-{post_type}`, `single-{post_type}-{slug}` | `<type>.json`, `<type>.<slug>.json` | object detail route |
| `page`, `page-{slug}` | `page.json`, `page.<slug>.json` | |
| `archive`, `archive-{post_type}` | `archive.json`, `archive.<type>.json` | type archive |
| `category`, `tag`, `taxonomy-{tax}`, `taxonomy-{tax}-{term}` | `term.json`, `term.<tax>.json` | term archive |
| `author`, `date` | `author.json`, `date.json` | |
| `search` | `search.json` | FTS |
| `404` | `404.json` | |
| `attachment` | reported; media pages are not routed by default [I] | |
| `privacy-policy`, `embed` | reported | |

### 2.3 Patterns → section presets

- `patterns/*.php` files have a header comment (Title, Slug, Categories, Block Types) and **PHP** bodies (often translation calls or `get_template_directory_uri()`). We do **not** interpret the PHP; each pattern is rendered once in the **Playground oracle** and the resulting block markup is captured [I].
- Captured markup → a **section preset**: a named, pre-filled section list the editor can insert.
- Synced patterns (`wp_block` posts) are content, not theme: they become shared sections ([site.md §5.5](site.md#55-id-remap)).

### 2.4 Assets

- `style.css` and theme CSS are **not copied verbatim** into the new theme by default; the generated theme gets its CSS from tokens + section styles. Original CSS, images and JS are reused **only if the licence allows it and the user confirms** (PLAN §12.2).
- Per the SFLC opinion, theme PHP is GPL-derived while images and CSS may carry other licences [V licensing]. Each reused asset records its licence in `theme.toml` `[[assets]]` [I].
- Theme JS is not imported automatically. Island JS needs review and runs under a hashed CSP (ADR-005).

### 2.5 Fonts

- `wp_font_family`/`wp_font_face` posts and theme `fontFace` files are inventoried with their licence (from font metadata or `readme`). OFL/Apache fonts are copied; others need user confirmation; remote font URLs (e.g. a hosted font service) are never hot-linked, only downloaded with approval [I].

### 2.6 Accuracy target

M7 DoD: **Twenty Twenty-Five converts with ≥ 90% of templates mapped**. "Mapped" = every top-level block in the template became a native section, not `legacy-html` [I: definition].

---

## 3. Classic theme render-capture

Classic themes use the PHP template hierarchy [V audit §1], which we do not emulate (PLAN §3: import its *output*). Pixel-perfect conversion is a non-goal (PLAN §2).

Pipeline:

1. **Oracle up:** Playground CLI (or the `wordpress` Docker image) in the sandbox, no egress, with the classic theme (and child theme) active and the **staging content** loaded (the migrated site's content, or a fixture set if migrating the theme alone) [I].
2. **Capture set:** one URL per template type that exists on the site — front page, posts index, single post, page, each CPT single/archive, category, tag, author, date, search, 404 — plus a sample of distinct page templates [I].
3. **Capture per URL, at 3 breakpoints** (e.g. 375 / 768 / 1440 px [I]) with Playwright:
   - serialised DOM and computed styles of landmark regions (`header`, `nav`, `main`, `aside`, `footer`);
   - full-page screenshot;
   - CSS custom properties, colour and font usage histogram;
   - menu locations and widget areas (sidebar contents, reported);
   - asset list with URLs and sizes.
4. **Extraction:** a **quarantined model** (tool-less, schema-constrained JSON, PLAN §10.6) turns the capture into an abstract layout description: regions, grid, spacing scale, palette roles, type pairing, component inventory (cards, hero, pagination, comments, search form).
5. **Generation:** the agent generates an **original minijinja theme** (tokens, templates, sections) in a change request. Original assets are reused only if the licence allows it and the user confirms (PLAN §12.2).
6. **Verification:** capture the new theme against the same URLs; visual diff and axe diff go into the compatibility report. The new theme must meet WCAG 2.2 AA with 0 serious axe issues (E06 target) [I].

Not converted: Customizer settings (beyond colours/logo values that can be read from `theme_mods_<slug>` [I]), widgets (deferred; listed), `functions.php` behaviour (hooks, shortcodes, CPT registration → [plugins.md](plugins.md)), WooCommerce template overrides (`woocommerce/*.php`, [commerce.md](commerce.md)).

M7 DoD: **Twenty Twenty-One converts via render-capture, with a gap report.**

---

## 4. Compatibility report

Produced by both paths and attached to the theme change request.

| Section | Contents |
|---|---|
| Summary | source theme + version + licence; path (block / render-capture); templates mapped / partial / unmapped (%); tokens mapped (%) |
| Templates | per template: status, sections created, `legacy-html` count, unmapped block types, bound queries |
| Parts and menus | header/footer/sidebar parts; menu locations → menu slots |
| Tokens | each palette/size/spacing/font entry → token, or "dropped (unused)" |
| Patterns | patterns → presets; failures |
| Assets | each reused asset with licence and user confirmation; each asset *not* reused and why |
| Fonts | family, licence, action (copied / needs confirmation / replaced with fallback) |
| Not migrated | widgets, Customizer options, `functions.php` features, theme JS, Woo overrides — each with a suggested path (plugin conversion, native module, manual) |
| Quality | visual diff per URL and breakpoint (render-capture only), axe diff, Lighthouse delta |
| Manual steps | ordered checklist for the user |

Format: `theme-report.json` + HTML view, same shape conventions as [site.md §10](site.md#10-report-format) [I].

---

## 5. Design-from-URL

User says "make mine look like this site" (brief §8.2). PLAN §12.3 steps, expanded:

| # | Step | Detail |
|---|---|---|
| 1 | **Fetch public pages only** | in the sandbox browser, honouring `robots.txt`. The user supplies 1–5 URLs on one site [I]. No cookies, no credentials, no stored sessions. Rate-limited (e.g. ≤ 1 req/s, ≤ 20 pages [I]) through the egress proxy |
| 2 | **Quarantined extraction** | a tool-less model with schema-constrained output extracts **abstract attributes only**: grid, spacing, palette roles, type pairing, component inventory (JSON below). Fetched pages are untrusted input (prompt injection, PLAN §10.6) |
| 3 | **Generate an original theme** | the agent writes tokens + templates + sections from the abstract JSON and the user's own content, in a normal change request with preview |
| 4 | **No copying** | never copy images, logos, text or verbatim CSS |
| 5 | **Trademark / impersonation check** | before preview |
| 6 | **Rights-cleared assets** | ask the user for their own logo, images and copy |

Extraction schema (example) [I]:

```json
{
  "layout": {"max_width_px": 1200, "grid_columns": 12, "gutter_px": 24, "header": "logo-left-nav-right", "footer_columns": 4},
  "spacing_scale_px": [4, 8, 16, 24, 40, 64],
  "palette_roles": {"background": "light-neutral", "text": "near-black", "primary": "saturated-blue", "accent": "warm-orange", "contrast_ratio_text_bg": 14.2},
  "type": {"heading": {"classification": "geometric-sans", "weight": 700, "scale_ratio": 1.25}, "body": {"classification": "humanist-sans", "size_px": 18, "line_height": 1.6}},
  "components": ["hero-split", "logo-strip", "card-grid-3", "testimonial", "pricing-table-3", "faq-accordion", "cta-band"],
  "density": "airy", "corner_radius": "medium", "imagery": "photographic-people"
}
```

Note: the extraction carries **roles and classifications**, not the site's hex values, font names, text or image URLs. The generator picks its own concrete palette and fonts that satisfy the roles and WCAG contrast [I].

### 5.1 Safeguards

| Risk | Safeguard |
|---|---|
| **Copyright** | output never includes fetched images, logos, text or CSS (PLAN). Enforced by a **test** in the checks gate: no remote asset URLs, no file whose hash matches a fetched asset, no text n-gram overlap above a threshold with fetched text, no CSS rule blocks copied verbatim (M7 DoD: "no remote assets or verbatim copy") [I: method] |
| **Trademarks** | the extraction schema has no field for names, logos or slogans. The impersonation check compares the generated site's name, logo, favicon and title against the source's brand strings [I] |
| **Terms of access** | `robots.txt` honoured (PLAN). If the site's terms visibly forbid automated access, or a bot challenge appears, fetching stops and the user is told [I]. The user attests they are allowed to view the pages [I] |
| **Login-protected content** | public pages only (PLAN). A URL that returns 401/403, redirects to a login form, or shows a paywall is skipped and reported; the browser never submits credentials [I] |
| **Impersonation** | blocked when the user's site name/domain resembles the source brand, or the combination of layout + palette roles + component order would be near-identical to the source (similarity threshold) [I]. The user must supply their own brand assets (step 6). A site whose purpose looks like phishing a known brand is refused [I] |
| **Licensed imagery** | images in the preview are the user's uploads or neutral placeholders; never stock or fetched imagery [I] |
| **Prompt injection** | quarantined reader, no tools, schema-validated JSON only; the agent never sees the raw page (PLAN §10.6) |
| **Privacy** | screenshots and DOM captures stay in the sandbox and are deleted after extraction [I]; they are not sent to the LLM provider unless the data-exposure panel says so and the user agrees (PLAN §10.5) [I] |

The safeguards outcome (pass/fail per check) is shown on the change request card and included in the compatibility report.
