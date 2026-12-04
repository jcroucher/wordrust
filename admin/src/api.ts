// Typed client for the cms REST API (docs/slices/content-slice.md, "REST API").
// This is the only module that calls fetch.

export const API_BASE = '/api/v1'

export type Role = 'admin' | 'editor' | 'author' | 'subscriber'
/** Roles staff can hold (the admin's role pickers). Subscribers come from registration. */
export const STAFF_ROLES: Role[] = ['author', 'editor', 'admin']
export type UserStatus = 'active' | 'unverified' | 'deactivated'
export type Status = 'draft' | 'scheduled' | 'published' | 'trash'

export interface User {
  id: string
  email: string
  display_name: string
  role: Role
  created_at?: string
  status?: UserStatus
  email_verified_at?: string | null
  deactivated_at?: string | null
}

export type EmailStatus = 'queued' | 'sent' | 'captured' | 'failed' | 'dead'

/** A delivery-log row: the recipient masked, no data or body. */
export interface EmailLogEntry {
  id: string
  module: string | null
  template: string
  to: string
  status: EmailStatus
  transport: string | null
  attempts: number
  error: string | null
  subject: string | null
  created_at: string
  sent_at: string | null
}

export interface EmailSettings {
  /** What is used now (`capture` when the host forces it). */
  transport: 'capture' | 'smtp'
  selected: string
  configured: string
  capture_only: boolean
  smtp: { host: string | null; port: number | null; tls: string; username: string | null; password_set: boolean; from: string }
}

export interface SessionInfo {
  user: User
  csrf_token: string
  /** Set while the session's password re-entry (step-up) is fresh. */
  stepped_up_until?: string | null
}

export interface FieldDef {
  name: string
  type: string // text | slug | richtext | int | bool | datetime | ref | terms | json | textarea | …
  label?: string
  help?: string
  required?: boolean
  to?: string // ref target type id
  taxonomy?: string // terms
  max?: number
  min?: number
  /** Admin widget from the schema (`Widget` in generated/types.ts). */
  widget?: string
  options?: readonly string[]
  rules?: readonly string[]
}

/** One setting of a theme section (its `[settings]` front-matter). */
export interface SectionSetting {
  key: string
  /** text | richtext | range | int | select | bool | url | color-token */
  type: string
  label: string
  default?: unknown
  min?: number | null
  max?: number | null
  options?: string[] | null
}

/** A section type pages may use: `GET /appearance/sections`. */
export interface SectionType {
  type: string
  name: string
  description?: string | null
  settings: SectionSetting[]
}

export interface SectionTypeList {
  items: SectionType[]
  /** Colour-token names, for `color-token` settings. */
  colors: string[]
}

export interface TypeInfo {
  id: string
  label: { one: string; many: string }
  description?: string | null
  /** `content` types get admin screens; `taxonomy` types back `terms` fields. */
  kind?: 'content' | 'taxonomy'
  hierarchical?: boolean | null
  /** Route pattern, e.g. `/{yyyy}/{mm}/{slug}` or `/{path}`. */
  route?: string | null
  admin?: { list_columns?: string[] } | null
  fields: FieldDef[]
}

/** Content types (the ones with admin screens). Types without `kind` count as content. */
export function isContentType(t: TypeInfo): boolean {
  return (t.kind ?? 'content') === 'content'
}

export interface ObjectSummary {
  id: string
  type?: string
  title: string
  slug?: string
  status: Status
  version?: number
  author_id?: string | null
  created_at?: string
  updated_at: string
  published_at?: string | null
  /** Site-relative path, e.g. `/about/team`. */
  path?: string | null
  url: string | null
  /** Pages only: parent page id. */
  parent?: string | null
}

/** A full object: system columns plus one key per schema field. */
export interface ObjectRecord {
  id: string
  version: number
  status: Status
  url: string | null
  path?: string | null
  type?: string
  locale?: string
  created_at?: string
  updated_at?: string
  published_at?: string | null
  author_id?: string | null
  [field: string]: unknown
}

/** One input field of a module command's admin form (E07-04). */
export interface CommandField {
  name: string
  type: 'text' | 'textarea' | 'int' | 'bool' | 'date' | 'datetime' | 'enum' | 'email' | 'url' | 'uuid' | 'ref'
  required?: boolean
  label?: string | null
  help?: string | null
  to?: string | null
  options?: string[]
  min?: number | null
  max?: number | null
}

/** A module command shown as an admin action (`GET /commands`). */
export interface CommandAction {
  name: string
  label: string
  owner: string
  destructive: boolean
  errors: string[]
  fields: CommandField[]
  targets: { type: string; field: string | null }[]
  /** For `GET /commands?type=…`: the field prefilled with the object's id. */
  target_field: string | null
}

/** A core release newer than the running one (E07-11). */
export interface CoreRelease {
  version: string
  name: string | null
  notes: string
  url: string | null
  published_at: string | null
}

/** `GET /updates`: notify-only core update check. */
export interface UpdateStatus {
  enabled: boolean
  current: string
  update_available: boolean
  latest: CoreRelease | null
  newer: CoreRelease[]
  instructions: string
  docs: string
  error: string | null
}

export interface Page<T> {
  items: T[]
  next_cursor: string | null
  /** Total matching items (object lists only). */
  total?: number
}

export interface Media {
  id: string
  sha256: string
  filename: string
  mime: string
  bytes: number
  width: number | null
  height: number | null
  alt: string | null
  caption: string | null
  title: string | null
  created_at: string
  author_id?: string | null
  /** Private files are never served publicly; `path` is then the signed-in API path. */
  private?: boolean
  /** Focal point as fractions of width and height (0–1). */
  focal?: { x: number; y: number } | null
  /** Site-relative URL, e.g. `/media/<sha>/<name>`. */
  path?: string
  /** Absolute URL built from the site's base URL. */
  url?: string
  /** Upload response only: a private upload matched a file already stored publicly, which stays public. */
  already_public?: boolean
  /** Upload response only: a message to show the uploader. */
  warning?: string
}

export interface Term {
  id: string
  taxonomy?: string
  slug: string
  name: string
  description?: string
  parent_id: string | null
  /** Parent term slug (null at the top level). */
  parent?: string | null
}

/** A term as listed by GET /terms/{taxonomy}. */
export interface TermRow extends Term {
  /** Items using the term. */
  count?: number
  /** Public archive path, e.g. `/category/news` (null for taxonomies without archives). */
  path?: string | null
}

/** One row of an item's revision history (E03-11). */
export interface RevisionSummary {
  rev: number
  author_id: string | null
  author_name: string | null
  created_at: string
  status: Status | null
  version: number | null
  title: string | null
  restored_from: number | null
}

/** The current user's autosave of an item. */
export interface Autosave {
  data: Record<string, unknown>
  base_version: number
  updated_at: string
}

export interface PreviewLink {
  url: string
  path: string
  expires_at: string
}

export type MenuItemKind = 'object' | 'term' | 'url'

/** One stored menu item (E04-09). */
export interface MenuItem {
  label: string
  kind: MenuItemKind
  /** `object` items: the content type id. */
  type?: string
  /** `term` items: the taxonomy id. */
  taxonomy?: string
  target?: string
  url?: string
  children: MenuItem[]
}

export interface Menu {
  id: string
  name: string
  items: MenuItem[]
  version: number
  created_at: string
  updated_at: string
}

export interface MenuLocation {
  location: string
  label: string
  menu_id: string | null
}

/** A manual redirect rule (E04-10). */
export interface RedirectRule {
  id: string
  source: string
  match: 'exact' | 'prefix'
  target: string
  status_code: 301 | 302
  note: string
  created_at: string
  updated_at: string
}

export type RedirectInput = Pick<RedirectRule, 'source' | 'match' | 'target' | 'status_code'> & { note?: string }

