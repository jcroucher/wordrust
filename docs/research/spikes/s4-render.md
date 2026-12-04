# S4 verdict: sections, JSON templates and the Tiptap renderer (E00-11, E00-12)

- **Date:** 2026-10-13.
- **Code:** [`spikes/s4-render/`](../../../spikes/s4-render/). It's throwaway; `./run.sh test`, `./run.sh bench` and `./run.sh goldens` reproduce everything below.
- **Stack:**
  - Rust: minijinja 3.0.0 (features `fuel`, `json`, `serde`), toml 1.1.8, serde_json 1.0.154, insta 1.49.0, Rust 1.98.0.
  - Goldens: `@tiptap/html`, `@tiptap/starter-kit`, `@tiptap/extension-image` and `@tiptap/core`, all **3.31.4** (latest on npm, 2026-09-30 [V]), run under Node 20.
- **Machine:** Apple-silicon Mac, 8 logical CPUs. Other spikes were running at the same time, so timings vary by about ±30% between runs. The numbers below are the better runs; treat them as order-of-magnitude inputs to S6.

## Verdict

**Pass.** Both cards meet every acceptance criterion.

- **The rich-text gap is smaller than budgeted.** The Rust renderer matches `@tiptap/html` byte for byte on all 34 hand-written fixtures and on 300 seeded random documents. It's about 330 lines with no dependencies beyond serde. Of the ~1 week budgeted for this gap in PLAN §4 and R8, the core node set took well under a day [I].
- **The section model works as designed.** It covers TOML front-matter in a minijinja comment, JSON templates as ordered section lists, schema-validated settings, and declared queries deduplicated and batched once per page.

## E00-11: minijinja sections and JSON templates

| Criterion | Result |
|---|---|
| A 5-section page renders from a JSON template | **Pass.** `theme/templates/home.json` renders the sections hero, featured-event, upcoming-events, rich-text and latest-articles (insta snapshot `s4a__five_section_page_renders_from_json_template.snap`) |
| A runaway loop stops on fuel with a typed error | **Pass.** A nested `range(100000)` loop returns `RenderError::OutOfFuel { section }` in under 500 ms |
| An undefined variable errors | **Pass.** A typo `section.settings.headng` returns `RenderError::Undefined` under `UndefinedBehavior::Strict` |
| `<script>` in a setting is escaped | **Pass.** It renders as `&lt;script&gt;`. Query results are escaped too |
| Declared queries run once per request, not per section | **Pass.** 3 declared query instances, 2 of them identical, produce **1 batch with 2 queries** |
| Extra (not in the card) | Unknown setting keys, out-of-range values, disallowed block types and unknown front-matter keys all fail validation. Cacheability comes from front-matter and defaults to `none`. A recursive macro stops at the recursion limit (64) |

**Render time (input to S6).** The 5-section home page is 1.46 KB of HTML. Compiled templates are cached; each measurement includes settings validation, query planning, the fake batch and rendering.

| Measure | p50 | p99 | p99.9 |
|---|---|---|---|
| Whole page | **125 µs** (167 µs in a busier run) | 840 µs | 1.6 ms |
| Single-section page | 15.5 µs | 162 µs | — |

The fake executor's own JSON construction accounts for about 14 µs of the page figure.

The S6 target for an uncached article page is p95 ≤ 15 ms, so rendering uses about 1% of it [I]. The remaining time is mostly the serde_json → minijinja `Value` conversion of the context [I, not profiled]. Building the context directly as minijinja `Value`s is the obvious optimisation, if S6 needs it.

**Fuel.** The real home page needs **144 fuel per section** at minimum (found by binary search). The spike budget is 50,000 per section, about 350× headroom, and it stops a runaway loop in milliseconds.

## E00-12: `cms-richtext` vs `@tiptap/html`

| Criterion | Result |
|---|---|
| ~30 fixture docs covering headings, lists, links, marks, code, blockquote, image and hard break | **34 fixtures.** They also cover nested and multi-paragraph lists, `start`, marks on hard breaks, adjacent marks, escaping, Unicode, whitespace, and unsafe/null link attributes |
| 100% equal after whitespace normalisation | **34/34 byte-equal** with no normalisation needed. A further **300/300** seeded random docs (`goldens/random_docs.py`, seed 7) are byte-equal too. **0 mismatch classes** |
| Throughput | `29-mixed-article` (1.4 KB of JSON): render p50 **0.71 µs** (p99 0.92). Parse + render p50 **7.4 µs** (p99 38). A busier run gave 3.0 / 31 µs. Parsing JSON dominates, so the per-field-version HTML cache in PLAN §7 is still worth having, but it isn't critical |

