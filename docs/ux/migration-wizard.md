# Migration wizard

Source: [PLAN §13](../PLAN.md#13-ux-flows-wireframe-descriptions-in-docsux) and [§12.1](../PLAN.md#121-site-migration-pipeline). Spec: [../migration/site.md](../migration/site.md). Related: [../migration/themes.md](../migration/themes.md), [../migration/plugins.md](../migration/plugins.md), [../migration/commerce.md](../migration/commerce.md), [plugin-converter.md](plugin-converter.md). Milestone M5 (basic), widened in M7–M9.

## Purpose

The wizard guides a user through moving a WordPress site onto wordrust with dry runs and honest per-URL reporting. It has six steps (PLAN §13):

**Source → Inventory → Mapping → Dry run → Report → Cutover**

Nothing touches production until Cutover. The wizard makes the tiered promise explicit: basic editorial sites first, everything unsupported listed (R12).

## Wireframe

```
┌ Import from WordPress ────────────────────────────────────────────────────────┐
│ ① Source ─ ② Inventory ─ ③ Mapping ─ ④ Dry run ─ ⑤ Report ─ ⑥ Cutover        │
├───────────────────────────────────────────────────────────────────────────────┤
│ ③ Mapping                                                          [Save plan]│
│ ┌ Content types ───────────────────────┬ Target ────────────┬ Status ───────┐ │
│ │ post (812)                           │ core.article     ▾ │ ✓ mapped      │ │
│ │ page (54)                            │ core.page        ▾ │ ✓ mapped      │ │
│ │ event (CPT UI, 120)                  │ + new type events… │ ⚠ review      │ │
│ ├ Fields ──────────────────────────────┼────────────────────┼───────────────┤ │
│ │ _yoast_wpseo_metadesc               │ seo.description    │ T0 Yoast      │ │
│ │ acf: speakers (repeater)             │ json → list<ref> ▾ │ T0 ACF        │ │
│ │ _elementor_data                      │ legacy-html        │ ✗ T3 report   │ │
│ ├ Plugins ─────────────────────────────┼────────────────────┼───────────────┤ │
│ │ Contact Form 7 (+ Flamingo)          │ forms module       │ T0 importer   │ │
│ │ table-of-contents-plus               │ convert → T1       │ [Convert ▸]   │ │
│ │ WooCommerce                          │ commerce (M9)      │ T3 [details]  │ │
│ └──────────────────────────────────────┴────────────────────┴───────────────┘ │
│ Users: 34 (hashes from DB dump ✓)  ☐ Send reset email to users we can't verify│
│                                        [‹ Back]          [Start dry run ›]    │
└───────────────────────────────────────────────────────────────────────────────┘
```

**Steps**

1. **Source.** Pick one of:
   - WXR file
   - REST + application password
   - DB dump + uploads
   - live install with permission (PLAN §12.1)

   The wizard warns that WXR has no password hashes, options or plugin tables, and suggests a DB dump to bring those over.
2. **Inventory.** WordPress version, content counts by type and status, users, CPTs, taxonomies, meta keys, media, plugins with their tier (T0–T3), themes, settings and integrations. Plugins are tagged with how they will be handled.
3. **Mapping.** An editable plan: CPT → type, meta → field, plugin data → T0 importer. Theme handling links to [../migration/themes.md](../migration/themes.md). Plugin conversion opens [plugin-converter.md](plugin-converter.md).
4. **Dry run.** Imports into a staging DB. Transforms run: blocks → sections/AST, unknown blocks → `legacy-html`, shortcodes → mappers or flagged, `wpautop`, URL rewriting and ID remapping. Media is fetched, deduped and given variants. Then the parity tests run.
5. **Report.** Per URL: status, title, canonical, meta description, h1, links, images, redirects, forms, axe diff, Lighthouse delta and an optional visual diff.
6. **Cutover.** A delta import, the DNS switch with `legacy.<domain>` kept, the strangler for unmigrated paths, and the cut-back plan (cut-back = DNS revert).

## States

| State | What the user sees / can do |
|---|---|
| Source validating | Connection or file checks. Errors are specific (bad app password, WXR parse error at line N [I]). |
| Inventory ready | Summary cards plus a "What we can't bring over" list up front. |
| Mapping incomplete | Rows that need a decision are flagged ⚠. The dry run is allowed, and unmapped items fall back to `ext jsonb` or `legacy-html` and are reported [I]. |
| Mapping creates new types | The new schema TOML is shown. Applying it is a change request (any migration needs approval, PLAN §10.7). |
| Dry run running | A per-phase progress bar with counts. It is resumable if interrupted [I]. |
| Dry run done | Preview link to the staging site and a jump to the Report. |
| Report: acceptance met | Badges for the basic editorial criteria: 100% of published posts, pages and attachments; 100% of URLs 200/301; titles and meta descriptions match; 0 broken internal links; every unsupported block or shortcode listed. |
| Report: gaps | Filterable per-URL table. "Fix mapping" returns to step 3. Re-running the dry run is idempotent. |
| Cutover planned | A checklist: delta import window, DNS TTL lowered [I], `legacy.<domain>` host, strangler rules for unmigrated paths, rollback = DNS revert. |
| Cut over | Monitoring of the strangler hit counts for legacy paths, and [Cut back] instructions. |
| Cut back | The DNS revert procedure. wordrust keeps the imported data for another attempt. |

## Edge cases

The edge cases follow the audit checklist in [../research/wordpress-audit.md §(d)](../research/wordpress-audit.md); the full list is in [../migration/site.md](../migration/site.md).

- **Serialized PHP containing objects** is refused by the safe unserializer and reported, never executed.
- **Mojibake:** detect utf8 vs utf8mb4 double-encoding and offer a fix per table [I].
- **Zero dates:** a `post_date_gmt` of `0000-00-00` is derived from `post_date` plus the site timezone, and the conversion is noted in the report.
- **Absolute URLs:** http, https and www variants are all rewritten. `guid` is never rewritten.
- **Blocks from plugins that are no longer installed**, and dynamic blocks with empty saved HTML, become `legacy-html` or are flagged.
- **Multisite:** import one site of the network (PLAN §3 capability map). Show the `wp_N_` prefix picker.
- **Media:** `-scaled` originals, missing sub-sizes and media offloaded to S3/CDN all have an option to fetch from the CDN URL.
- **Users:** username and email collisions; reset email is opt-in only; users whose hash can't be verified are listed.
- **Live install access** is revocable. Show what was read [I].

## Accessibility notes (WCAG 2.2 AA)

- **Stepper:** an `ol` with `aria-current="step"`. Completed steps can be revisited. Step changes move focus to the step `h2`.
- **Mapping table:** a real `table` with header cells. Selects have accessible names tied to the source row ("Target for post"). Status is text plus an icon (✓ mapped / ⚠ review / ✗ unsupported).
- **Live regions:** dry-run progress uses `role="progressbar"` with `aria-valuenow`/`aria-valuetext` ("Media: 412 of 1,030"), plus throttled polite announcements on phase changes [I].
- **Report:** filters update the result count in a polite live region. Visual-diff images have text summaries ("4% pixels differ, header area").
- **Error prevention:** cutover and cut-back steps need explicit confirmation and are reversible (3.3.4).
- **Redundant entry:** source connection details aren't asked for again in later steps (3.3.7).
- **Target size ≥ 24 px. Reduced motion:** no animated progress shimmer.