/** A form field (crate::forms::Field). */
export interface FormField {
  name: string
  type: 'text' | 'email' | 'url' | 'tel' | 'number' | 'range' | 'date' | 'textarea' | 'select' | 'checkbox' | 'radio' | 'consent' | 'file'
  label?: string
  required?: boolean
  options?: string[]
  multiple?: boolean
  min?: number
  max?: number
  minlength?: number
  maxlength?: number
  placeholder?: string
  default?: string
  max_bytes?: number
  file_types?: string[]
}

/** A mail a submission sends: minijinja templates over `fields`, `site`, `form`. */
export interface FormMail {
  to: string
  subject: string
  body: string
  html?: boolean
}

/** One entry of GET /forms (E16c-06). */
export interface FormDef {
  id: string
  slug: string
  title: string
  fields: FormField[]
  submit_label: string
  mail: FormMail[]
  messages: { sent: string; invalid: string }
  retention_days: number
  origin: string | null
  submissions?: number
  created_at: string
  updated_at: string
}

export type FormInput = Pick<FormDef, 'slug' | 'title' | 'fields' | 'submit_label' | 'mail' | 'retention_days'> & {
  messages?: FormDef['messages']
}

/** A stored submission: personal data. */
export interface FormSubmission {
  id: string
  form_id: string | null
  form_title: string
  data: Record<string, string | string[]>
  /** Files sent with it: field → the visitor's file name and size. */
  files: Record<string, { name: string; bytes: number }>
  remote_ip: string | null
  origin: string | null
  created_at: string
}

export type ReleaseStatus =
  | 'pending'
  | 'migrating'
  | 'compiling'
  | 'verifying'
  | 'active'
  | 'superseded'
  | 'failed'
  | 'rolled_back'

/** One entry of GET /releases (the timeline, E07-07). */
export interface Release {
  id: string
  commit_sha: string
  artifact_hash: string
  status: ReleaseStatus
  previous_id: string | null
  modules: { id: string; version: string }[]
  failure: string | null
  rollback_reason: string | null
  rolled_back_automatically: boolean
  rolled_back_by: string | null
  created_at: string
  activated_at: string | null
  deactivated_at: string | null
  change_request: { id: string; title: string } | null
  approved_by: string | null
  /** In the rollback window (E10-06): an admin can make it live again. */
  in_window?: boolean
  /** The schema migrations it applied, with backfill progress (E10-08). */
  migrations?: MigrationRun[]
}

/** One object type's migration in a release's journal. */
export interface MigrationRun {
  type_id: string
  class: 'create' | 'additive' | 'backfill'
  status: 'running' | 'done' | 'failed'
  from_version: number | null
  to_version: number
  error: string | null
  /** Rows a backfill has updated so far. */
  rows: number
  /** The backfill step it's on, and how many it has. */
  step: number
  steps: number
  started_at: string
  finished_at: string | null
}

export interface ReleaseTimeline {
  items: Release[]
  active_id: string | null
  /** How many recently live releases can be rolled back to. */
  rollback_window?: number
}

// ── AI change requests (E12-04, E12-08) ──────────────────────────────────

export type ChangeRequestStatus =
  | 'open'
  | 'intake'
  | 'planned'
  | 'plan_approved'
  | 'implementing'
  | 'checks'
  | 'ready'
  | 'approved'
  | 'merged'
  | 'released'
  | 'monitored'
  | 'failed'
  | 'interrupted'
  | 'discarded'
  | 'rolled_back'

export interface ChangePlan {
  summary: string
  impact?: { pages?: string[]; types?: string[]; modules?: string[] }
  files: string[]
  schema_diff?: string
  migration_class: 'none' | 'additive' | 'backfill'
  capability_diff: string[]
  /** Modules this plan creates; the builder writes their manifests on approval. */
  new_modules?: { id: string; description?: string; capabilities: string[]; object_types?: string[] }[]
  /** What the builder will write on approval, with each new module's exact `module.toml`. */
  scaffold?: { files: string[]; module_toml: Record<string, string> }
  compile_needed: boolean
  risks?: string[]
  builder_estimate?: { model: string; expected_iterations: number; tokens: number; micros: number | null }
}

/** One module's capability changes in a review. */
export interface CapabilityChange {
  dir: string
  module: string
  status: 'added' | 'removed' | 'changed'
  added: { raw: string; label: string; description: string }[]
  removed: string[]
  error: string | null
}

export interface ChangeRequest {
  id: string
  title: string
  status: ChangeRequestStatus
  source: string
  request: string | null
  commit_sha: string | null
  artifact_hash: string | null
  plan: ChangePlan | null
  summary: string | null
  review: {
    files: { path: string; status: string }[]
    patch: string
    test_notes?: string | null
    checks?: { sha: string; passed: number; steps: number; sandbox: string }
    preview_url?: string
    /** Capabilities modules gain or lose between the base and the head (E09c-04). */
    capabilities?: CapabilityChange[]
    /** Crate dependencies modules gain, lose or change (E12-14). */
    dependencies?: { module: string; name: string; status: 'added' | 'removed' | 'changed'; before: string | null; after: string | null }[]
    needs_approval?: string[]
  } | null
  failure: string | null
  interrupted_from: string | null
  model: string | null
  merged_sha: string | null
  release_id: string | null
  created_at: string
  updated_at: string
  /** Asked from the visual editor about one element (E16a-11). */
  scope?: ChangeScope | null
}

/** What a scoped change request may change. */
export interface ChangeScope {
  theme: string
  template: string
  cms_id: string
  section: string
  label: string
  files: string[]
}

export interface CheckStep {
  name: string
  module: string | null
  status: 'passed' | 'failed' | 'skipped'
  summary: string
  duration_ms: number
  diagnostics?: { level: string; message: string; file?: string; line?: number }[] | null
}

export interface ChangeRequestEvent {
  id: number
  kind: 'transition' | 'message' | 'tool' | 'note'
  from: string | null
  to: string | null
  data: Record<string, unknown>
  at: string
  actor: string | null
}

/** Whether the AI agent can take requests (`GET /agent/status`). */
export interface AgentStatus {
  online: boolean
  reason: 'no_builder' | 'no_provider' | 'provider_failed' | null
  provider: string | null
  model: string | null
  error: string | null
  error_at: string | null
}

export interface ChangeRequestCard {
  change_request: ChangeRequest
  /** Modules this release removes whose data is set to be purged: approving needs each id typed. */
  purges?: string[]
  run: {
    state: string
    provider: string
    model: string
    iterations: number
    turns: number
    error: string | null
    pending: { kind: 'questions' | 'plan' | 'review' | 'message' | 'budget_reached'; prompt: unknown; answered: boolean } | null
    context: { sections: { name: string; tokens: number; truncated: boolean }[]; budget: number }
    /** What went to the provider (E12-11). */
    exposure?: {
      components: { kind: string; name: string; tokens?: number; count?: number; bytes?: number; redactions?: number }[]
      bytes: number
      redactions: number
    }
  } | null
  /** This change's own budget, when an admin raised it. */
  budget_micros?: number | null
  usage: { input_tokens: number; output_tokens: number; cost_micros: number | null; calls: number }
  checks: { ok: boolean; sha: string; sandbox: string; steps: CheckStep[] } | null
  /** Crates the agent asked for that aren't on the allow-list (E12-14). */
  crate_requests?: { name: string; version: string; reason: string; status: 'pending' | 'approved' | 'declined' }[]
  /** The run's model's latest agent-eval score (E12-15); `warn` when it scored low or was never scored. */
  model_score?: { model: string; score: number | null; passed?: number; total?: number; at?: string; warn: boolean } | null
  /** A slowdown an admin accepted for the checked commit (E11-11). */
  perf_accepted?: { by: string; reason: string; at: string } | null
  preview: boolean
  release: { id: string; status: string; rollback_reason: string | null; failure: string | null } | null
  events: ChangeRequestEvent[]
}

