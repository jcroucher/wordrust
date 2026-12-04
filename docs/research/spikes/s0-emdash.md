# S0 verdict: EmDash design study (E00-01)

- **Date:** 2026-10-13.
- **Source:** `github.com/emdash-cms/emdash` at commit `465e136a` (2026-10-13), MIT [V]. Read from the source and the in-repo docs:
  - `packages/plugin-types/src/capability-descriptions.ts`
  - `docs/src/content/docs/reference/mcp-server.mdx`
  - `docs/src/content/docs/migration/from-wordpress.mdx`
- **Not run.** Running EmDash's importer on our fixture WXR is pending until the M5 fixture exists (see [Open](#open)).

## Verdict

EmDash's capability vocabulary is finer-grained than our draft in three useful places: publish vs write, media bytes vs metadata, and page-fragment injection. Its MCP and import design confirm several of our choices. Its MCP server lets a token change schemas directly, which is the main design difference: we route schema changes through change requests (C11). No ADR changes. Five vocabulary changes are recommended for `docs/extension-api.md` §4 (below).

## Capability mapping

EmDash capability names are quoted verbatim from `capability-descriptions.ts` [V].

| EmDash | Ours today | Decision | Reason |
|---|---|---|---|
| `content:read` | `objects:<t>:r` | **Adapt** (keep ours) | Ours is per type, which is narrower. EmDash grants all content. |
| `content:write` | `objects:<t>:rw` | **Adapt** (keep ours) | Same reason. |
| `content:publish` | (none; publish is a write) | **Adopt** as `objects:<t>:publish` | Publishing is a distinct, user-visible act (it triggers `content.<t>.published@1`, caches and feeds). Splitting it lets a module edit drafts without making anything public. |
| `content:restore`, `content:revisions:read` | (none) | **Adapt**: fold into `objects:<t>:rw` / `:r` | Too fine for the MVP. Revisions are core-owned. Revisit if a module needs revision history. |
| `schema:read` | (implicit through the registry) | **Adopt** as `schema:r` | Make it explicit, so modules that introspect types show up in the capability diff. |
| `taxonomies:read` / `taxonomies:write` | `objects:core.tag:r/rw` | **Reject** | Terms are typed objects in our model (PLAN §3), so the generic object grant covers them. |
| `media:read`, `media:write` | (none) | **Adopt** as `media:r` / `media:rw` | Media isn't an object type in our draft; it needs a grant. |
| `media:bytes:read` vs `media:metadata:write` | (none) | **Adopt** the split: `media:bytes:r` | Reading file bytes (private media, EXIF before stripping) is a bigger privilege than reading metadata. Matters for PII flags. |
| `comments:read`, `comments:moderate` | (none; comments are M10) | **Defer** to M10 | Reuse the names when comments land. |
| `users:read` | `objects:core.user:r` | **Adapt** (keep ours) | Equivalent. User *writes* stay core-command-only in both. |
| `redirects:read` / `redirects:write` | (none; routes are core) | **Adopt** as `routes:r` / `routes:rw` | SEO and redirect modules (Redirection T0/T2) need it. |
| `network:request` + `allowedHosts` | `http:<host>` | **Adapt** (keep ours) | Same idea. Ours puts the host in the capability string, so the diff is visible at approval. |
| `network:request:unrestricted` | (none) | **Reject** | Never offered. Every egress host goes on an allow-list and needs approval (PLAN §10.7). |
| `email:send` | `email:send` | **Adopt** (identical) | Already the same. |
| `hooks.email-transport:register`, `hooks.email-events:register` | contracts `email.transport@1` / events | **Adapt** | Hooks are typed contracts declared in `provides`/`subscribes`, not capabilities. |
| `hooks.page-fragments:register` ("Inject script or style fragments into rendered pages") | theme slot contributions (`wp_head` mapping, §8.4) | **Adopt** as `render:inject` | Injecting scripts into every page is a security-relevant privilege (CSP, PCI script integrity). It should appear in the capability diff, not hide in a theme. |
| `hooks.content-policy:register` | interceptor `content.before-save@1` | **Adapt** | Covered by interceptors. |
| `admin.editor-draft:read/patch` | (M6 visual editor) | **Defer** | Revisit with E16 admin components. |