### Tiptap behaviours the renderer has to copy (all verified by goldens)

1. **Marks are ordered by schema rank, not JSON order.** Link has priority 1000, so it's always outermost. After that the order is bold, code, italic, strike, underline. For example, `[bold, link]` renders as `<a><strong>…</strong></a>`.
2. **Adjacent text nodes share open marks** (ProseMirror `DOMSerializer`). For example, `a`(bold) `b`(bold+italic) `c`(italic) renders as `<strong>a<em>b</em></strong><em>c</em>`. Marks on `hardBreak` nodes count too.
3. **Escaping.** Text escapes `& < >`; attributes escape `& "`. Quotes in text and `<` in attributes are left as-is.
4. **Link defaults.** Links get `target="_blank" rel="noopener noreferrer nofollow"` by default, including **internal links** such as `/events`. Explicit `null` removes the attribute. Attribute order is `target`, `rel`, then `href`.
5. **Unsafe link schemes render `href=""`.** For example, `javascript:` and `data:`. Tiptap's `isAllowedUri` allows relative URLs plus `http(s)`, `ftp(s)`, `mailto`, `tel`, `callto`, `sms`, `cid` and `xmpp`.
6. **Optional attributes are omitted when null.** Ordered lists print `start` only when it isn't 1. Code blocks print `class="language-x"` only when a language is set. Images print only the non-null `src`, `alt` and `title`.

## Findings that change the docs

1. **Tiptap's link default is wrong for a CMS.** Every link, internal ones included, gets `target="_blank"` and `rel="nofollow"`, which hurts SEO and UX on internal links. Byte parity with `@tiptap/html` therefore can't be the production goal for links.
   - Proposal: configure the Link extension in the admin editor with `HTMLAttributes: { target: null, rel: null }`.
   - Have `cms-richtext` add `rel="noopener"` only to external `target="_blank"` links.
   - Keep the golden test, but generate the goldens with the same extension configuration the admin uses [I].
2. **minijinja's HTML auto-escape escapes `/` as `&#x2f;` and `'` as `&#x27;`.** That's valid HTML but noisy in URLs. The spike's `url` filter validates the scheme, attribute-escapes, and returns a safe string. The core `url` filter must do the same, or every `href` grows.
3. **`UndefinedBehavior::Strict` also fails on undefined values in `{% if %}`.** For example, `{% if ev.venue %}` where `venue` is missing. Two things make Strict workable:
   - Core always serialises query results with explicit `null`s, not missing keys.
   - Settings are filled with schema defaults before rendering.

   Templates then test `is not none`. If that proves too strict for agent-written templates, `SemiStrict` is the fallback; it allows the undefined `if` but still fails on printing and iteration.
4. **minijinja 3.0 feature names.** `serde` is not a default feature in 3.0 (`Value: Serialize` and `value::Serde` need it), and there is no `loader` feature. Pin `features = ["fuel", "json", "serde"]` in E06-01.
5. **Fuel is per render call.** The core renders each section as its own template call, so the budget is per section, not per page. The per-page cost is bounded by the section count (`blocks.max` and the template's length). E06-01 should state the per-section budget. A starting value of 50,000 leaves about 350× headroom on real sections.
6. **Query dedupe needs canonical arguments.** The spike keys queries on the name plus canonical JSON of the arguments (BTreeMap order). E06-03 should use the same rule, so that two sections asking for the same data share one query (as featured-event and upcoming-events did here).
7. **An unknown node type is a hard parse error** in the prototype, because the serde enum has no catch-all variant. Production needs a policy, for example rendering the children of an unknown node and logging, or a `legacy-html` node. Content from WordPress import or from future Tiptap extensions will hit this [I].

## Open

- **Extensions beyond StarterKit + Image** (tables, task lists, text alignment, custom CMS nodes such as embeds and buttons) weren't covered. Each needs goldens before the admin enables it.
- **Golden configuration.** Re-run the goldens with the admin's real extension configuration once E04-03 sets it (finding 1).
- **Rich-text caching.** Measure the per-field-version rich-text HTML cache in S6 against parse + render (7–31 µs) to decide whether it's worth its invalidation cost.
- **Layouts, slots, `render_block` and the i18n/date filters** were out of scope for this spike (E06-04, E06-05).