export type TokenScope =
  | 'content:read'
  | 'content:write'
  | 'content:publish'
  | 'modules:query'
  | 'modules:command'
  | 'modules:admin'
  | 'diagnostics:read'
  | 'changes:create'
/**
 * Every scope, with what it lets a token do (token form and OAuth consent).
 * `adminOnly` scopes do nothing for a token that acts below admin.
 */
export const SCOPES: { id: TokenScope; label: string; adminOnly?: true }[] = [
  { id: 'content:read', label: 'Read content' },
  { id: 'content:write', label: 'Create and edit drafts' },
  { id: 'content:publish', label: 'Publish, and change or trash live content' },
  { id: 'modules:query', label: 'Run module queries' },
  { id: 'modules:command', label: 'Run module commands' },
  { id: 'modules:admin', label: 'Run admin-only module commands and queries', adminOnly: true },
  { id: 'diagnostics:read', label: 'Read the email delivery log (status only)', adminOnly: true },
  { id: 'changes:create', label: 'Ask the AI builder for changes (approving stays in the admin)', adminOnly: true },
]

/** An app the user connected over OAuth. */
export interface OAuthGrant {
  client_id: string
  /** The client's own claim about its name; wordrust doesn't vouch for it. */
  client_name: string | null
  scopes: string[]
  /** When the user consented. */
  since: string
}

/** GET /oauth/consent: a validated authorization request to show. */
export interface OAuthConsent {
  client_id: string
  /** The client's own claim about its name; wordrust doesn't vouch for it. */
  client_name: string | null
  redirect_uri: string
  scopes: string[]
  resource: string[]
}

/** The consent API answers with what to show, or where the browser goes next. */
export type OAuthStep = { consent: OAuthConsent } | { redirect: string }

/** An MCP personal access token as listed (never the secret). */
export interface AccessToken {
  id: string
  user_id: string
  name: string
  /** Last four characters of the token. */
  hint: string
  role: Role
  scopes: TokenScope[]
  created_at: string
  expires_at: string
  last_used_at: string | null
  revoked_at: string | null
}

/** POST /tokens response: the listing plus the plaintext token, shown once. */
export interface CreatedToken extends AccessToken {
  token: string
}

/** One MCP tool call from the audit log (GET /mcp/calls, admins). */
export interface McpCall {
  id: number
  at: string
  user_id: string | null
  user_email: string | null
  tool: string | null
  details: { outcome?: string; duration_ms?: number; token_id?: string; role?: string }
}

export type ImportStatus = 'queued' | 'running' | 'done' | 'failed'

export interface ImportWarning {
  kind: string // unsupported_block | unsupported_shortcode | unknown_template | php_object | …
  name?: string
  message: string
}

export interface ImportItem {
  wp_id: number
  wp_type: string
  title: string
  target_type?: string | null
  target_id?: string | null
  old_path?: string // its address on the old site
  warnings: ImportWarning[]
}

export interface ImportReport {
  counts: Record<string, number> // posts, pages, attachments, categories, tags, authors
  items?: ImportItem[]
  skipped?: { wp_id?: number; title?: string; reason: string }[]
  media_failures?: { url: string; reason: string }[]
  redirects?: { from: string; to: string }[]
  removed?: { wp_id?: number; title?: string; reason: string }[]
  users_created?: { email: string; display_name?: string; needs_reset?: boolean }[]
}

export interface ImportRun {
  id: string
  status: ImportStatus
  progress?: { done: number; total: number; phase?: string } | null
  report?: ImportReport | null
  source?: string
  started_at?: string
  finished_at?: string | null
  error?: string | null
}

/** E14-04: the migration wizard (Source → Inventory → Mapping). */
export type Support = 'converted' | 'section' | 'kept-as-html' | 'dropped' | 'unsupported'
export type FieldKind =
  | 'empty' | 'bool' | 'int' | 'float' | 'date' | 'datetime' | 'id-ref' | 'url' | 'email' | 'serialized' | 'json' | 'html' | 'text'

export interface InventoryField {
  rows: number
  items: number
  distinct: number
  distinct_capped: boolean
  kind: FieldKind
  multiple: boolean
  owner: string | null
  internal: boolean
  sample: string | null
}

export interface ItemRef { wp_id: number; post_type: string; status: string }
export interface MetaRef { wp_id: number; key: string; detail: string }

export interface Inventory {
  source: { kind: string; title: string; site_url: string; wxr_version: string; wordpress_version: string | null; language: string }
  post_types: Record<string, { total: number; by_status: Record<string, number>; hierarchical: boolean; builtin: boolean }>
  taxonomies: Record<string, { terms: number; hierarchical: boolean; builtin: boolean; assignments: number; used_by: Record<string, number>; term_meta_keys: string[] }>
  fields: Record<string, Record<string, InventoryField>>
  authors: number
  comments: { total: number; by_status: Record<string, number> }
  media: { attachments: number; by_extension: Record<string, number>; scaled: number; offloaded: number; hosts?: Record<string, number> }
  blocks: Record<string, { uses: number; items: number; support: Support; empty_saved_html: number }>
  classic_items: number
  shortcodes: Record<string, { uses: number; items: number; support: Support; owner: string | null }>
  plugins: Record<string, { evidence: string[]; handling: 'imported' | 'reported' }>
  features: { menus: number; menu_items: number; sticky_posts: number; password_protected: number; reusable_blocks: number }
  data_quality: { zero_gmt_dates: ItemRef[]; mojibake: ItemRef[]; broken_serialized: MetaRef[]; refused_objects: MetaRef[] }
  users?: { source: string; total: number; by_role: Record<string, number>; hash_formats: Record<string, number>; without_email: number } | null
}

export interface TypeRule {
  from: string
  action: 'import' | 'skip'
  to?: string | null
  origin: 'default' | 'user'
  reason?: string | null
  affected: number
  needs_review?: boolean
}

export interface FieldRule {
  post_type: string
  from: string
  action: 'field' | 'ext' | 'skip' | 'importer'
  to?: string | null
  kind: FieldKind
  origin: 'default' | 'user'
  reason?: string | null
  affected: number
}

export interface MappingPlan {
  version: number
  types: TypeRule[]
  taxonomies: TypeRule[]
  fields: FieldRule[]
  urls?: { keep: string[] }
  users?: { roles: Record<string, string>; reset_email: boolean }
}

export interface MigrationSummary { id: string; source: string; site_url: string; created_at: string; updated_at: string; has_uploads?: boolean }

/** E14-13: the per-URL report's counts. */
export interface UrlSummary {
  total: number
  ok: number
  redirect: number
  missing: number
  excluded: number
}

export type UrlOutcome = 'ok' | 'redirect' | 'missing' | 'excluded'

export interface UrlCheck {
  url: string
  kind: string // item | short | feed | embed | date | attachment | file | term | author | site
  title?: string
  status: number
  redirects?: string[] // "301 /old → /new"
  outcome: UrlOutcome
  note?: string
}

export interface UrlPage {
  run_id: string | null
  summary: UrlSummary | null
  total: number
  items: UrlCheck[]
}

export interface Migration extends MigrationSummary {
  /** The latest dry run (an import run into the staging schema). */
  dry_run: (ImportRun & { plan_changed: boolean; staging_schema: string }) | null
  /** The import into the live site (E14-13). */
  commit?: ImportRun | null
  /** Which run each per-URL report checked, and its counts. */
  urls_staging?: { run_id: string; summary: UrlSummary } | null
  urls_live?: { run_id: string; summary: UrlSummary } | null
  inventory: Inventory
  plan: MappingPlan
  errors: { path: string; message: string }[]
  targets: {
    types: { id: string; label: string }[]
    taxonomies: { id: string; label: string }[]
    fields: Record<string, { name: string; type: string }[]>
  }
  /** What the T0 plugin importers found in the dump (E16c), if there was one. */
  plugins?: MigrationPlugins | null
}