**Human-readable descriptions.** EmDash ships a label and a description for every capability, e.g. "Make network requests: Connect to the publisher-declared external hosts". **Adopt.** The approval UI needs these to fight approval fatigue (R10). Add a `label`/`description` table to the registry (E08-02).

## MCP design

| EmDash | Ours | Lesson |
|---|---|---|
| Bearer only; session cookies don't authenticate MCP [V] | Same (PAT, later OAuth) | Confirms ADR-010. |
| PATs carry the prefix `ec_pat_` [V] | No prefix specified | **Adopt** a prefix (`wrpat_`, as implemented in S5), so gitleaks and GitHub secret scanning can spot leaked tokens. Affects E13-03. |
| Scope ∩ role: "a scope never grants a permission the user does not have" [V] | Same, effective = caller ∩ token scope | Confirms. |
| The consent page lets users remove requested scopes, and an empty grant is refused [V] | Not specified | **Adopt** for M4 (E13 OAuth cards). |
| OAuth 2.0 Device Authorization Grant for CLI clients [V] | Not planned | **Consider** for M4. Useful for `cms` CLI login against a remote site [I]. |
| About 70 granular tools, including `schema_create_collection`, `schema_delete_field` and `content_permanent_delete` [V] | Tools come from the registry. Schema changes go through change requests (C11). | **Keep ours.** Direct schema edits over MCP bypass tests, approval and release. Destructive tools (`*_permanent_delete`) need MRTR confirmation in M4. |
| `content_compare` (live vs draft), `content_discard_draft` [V] | Not in the MCP tool list | **Adopt** as queries/commands once revisions land (E04). |

## WordPress import lessons

- **Exporter plugin path.** An "EmDash Exporter" WordPress plugin, authorised through WordPress application passwords, gets much more than WXR: custom meta, ACF values, Yoast and Rank Math SEO, comments, menus and site settings. A plain URL "only probes the public WordPress REST API … it cannot perform a direct REST import" [V].
  - **Adapt for M5.** Our plan reads a DB dump or WXR. A small GPL exporter plugin would be the easiest path for non-technical users, who can't produce a DB dump [I]. Add it as an option to `migration/site.md`; it stays GPL and outside core (ADR-007).
- **Same choices as ours.**
  - `wp_block` → sections, which matches ADR-005.
  - Gutenberg/classic → a structured AST (Portable Text there, Tiptap JSON here).
  - Every complex block, shortcode or page-builder item is flagged for review. That matches our "unsupported items listed in the report" criterion.
- **Partial imports.** EmDash documents "retry a partial import" and warns not to retire the origin until counts, errors, media and links are verified [V]. Our M5 should make retries idempotent and resumable, using the migration journal (E10-09) [I].
- **Media fetch safety.** Redirects to private addresses fail individually [V]. Our media fetch goes through the egress proxy and should use the same SSRF rule (already in the threat model).

## UX lessons (≥ 3, with epics)

1. **A plain-language label for every capability** in install and approval dialogs (E07-06 change-request card, E08-02 registry).
2. **Consent with removable scopes** for MCP/OAuth (E13 M4 cards).
3. **A visual schema builder** in the admin. EmDash has one; ours generates CRUD from TOML. For non-technical users, a schema form that writes the TOML and opens a change request is worth adding in M6/M10 [I] (E16).
4. **Import troubleshooting built into the wizard:** "XML cannot be parsed", "collection is incompatible", "media URLs fail". Use these as the M5 report's error categories (E14 report UI).

## Recommended doc changes

1. `extension-api.md` §4 capability table: add `objects:<t>:publish`, `schema:r`, `media:r` / `media:rw` / `media:bytes:r`, `routes:r` / `routes:rw` and `render:inject`. State that unrestricted network access is never offered.
2. E08-02: the registry carries a `label`/`description` for each capability.
3. E13-03: PAT prefix `wrpat_` (working name; applied).
4. `migration/site.md`: an optional WordPress exporter plugin as a source (GPL, outside core).

## Open

- **Run the EmDash importer** on the M5 fixture WXR and record the gaps. This needs `pnpm` and a local EmDash; do it when E14's fixture exists.
- **EmDash's sandbox depends on Worker Loader / `workerd`**, which is why ADR-001 rejected that route. Not re-litigated.