/** Something the plugin scan found, and where (`file:line`). */
export interface PluginFound {
  name: string
  at: string
}

/** A WordPress plugin uploaded for conversion: what its intake found, and the licensing gate's decision (E16c-08). */
export interface PluginConversion {
  id: string
  filename: string
  name: string
  version: string | null
  header: { name: string; author: string | null; update_uri: string | null; requires_plugins: string[] }
  licence: {
    class: 'gpl' | 'gpl_compatible' | 'proprietary' | 'unknown'
    spdx: string | null
    conflict: boolean
    output: string | null
    evidence: { source: string; text: string; spdx: string | null; class: string }[]
  }
  inventory: {
    php_files: number
    php_lines: number
    hooks: { name: string; kind: string; priority: string; at: string; class: { class: 'mapped' | 'own' | 'gap'; native?: string; fidelity?: string; reason?: string } }[]
    shortcodes: PluginFound[]
    blocks: PluginFound[]
    tables: PluginFound[]
    rest_routes: PluginFound[]
    cron: PluginFound[]
    mail: PluginFound[]
    remote: PluginFound[]
    admin_pages: PluginFound[]
    licence_code: PluginFound[]
    unmappable: PluginFound[]
  }
  tier: { tier: string; reasons: string[]; importer: string | null }
  decision: 'source-informed' | 'spec-only' | 'declined' | null
  attested_at: string | null
  origin: Record<string, string> | null
  created_at: string
  /** The change request converting it (E16c-12). */
  change_request: string | null
  /** Its status; failed, discarded or rolled back means it can start again. */
  change_request_status: string | null
  /** Goldens recorded with the oracle: file name → JSON. */
  goldens: Record<string, unknown>
}

/** One plugin item's fate: brought over somewhere, or listed and why. */
export interface PluginItem {
  plugin: string
  source: string
  status: 'mapped' | 'reported'
  detail: string
}

export interface MigrationPlugins {
  summary: Record<string, { mapped?: number; reported?: number }>
  items: PluginItem[]
  /** Schema files of CPT UI types the site doesn't have yet. */
  missing_schemas: string[]
  /** The change request adding them, once asked for. */
  change_request: { id: string; status: string } | null
}

export interface MappedItem {
  wp_id: number
  wp_type: string
  title: string
  target: string | null
  skipped?: string
  fields: Record<string, unknown>
  ext: Record<string, unknown>
  importer: Record<string, string>
  meta_skipped: Record<string, string>
  problems: Record<string, string>
}

/** Error thrown for any non-2xx response, carrying the API's error shape. */
export class ApiError extends Error {
  readonly status: number
  readonly code: string
  readonly fields?: Record<string, string>
  constructor(status: number, code: string, message: string, fields?: Record<string, string>) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.code = code
    this.fields = fields
  }
  /** Optimistic-lock conflict: someone else saved a newer version. */
  get isConflict(): boolean {
    return this.status === 409 && (this.code === 'version_conflict' || this.code.startsWith('http_'))
  }
  /** A 409 caused by a duplicate slug or URL path, reported on the slug field. */
  get isSlugConflict(): boolean {
    return this.status === 409 && (this.code === 'slug_taken' || this.code === 'path_taken')
  }
  get isUnauthorized(): boolean {
    return this.status === 401
  }
}

// ---- Commerce (E16d) ----------------------------------------------------------

export interface StoreSettings {
  enabled: boolean
  currency: string
  decimals: number
  prices_include_tax: boolean
  round_at_subtotal: boolean
  notify_email: string | null
}

export interface PaymentSettings {
  provider: string
  secret_key_set: boolean
  webhook_secret_set: boolean
  webhook_url: string
  events: string[]
}

export interface TaxRate {
  id: number
  country: string
  state: string
  /** A percentage, "10.0000". */
  rate: string
  name: string
  priority: number
  compound: boolean
  shipping: boolean
  class: string
  position: number
}

export type TaxRateInput = Omit<TaxRate, 'id'>

export interface ShippingMethod {
  id: string
  title: string
  kind: { kind: 'flat'; cost: number; taxable: boolean } | { kind: 'free'; requires: string; min_amount: number; ignore_discounts: boolean }
}

export interface ShippingZone {
  id: number
  name: string
  position: number
  /** [code, type] pairs: ["AU", "country"], ["US:CA", "state"], ["40*", "postcode"]. */
  locations: [string, string][]
  methods: ShippingMethod[]
}

export interface ShippingMethodInput {
  id?: string
  title: string
  kind: 'flat' | 'free'
  cost?: string
  taxable?: boolean
  requires?: string
  min_amount?: string
  ignore_discounts?: boolean
}

export interface ShippingZoneInput {
  name: string
  position: number
  locations: { code: string; type: string }[]
  methods: ShippingMethodInput[]
}

export interface Coupon {
  code: string
  kind: 'percent' | 'fixed_cart' | 'fixed_product'
  amount: string
  free_shipping: boolean
  exclude_sale_items: boolean
  individual_use: boolean
  enabled: boolean
  usage_count: number
}

export type CouponInput = Omit<Coupon, 'usage_count'>

export interface Stock {
  variant: string
  on_hand: number
  reserved: number
  policy: 'deny' | 'allow_backorder'
  low_stock: number | null
}

export type OrderStatus = 'pending' | 'awaiting_payment' | 'paid' | 'fulfilled' | 'partially_refunded' | 'refunded' | 'cancelled' | 'failed'

export interface OrderLine {
  variant: string
  sku: string
  title: string
  qty: number
  unit_price: number
  subtotal: number
  total: number
  tax: number
}

export interface Order {
  id: string
  number: number
  status: OrderStatus
  currency: string
  email: string
  customer_id: string | null
  billing_address: Record<string, string> | null
  shipping_address: Record<string, string> | null
  lines: OrderLine[]
  shipping_lines: { method: string; title: string | null; cost: number; tax: number }[]
  tax_lines: { rate_id: number; label: string | null; amount: number }[]
  discount_lines: { code: string }[]
  subtotal: number
  discount_total: number
  shipping_total: number
  tax_total: number
  total: number
  refunded_total: number
  payment_provider: string | null
  payment_ref: string | null
  source: string
  origin: string | null
  note: string | null
  created_at: string
  paid_at: string | null
  events?: { kind: string; data: Record<string, unknown>; actor: string | null; at: string }[]
}

export interface Customer {
  id: string
  email: string
  name: string
  created_at: string
  origin: string | null
  orders: number
  spent: number
}

/** What a WooCommerce import found (a dry run) or did. */
export interface WooImport {
  dry_run?: boolean
  storage: 'hpos' | 'legacy' | null
  products: number
  variants: number
  orders: number
  customers: number
  coupons: number
  tax_rates: number
  zones: number
  unchanged?: number
  items: { plugin: string; source: string; status: 'mapped' | 'reported'; detail: string }[]
  order_list?: { wp_id: number; status: OrderStatus; total: number; currency: string }[]
}

/** Minor units → "19.95" (for display; amounts stay integers). */
export function money(minor: number, decimals = 2): string {
  const sign = minor < 0 ? '-' : ''
  const a = Math.abs(minor)
  if (decimals === 0) return `${sign}${a}`
  const scale = 10 ** decimals
  return `${sign}${Math.floor(a / scale)}.${String(a % scale).padStart(decimals, '0')}`
}

let csrfToken: string | null = null

export function setCsrfToken(token: string | null): void {
  csrfToken = token
}

export function getCsrfToken(): string | null {
  return csrfToken
}

type Method = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE'

export async function request<T>(method: Method, path: string, body?: unknown, extraHeaders: Record<string, string> = {}): Promise<T> {
  const headers: Record<string, string> = { Accept: 'application/json', ...extraHeaders }
  let payload: BodyInit | undefined
  if (body instanceof FormData) {
    payload = body // the browser sets the multipart boundary
  } else if (body !== undefined) {
    headers['Content-Type'] = 'application/json'
    payload = JSON.stringify(body)
  }
  if (method !== 'GET' && csrfToken) headers['X-CSRF-Token'] = csrfToken

  const res = await fetch(API_BASE + path, {
    method,
    headers,
    body: payload,
    credentials: 'same-origin',
  })
  if (res.status === 204) return undefined as T
  const text = await res.text()
  let data: unknown = undefined
  if (text) {
    try {
      data = JSON.parse(text)
    } catch {
      data = undefined
    }
  }
  if (!res.ok) {
    const err = (data as { error?: { code?: string; message?: string; fields?: Record<string, string> } })?.error
    throw new ApiError(
      res.status,
      err?.code ?? `http_${res.status}`,
      err?.message ?? (res.statusText || `Request failed (${res.status})`),
      err?.fields,
    )
  }
  return data as T
}

function qs(params: Record<string, string | number | null | undefined>): string {
  const p = new URLSearchParams()
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== '') p.set(k, String(v))
  }
  const s = p.toString()
  return s ? `?${s}` : ''
}

/** Accept either `[...]` or `{ items: [...] }` / `{ <key>: [...] }`. */
function listOf<T>(data: unknown, key = 'items'): T[] {
  if (Array.isArray(data)) return data as T[]
  const obj = data as Record<string, unknown> | null
  if (obj && Array.isArray(obj[key])) return obj[key] as T[]
  if (obj && Array.isArray(obj.items)) return obj.items as T[]
  return []
}

/** Whether an image is missing its alt text (an a11y warning in the editor). */
export function missingAlt(m: { alt?: string | null; mime?: string } | null | undefined): boolean {
  return !!m && (m.mime === undefined || m.mime.startsWith('image/')) && !(m.alt ?? '').trim()
}

/** Same-origin media URL: prefer `path` so it works behind the dev proxy too. */
function newKey(): string {
  return globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random().toString(36).slice(2)}`
}

export function mediaUrl(m: Pick<Media, 'sha256' | 'filename'> & { url?: string; path?: string }): string {
  return m.path ?? m.url ?? `/media/${m.sha256}/${encodeURIComponent(m.filename)}`
}

function objectPath(type: string, id: string): string {
  return `/objects/${encodeURIComponent(type)}/${encodeURIComponent(id)}`
}

export const api = {
  // Auth
  async login(email: string, password: string): Promise<SessionInfo> {
    const s = await request<SessionInfo>('POST', '/auth/login', { email, password })
    setCsrfToken(s.csrf_token)
    return s
  },
  async logout(): Promise<void> {
    try {
      await request<void>('POST', '/auth/logout')
    } finally {
      setCsrfToken(null)
    }
  },
  async me(): Promise<SessionInfo> {
    const s = await request<SessionInfo>('GET', '/auth/me')
    setCsrfToken(s.csrf_token)
    return s
  },

  // Accounts (public: no session needed)
  authOptions(): Promise<{ registration: boolean }> {
    return request('GET', '/auth/options')
  },
  /** Always resolves the same way, whether or not the address has an account. */
  requestPasswordReset(email: string): Promise<{ message: string }> {
    return request('POST', '/auth/password-reset', { email })
  },
  /** Sets a password from a reset or invitation link. */
  confirmPasswordReset(token: string, password: string): Promise<{ email: string }> {
    return request('POST', '/auth/password-reset/confirm', { token, password })
  },
  /** The registration form's time-trap token; 404 when registration is off. */
  registerForm(): Promise<{ form_token: string }> {
    return request('GET', '/auth/register')
  },
  register(body: { email: string; password: string; display_name: string; form_token: string; website: string }): Promise<{ message: string }> {
    return request('POST', '/auth/register', body)
  },
  verifyEmail(token: string): Promise<{ email: string }> {
    return request('POST', '/auth/verify-email', { token })
  },

  // Users (admins)
  async users(): Promise<User[]> {
    return listOf<User>(await request<unknown>('GET', '/users'))
  },
  /** An admin invite needs a fresh step-up. */
  inviteUser(body: { email: string; display_name?: string; role: Role }): Promise<User> {
    return request('POST', '/users', body)
  },
  /** A role change needs a fresh step-up. */
  updateUser(id: string, body: { role?: Role; display_name?: string }): Promise<User> {
    return request('PATCH', `/users/${encodeURIComponent(id)}`, body)
  },
  /** Needs a fresh step-up; revokes the user's sessions and access tokens. */
  deactivateUser(id: string): Promise<User> {
    return request('POST', `/users/${encodeURIComponent(id)}/deactivate`)
  },
  reactivateUser(id: string): Promise<User> {
    return request('POST', `/users/${encodeURIComponent(id)}/reactivate`)
  },
  /** Turns public registration on or off. */
  setRegistration(enabled: boolean): Promise<{ registration: boolean }> {
    return request('PUT', '/users/registration', { enabled })
  },

  // Email (admins)
  emailSettings(): Promise<EmailSettings> {
    return request('GET', '/email/settings')
  },
  /** Choosing `smtp` needs a fresh step-up. */
  setEmailTransport(transport: 'capture' | 'smtp'): Promise<EmailSettings> {
    return request('PATCH', '/email/settings', { transport })
  },
  testEmail(to?: string): Promise<{ id: string; status: EmailStatus; transport: string }> {
    return request('POST', '/email/test', to ? { to } : {})
  },
  async emailLog(status?: EmailStatus | ''): Promise<EmailLogEntry[]> {
    return listOf<EmailLogEntry>(await request<unknown>('GET', `/emails${qs({ status })}`))
  },

  // Commerce (E16d)
  storeSettings(): Promise<StoreSettings> {
    return request('GET', '/commerce/settings')
  },
  saveStoreSettings(s: StoreSettings): Promise<StoreSettings> {
    return request('PUT', '/commerce/settings', s)
  },
  paymentSettings(): Promise<PaymentSettings> {
    return request('GET', '/commerce/payments')
  },
  /** Needs a fresh step-up. A string sets a secret; null removes it. */
  savePaymentSettings(body: { secret_key?: string | null; webhook_secret?: string | null }): Promise<PaymentSettings> {
    return request('PUT', '/commerce/payments', body)
  },
  async taxRates(): Promise<TaxRate[]> {
    return listOf<TaxRate>(await request<unknown>('GET', '/commerce/tax-rates'))
  },
  saveTaxRate(id: number | null, r: TaxRateInput): Promise<TaxRate> {
    return id === null ? request('POST', '/commerce/tax-rates', r) : request('PUT', `/commerce/tax-rates/${id}`, r)
  },
  deleteTaxRate(id: number): Promise<void> {
    return request('DELETE', `/commerce/tax-rates/${id}`)
  },
  async shippingZones(): Promise<ShippingZone[]> {
    return listOf<ShippingZone>(await request<unknown>('GET', '/commerce/shipping-zones'))
  },
  saveShippingZone(id: number | null, z: ShippingZoneInput): Promise<ShippingZone> {
    return id === null ? request('POST', '/commerce/shipping-zones', z) : request('PUT', `/commerce/shipping-zones/${id}`, z)
  },
  deleteShippingZone(id: number): Promise<void> {
    return request('DELETE', `/commerce/shipping-zones/${id}`)
  },
  async coupons(): Promise<Coupon[]> {
    return listOf<Coupon>(await request<unknown>('GET', '/commerce/coupons'))
  },
  saveCoupon(existing: string | null, c: CouponInput): Promise<Coupon> {
    return existing === null ? request('POST', '/commerce/coupons', c) : request('PUT', `/commerce/coupons/${encodeURIComponent(existing)}`, c)
  },
  deleteCoupon(code: string): Promise<void> {
    return request('DELETE', `/commerce/coupons/${encodeURIComponent(code)}`)
  },
  stock(variant: string): Promise<{ tracked: boolean; stock: Stock | null; available: number | null }> {
    return request('GET', `/commerce/inventory/${encodeURIComponent(variant)}`)
  },
  /** `null` stops tracking the variant's stock. */
  setStock(variant: string, s: { on_hand: number; policy: Stock['policy']; low_stock: number | null } | null): Promise<{ tracked: boolean; stock: Stock | null }> {
    return request('PUT', `/commerce/inventory/${encodeURIComponent(variant)}`, s ?? { tracked: false })
  },
  orders(opts: { status?: OrderStatus | ''; before?: string | null; limit?: number } = {}): Promise<{ items: Order[]; next: string | null }> {
    return request('GET', `/commerce/orders${qs(opts)}`)
  },
  order(id: string): Promise<Order> {
    return request('GET', `/commerce/orders/${encodeURIComponent(id)}`)
  },
  cancelOrder(id: string): Promise<Order> {
    return request('POST', `/commerce/orders/${encodeURIComponent(id)}/cancel`)
  },
  fulfilOrder(id: string, tracking: string): Promise<Order> {
    return request('POST', `/commerce/orders/${encodeURIComponent(id)}/fulfil`, { tracking })
  },
  /** Needs a fresh step-up. `amount` is a decimal ("5.00"). */
  refundOrder(id: string, amount: string, reason: string): Promise<Order> {
    return request('POST', `/commerce/orders/${encodeURIComponent(id)}/refund`, { amount, reason })
  },
  /** The site's SQL dump, as is. `dryRun` reads it and writes nothing. */
  async importWooCommerce(dump: Blob, dryRun: boolean): Promise<WooImport> {
    const res = await fetch(`${API_BASE}/commerce/import/woocommerce${dryRun ? '?dry_run=1' : ''}`, {
      method: 'POST',
      headers: { Accept: 'application/json', 'Content-Type': 'application/sql', ...(csrfToken ? { 'X-CSRF-Token': csrfToken } : {}) },
      body: dump,
      credentials: 'same-origin',
    })
    const data = (await res.json().catch(() => ({}))) as WooImport & { error?: { code?: string; message?: string } }
    if (!res.ok) throw new ApiError(res.status, data.error?.code ?? `http_${res.status}`, data.error?.message ?? 'The import failed.')
    return data
  },
  async customers(): Promise<Customer[]> {
    return listOf<Customer>(await request<unknown>('GET', '/commerce/customers'))
  },

  // Types
  async types(): Promise<TypeInfo[]> {
    return listOf<TypeInfo>(await request<unknown>('GET', '/types'), 'types')
  },

  // Objects
  listObjects(
    type: string,
    opts: { status?: Status | ''; q?: string; cursor?: string | null; limit?: number } = {},
  ): Promise<Page<ObjectSummary>> {
    return request('GET', `/objects/${encodeURIComponent(type)}${qs(opts)}`)
  },
  getObject(type: string, id: string): Promise<ObjectRecord> {
    return request('GET', `/objects/${encodeURIComponent(type)}/${encodeURIComponent(id)}`)
  },
  createObject(type: string, fields: Record<string, unknown>): Promise<ObjectRecord> {
    return request('POST', `/objects/${encodeURIComponent(type)}`, fields)
  },
  /** PATCH with optimistic locking; a stale `version` rejects with ApiError 409. */
  updateObject(type: string, id: string, version: number, fields: Record<string, unknown>): Promise<ObjectRecord> {
    return request('PATCH', `/objects/${encodeURIComponent(type)}/${encodeURIComponent(id)}`, { ...fields, version })
  },
  trashObject(type: string, id: string): Promise<void> {
    return request('DELETE', `/objects/${encodeURIComponent(type)}/${encodeURIComponent(id)}`)
  },

  // Revisions, autosave and preview links
  async revisions(type: string, id: string): Promise<RevisionSummary[]> {
    return listOf<RevisionSummary>(await request<unknown>('GET', `${objectPath(type, id)}/revisions`))
  },
  getRevision(type: string, id: string, rev: number): Promise<ObjectRecord> {
    return request('GET', `${objectPath(type, id)}/revisions/${rev}`)
  },
  /** Saves revision `rev`'s fields as a new version; a stale `version` rejects with 409. */
  restoreRevision(type: string, id: string, rev: number, version: number): Promise<ObjectRecord> {
    return request('POST', `${objectPath(type, id)}/revisions/${rev}/restore`, { version })
  },
  /** The current user's autosave, or null when there is none. */
  async getAutosave(type: string, id: string): Promise<Autosave | null> {
    // 204 when there is none.
    return (await request<Autosave | undefined>('GET', `${objectPath(type, id)}/autosave`)) ?? null
  },
  putAutosave(type: string, id: string, version: number, data: Record<string, unknown>): Promise<Autosave> {
    return request('PUT', `${objectPath(type, id)}/autosave`, { version, data })
  },
  deleteAutosave(type: string, id: string): Promise<void> {
    return request('DELETE', `${objectPath(type, id)}/autosave`)
  },
  /** A signed, expiring link showing the item's current state (or revision `rev`). */
  previewObject(type: string, id: string, rev?: number): Promise<PreviewLink> {
    return request('POST', `${objectPath(type, id)}/preview`, rev ? { rev } : {})
  },

  // Media
  uploadMedia(file: File, opts: { private?: boolean } = {}): Promise<Media> {
    const fd = new FormData()
    fd.append('file', file, file.name)
    if (opts.private) fd.append('private', 'true')
    return request('POST', '/media', fd)
  },
  async listMedia(cursor?: string | null): Promise<Page<Media>> {
    const data = await request<Page<Media> | Media[]>('GET', `/media${qs({ cursor })}`)
    return Array.isArray(data) ? { items: data, next_cursor: null } : data
  },
  getMedia(id: string): Promise<Media> {
    return request('GET', `/media/${encodeURIComponent(id)}`)
  },
  updateMedia(
    id: string,
    fields: { alt?: string; caption?: string; title?: string; private?: boolean; focal?: { x: number; y: number } | null },
  ): Promise<Media> {
    return request('PATCH', `/media/${encodeURIComponent(id)}`, fields)
  },
  /** A link to a (private) file that works without signing in until it expires. */
  signedMediaUrl(id: string, ttlSeconds?: number): Promise<{ url: string; path: string; expires_at: string }> {
    return request('POST', `/media/${encodeURIComponent(id)}/signed-url`, ttlSeconds ? { ttl_seconds: ttlSeconds } : {})
  },

  // Terms
  async terms(taxonomy: string): Promise<Term[]> {
    return listOf<Term>(await request<unknown>('GET', `/terms/${encodeURIComponent(taxonomy)}`))
  },
  /** Editors and admins only. */
  createTerm(taxonomy: string, fields: { name: string; slug?: string; description?: string; parent_id?: string | null }): Promise<Term> {
    return request('POST', `/terms/${encodeURIComponent(taxonomy)}`, fields)
  },
  /** Editors and admins only. A parent that makes a cycle rejects with 422. */
  updateTerm(taxonomy: string, id: string, fields: { name?: string; slug?: string; description?: string; parent_id?: string | null }): Promise<TermRow> {
    return request('PATCH', `/terms/${encodeURIComponent(taxonomy)}/${encodeURIComponent(id)}`, fields)
  },
  /** Children move up to the deleted term's parent. */
  deleteTerm(taxonomy: string, id: string): Promise<void> {
    return request('DELETE', `/terms/${encodeURIComponent(taxonomy)}/${encodeURIComponent(id)}`)
  },

  // Menus (editors and admins change them)
  async menus(): Promise<Menu[]> {
    return listOf<Menu>(await request<unknown>('GET', '/menus'))
  },
  createMenu(name: string, items: MenuItem[] = []): Promise<Menu> {
    return request('POST', '/menus', { name, items })
  },
  updateMenu(id: string, version: number, fields: { name?: string; items?: MenuItem[] }): Promise<Menu> {
    return request('PATCH', `/menus/${encodeURIComponent(id)}`, { ...fields, version })
  },
  deleteMenu(id: string): Promise<void> {
    return request('DELETE', `/menus/${encodeURIComponent(id)}`)
  },
  async menuLocations(): Promise<MenuLocation[]> {
    return listOf<MenuLocation>(await request<unknown>('GET', '/menu-locations'))
  },
  assignMenu(location: string, menuId: string | null): Promise<{ location: string; menu_id: string | null }> {
    return request('PUT', `/menu-locations/${encodeURIComponent(location)}`, { menu_id: menuId })
  },

  // Redirect rules (editors and admins)
  async redirects(): Promise<RedirectRule[]> {
    return listOf<RedirectRule>(await request<unknown>('GET', '/redirects'))
  },
  createRedirect(rule: RedirectInput): Promise<RedirectRule> {
    return request('POST', '/redirects', rule)
  },
  updateRedirect(id: string, rule: RedirectInput): Promise<RedirectRule> {
    return request('PATCH', `/redirects/${encodeURIComponent(id)}`, rule)
  },
  deleteRedirect(id: string): Promise<void> {
    return request('DELETE', `/redirects/${encodeURIComponent(id)}`)
  },

  // Forms and their submissions (editors and admins, E16c-06)
  async forms(): Promise<{ items: FormDef[]; unfiled_submissions: number }> {
    return request('GET', '/forms')
  },
  createForm(form: FormInput): Promise<FormDef> {
    return request('POST', '/forms', form)
  },
  updateForm(id: string, form: FormInput): Promise<FormDef> {
    return request('PUT', `/forms/${encodeURIComponent(id)}`, form)
  },
  deleteForm(id: string): Promise<void> {
    return request('DELETE', `/forms/${encodeURIComponent(id)}`)
  },
  /** `form` is a form id, or `none` for imported messages without a form. */
  formSubmissions(form: string, offset = 0, limit = 50): Promise<{ items: FormSubmission[]; total: number }> {
    return request('GET', `/form-submissions${qs({ form, offset: String(offset), limit: String(limit) })}`)
  },
  deleteFormSubmission(id: string): Promise<void> {
    return request('DELETE', `/form-submissions/${encodeURIComponent(id)}`)
  },

  // Module commands (E07-04)
  /** Commands the signed-in user may run, optionally only those shown on `type`'s screens. */
  async commands(type?: string): Promise<CommandAction[]> {
    return listOf<CommandAction>(await request<unknown>('GET', `/commands${qs({ type })}`))
  },
  /** Runs a command once: the idempotency key makes a retried request safe. */
  runCommand(name: string, input: Record<string, unknown>, idempotencyKey: string = newKey()): Promise<unknown> {
    return request('POST', `/commands/${encodeURIComponent(name)}`, input, { 'Idempotency-Key': idempotencyKey })
  },

  // Core updates (admins)
  updates(): Promise<UpdateStatus> {
    return request('GET', '/updates')
  },

  // Theme
  async templates(type: string): Promise<string[]> {
    return listOf<string>(await request<unknown>('GET', `/theme/templates${qs({ type })}`), 'templates')
  },
  /** The active theme's section types a page body may use (E04-04). */
  pageSections(): Promise<SectionTypeList> {
    return request('GET', '/appearance/sections')
  },

  // Import
  startWxrImport(opts: { wxr: File; uploads?: File | null; users?: File | null; fetchMedia: boolean; overwrite: boolean }): Promise<{ run_id: string }> {
    const fd = new FormData()
    fd.append('wxr', opts.wxr, opts.wxr.name)
    if (opts.uploads) fd.append('uploads', opts.uploads, opts.uploads.name)
    if (opts.users) fd.append('users', opts.users, opts.users.name)
    fd.append('fetch_media', String(opts.fetchMedia))
    fd.append('overwrite', String(opts.overwrite))
    return request('POST', '/imports/wxr', fd)
  },
  getImport(runId: string): Promise<ImportRun> {
    return request('GET', `/imports/${encodeURIComponent(runId)}`)
  },
  async listImports(): Promise<ImportRun[]> {
    return listOf<ImportRun>(await request<unknown>('GET', '/imports'), 'runs')
  },

  // Migration wizard (admins)
  startMigration(wxr: File, uploads?: File | null, users?: File | null): Promise<{ id: string }> {
    const fd = new FormData()
    fd.append('wxr', wxr, wxr.name)
    if (uploads) fd.append('uploads', uploads, uploads.name)
    if (users) fd.append('users', users, users.name)
    return request('POST', '/migrations', fd)
  },
  /** E14-15: read the site over its REST API with an application password (used once, never stored). */
  startMigrationFromRest(url: string, user: string, appPassword: string): Promise<{ id: string }> {
    return request('POST', '/migrations/rest', { url, user, app_password: appPassword })
  },
  startDryRun(id: string, opts: { reset?: boolean; fetchMedia?: boolean; fetchHosts?: string[] } = {}): Promise<{ run_id: string }> {
    return request('POST', `/migrations/${encodeURIComponent(id)}/dry-run`, {
      reset: opts.reset ?? false,
      fetch_media: opts.fetchMedia ?? false,
      fetch_hosts: opts.fetchHosts ?? [],
    })
  },
  getMigration(id: string): Promise<Migration> {
    return request('GET', `/migrations/${encodeURIComponent(id)}`)
  },
  /** The per-URL report against staging (after a dry run) or the live site (after the commit). */
  migrationUrls(
    id: string,
    opts: { report?: 'staging' | 'live'; outcome?: string; kind?: string; q?: string; offset?: number; limit?: number } = {},
  ): Promise<UrlPage> {
    return request('GET', `/migrations/${encodeURIComponent(id)}/urls${qs(opts)}`)
  },
  /** E14-14: a newer export of the same site, imported into the live site (needs step-up); poll the run. */
  deltaMigration(id: string, wxr: File, uploads?: File | null): Promise<{ run_id: string }> {
    const fd = new FormData()
    fd.append('wxr', wxr, wxr.name)
    if (uploads) fd.append('uploads', uploads, uploads.name)
    return request('POST', `/migrations/${encodeURIComponent(id)}/delta`, fd)
  },
  // Plugin conversions: intake and the licensing gate (E16c-08)
  async pluginConversions(): Promise<{ items: PluginConversion[]; attestation: string; spec_only_licences: string[] }> {
    return request('GET', '/plugin-conversions')
  },
  uploadPlugin(file: File): Promise<PluginConversion> {
    const fd = new FormData()
    fd.append('plugin', file, file.name)
    return request('POST', '/plugin-conversions', fd)
  },
  decidePlugin(id: string, d: { mode: 'source-informed' | 'spec-only' | 'declined'; attest: boolean; licence?: string }): Promise<PluginConversion> {
    return request('POST', `/plugin-conversions/${encodeURIComponent(id)}/decision`, d)
  },
  setPluginGoldens(id: string, files: Record<string, unknown>): Promise<PluginConversion> {
    return request('PUT', `/plugin-conversions/${encodeURIComponent(id)}/goldens`, { files })
  },
  /** Starts (or returns) the change request converting the plugin (E16c-12). */
  convertPlugin(id: string): Promise<{ change_request: string }> {
    return request('POST', `/plugin-conversions/${encodeURIComponent(id)}/convert`)
  },
  /** Opens (or returns) the change request adding the plugin types the site lacks (E16c-03). */
  proposeMigrationSchemas(id: string): Promise<{ change_request: string }> {
    return request('POST', `/migrations/${encodeURIComponent(id)}/plugin-schemas`)
  },
  /** Imports into the live site as a resumable job (needs step-up); poll the run. */
  commitMigration(id: string): Promise<{ run_id: string }> {
    return request('POST', `/migrations/${encodeURIComponent(id)}/commit`)
  },
  async listMigrations(): Promise<MigrationSummary[]> {
    return listOf<MigrationSummary>(await request<unknown>('GET', '/migrations'))
  },
  saveMigrationPlan(id: string, plan: MappingPlan): Promise<{ plan: MappingPlan }> {
    return request('PUT', `/migrations/${encodeURIComponent(id)}/plan`, plan)
  },
  async previewMigration(id: string, q: { postType?: string; wpId?: number; limit?: number }): Promise<MappedItem[]> {
    const params = new URLSearchParams()
    if (q.postType) params.set('post_type', q.postType)
    if (q.wpId !== undefined) params.set('wp_id', String(q.wpId))
    if (q.limit !== undefined) params.set('limit', String(q.limit))
    const r = await request<{ items: MappedItem[] }>('GET', `/migrations/${encodeURIComponent(id)}/preview?${params}`)
    return r.items
  },

  // Releases (admins)
  async releases(): Promise<ReleaseTimeline> {
    const data = await request<Partial<ReleaseTimeline>>('GET', '/releases')
    return { items: data?.items ?? [], active_id: data?.active_id ?? null, rollback_window: data?.rollback_window }
  },
  /** Re-enter the password; approvals and rollbacks then work for five minutes. */
  stepUp(password: string): Promise<{ stepped_up_until: string }> {
    return request('POST', '/auth/step-up', { password })
  },
  // MCP access tokens
  async tokens(): Promise<AccessToken[]> {
    return listOf<AccessToken>(await request<unknown>('GET', '/tokens'))
  },
  /** Needs a fresh step-up; the response carries the token once. */
  createToken(body: { name: string; scopes: TokenScope[]; role?: Role; expires_in_days?: number }): Promise<CreatedToken> {
    return request('POST', '/tokens', body)
  },
  revokeToken(id: string): Promise<void> {
    return request('DELETE', `/tokens/${encodeURIComponent(id)}`)
  },
  /** Admins only. */
  async mcpCalls(limit = 50): Promise<McpCall[]> {
    return listOf<McpCall>(await request<unknown>('GET', `/mcp/calls${qs({ limit })}`))
  },

  // OAuth consent (E13-10). `query` is the /oauth/authorize query, unchanged.
  oauthConsent(query: string): Promise<OAuthStep> {
    return request('GET', `/oauth/consent?${query}`)
  },
  oauthApprove(query: string, scopes: string[]): Promise<{ redirect: string }> {
    return request('POST', '/oauth/consent', { query, scopes })
  },
  oauthDeny(query: string): Promise<{ redirect: string }> {
    return request('POST', '/oauth/deny', { query })
  },
  /** The signed-in user's connected apps (OAuth grants). */
  async oauthGrants(): Promise<OAuthGrant[]> {
    return listOf<OAuthGrant>(await request<unknown>('GET', '/oauth/grants'))
  },
  oauthRevokeGrant(clientId: string): Promise<{ revoked: number }> {
    return request('POST', '/oauth/grants/revoke', { client_id: clientId })
  },

  // AI change requests
  agentStatus(): Promise<AgentStatus> {
    return request('GET', '/agent/status')
  },
  async changeRequests(): Promise<ChangeRequest[]> {
    return listOf<ChangeRequest>(await request<unknown>('GET', '/change-requests'))
  },
  /** A chat message that asks for a change: creates a change request. Admins only. */
  askForChange(message: string): Promise<ChangeRequest> {
    return request('POST', '/change-requests', { message })
  },
  /** "Ask AI about this" in the visual editor: a change request limited to one element's files. */
  askAboutElement(message: string, template: string, cmsId: string): Promise<ChangeRequest> {
    return request('POST', '/change-requests', { message, scope: { template, cms_id: cmsId } })
  },
  /** Lifts a scoped change request's limit; its next checks run judges any file. */
  widenScope(id: string): Promise<ChangeRequest> {
    return request('DELETE', `/change-requests/${encodeURIComponent(id)}/scope`)
  },
  changeRequestCard(id: string): Promise<ChangeRequestCard> {
    return request('GET', `/change-requests/${encodeURIComponent(id)}/card`)
  },
  replyToAgent(id: string, message: string): Promise<{ ok: boolean }> {
    return request('POST', `/change-requests/${encodeURIComponent(id)}/messages`, { message })
  },
  approvePlan(id: string, comments?: string): Promise<{ ok: boolean }> {
    return request('POST', `/change-requests/${encodeURIComponent(id)}/plan/approve`, comments ? { comments } : {})
  },
  revisePlan(id: string, comments: string): Promise<{ ok: boolean }> {
    return request('POST', `/change-requests/${encodeURIComponent(id)}/plan/revise`, { comments })
  },
  requestChanges(id: string, feedback: string): Promise<{ ok: boolean }> {
    return request('POST', `/change-requests/${encodeURIComponent(id)}/request-changes`, { feedback })
  },
  /** Needs a fresh step-up. The approval token never reaches the browser. */
  approveAndDeploy(id: string, confirmPurge: string[] = []): Promise<{ status: string; commit_sha: string | null }> {
    return request('POST', `/change-requests/${encodeURIComponent(id)}/approve-deploy`, { confirm_purge: confirmPurge })
  },
  /** Puts a crate the agent asked for on the site's allow-list (E12-14). */
  approveCrate(id: string, name: string): Promise<{ crate: string; approved: boolean }> {
    return request('POST', `/change-requests/${encodeURIComponent(id)}/crates/${encodeURIComponent(name)}/approve`)
  },
  /** Raises a change's AI budget after it paused at it (E12-11). */
  raiseBudget(id: string, usd: number): Promise<{ budget_micros: number }> {
    return request('POST', `/change-requests/${encodeURIComponent(id)}/budget`, { usd })
  },
  /** Needs a fresh step-up: accepts a perf regression for the checked commit (E11-11). */
  acceptPerf(id: string, reason: string): Promise<{ sha: string; accepted: boolean }> {
    return request('POST', `/change-requests/${encodeURIComponent(id)}/accept-perf`, { reason })
  },
  resumeChangeRequest(id: string): Promise<{ ok: boolean }> {
    return request('POST', `/change-requests/${encodeURIComponent(id)}/resume`)
  },
  discardChangeRequest(id: string): Promise<{ ok: boolean }> {
    return request('POST', `/change-requests/${encodeURIComponent(id)}/discard`)
  },

  /** Mints a short-lived preview link for a change request (served outside /api). */
  async previewLink(id: string): Promise<{ url: string; expires_at: string }> {
    const res = await fetch(`/preview/${encodeURIComponent(id)}`, {
      method: 'POST',
      headers: { Accept: 'application/json', ...(csrfToken ? { 'X-CSRF-Token': csrfToken } : {}) },
      credentials: 'same-origin',
    })
    const data = (await res.json().catch(() => ({}))) as { url?: string; expires_at?: string; error?: { code?: string; message?: string } }
    if (!res.ok || !data.url) {
      throw new ApiError(res.status, data.error?.code ?? `http_${res.status}`, data.error?.message ?? 'The preview isn’t available.')
    }
    return { url: data.url, expires_at: data.expires_at ?? '' }
  },
  /** Repoints the site to the release before `id` (which must be active). Needs a fresh step-up. */
  rollbackRelease(id: string, reason?: string): Promise<{ active_id: string | null }> {
    return request('POST', `/releases/${encodeURIComponent(id)}/rollback`, reason ? { reason } : {})
  },
  /** Makes an earlier release in the rollback window live again (E10-06). */
  reactivateRelease(id: string, reason?: string): Promise<{ active_id: string; replaced_id: string | null }> {
    return request('POST', `/releases/${encodeURIComponent(id)}/reactivate`, reason ? { reason } : {})
  },
}
