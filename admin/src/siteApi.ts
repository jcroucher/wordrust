// Site administration endpoints (M1: appearance, settings, install wizard,
// health, logs and jobs). Kept apart from api.ts to keep that file's history
// readable; every call still goes through api.ts's `request`.
import { request } from './api'

// Appearance (E06-10)
export interface ThemeEntry {
  id: string
  name: string
  version: string
  description: string | null
  /** `site` (the site repo) or `bundled` (shipped with core). */
  source: 'site' | 'bundled'
  active: boolean
}

export interface ThemeList {
  active: string | null
  release: { id: string; commit: string } | null
  items: ThemeEntry[]
}

export interface ThemeSwitch {
  theme: string
  release_id: string
  change_request_id: string
  commit_sha: string
}

// Settings (E07-08)
export interface SiteSettingsInfo {
  title: string
  tagline: string
  /** The configured address (CMS_BASE_URL); moved with the domain change flow. */
  url: string
  timezone: string
  locale: string
  registration: boolean
  previous_hosts: string[]
  /** A page shown at `/` instead of the latest posts. */
  front_page?: string | null
  /** The page whose address lists the latest posts, when there's a front page. */
  posts_page?: string | null
}

export interface PermalinkSetting {
  type: string
  label: string
  pattern: string
  default: string
  editable: boolean
}

export type ModuleFieldType = 'text' | 'textarea' | 'int' | 'bool' | 'select' | 'url' | 'email' | 'secret'

export interface ModuleField {
  key: string
  type: ModuleFieldType | string
  label: string
  help: string | null
  min: number | null
  max: number | null
  options: string[] | null
  supported: boolean
  /** Not present for secrets. */
  value?: unknown
  default?: unknown
  /** Secrets only: whether a value is stored. */
  set?: boolean
}

export interface ModuleSettingsForm {
  id: string
  description: string | null
  fields: ModuleField[]
}

export interface SettingsDoc {
  site: SiteSettingsInfo
  permalinks: PermalinkSetting[]
  permalink_presets: { pattern: string; label: string }[]
  modules: ModuleSettingsForm[]
  /** After a permalink change: how many items moved. */
  rerouted?: number
}

export interface SettingsPatch {
  site?: Partial<Pick<SiteSettingsInfo, 'title' | 'tagline' | 'timezone' | 'locale' | 'registration' | 'front_page' | 'posts_page'>>
  permalinks?: Record<string, string | null>
}

export interface DomainChange {
  id: string
  old_host: string
  new_base: string
  status: string
  items_scanned: number
  items_rewritten: number
  links_rewritten: number
  created_at: string
  finished_at: string | null
}

// Install wizard (E07-09)
export interface InstallInfo {
  status: 'fresh' | 'installed' | 'populated'
  /** Why the wizard won't run (installed or populated). */
  message?: string
  site?: { url: string; title: string; timezone: string; locale: string }
  themes?: { id: string; name: string; description: string | null; active: boolean }[]
  ai_providers?: string[]
}

export interface InstallKey {
  /** `wrk1-…`: the master key, shown once for the backup. */
  key: string
  fingerprint: string
  file: string
}

export interface InstallAnswers {
  code: string
  site: { title: string; tagline: string; timezone: string; locale: string }
  admin: { email: string; name: string; password: string }
  theme: string | null
  ai: { provider: string }
  key_backup: { acknowledged: boolean; fingerprint: string } | null
}

export interface InstallDone {
  user: import('./api').User
  csrf_token: string
  theme_release: string | null
  warning: string | null
}

// Developer → Health, Logs, Jobs (E07-10)
export interface HealthReport {
  ok: boolean
  warnings: string[]
  version: string
  database: { ok: boolean; round_trip_ms: number; connections: number; idle: number }
  jobs: { ready: number; scheduled: number; running: number; dead: number; done_last_day: number; oldest_ready_seconds: number | null }
  release: {
    active: { id: string; commit: string; activated_at: string | null } | null
    live_in_this_process: { id: string; commit: string } | null
    theme: string | null
    modules: number
  }
  disk: { data_root: string; free_bytes: number | null; total_bytes: number | null }
}

export interface LogEntry {
  seq: number
  at: string
  level: 'ERROR' | 'WARN' | 'INFO' | 'DEBUG' | 'TRACE'
  target: string
  module: string | null
  message: string
  fields: string
}

export type JobStatus = 'queued' | 'running' | 'done' | 'dead'

export interface JobEntry {
  id: string
  name: string
  module: string | null
  status: JobStatus
  attempts: number
  max_attempts: number
  last_error: string | null
  run_at: string
  created_at: string
  finished_at: string | null
  release_id: string | null
}

function query(params: Record<string, string | number | undefined>): string {
  const q = new URLSearchParams()
  for (const [k, v] of Object.entries(params)) if (v !== undefined && v !== '') q.set(k, String(v))
  const s = q.toString()
  return s ? `?${s}` : ''
}

export const siteApi = {
  themes(): Promise<ThemeList> {
    return request('GET', '/appearance/themes')
  },
  /** Creates and deploys a release with the theme. Needs a fresh step-up. */
  switchTheme(theme: string): Promise<ThemeSwitch> {
    return request('POST', '/appearance/theme', { theme })
  },
  /** Uploads a WordPress theme .zip: the builder converts it into a change request (E16b-06). */
  importTheme(file: File): Promise<{ change_request: string }> {
    const fd = new FormData()
    fd.append('theme', file, file.name)
    return request('POST', '/appearance/import', fd)
  },
  settings(): Promise<SettingsDoc> {
    return request('GET', '/settings')
  },
  updateSettings(patch: SettingsPatch): Promise<SettingsDoc> {
    return request('PATCH', '/settings', patch)
  },
  /** Secrets: a string sets, null clears. Other fields: null resets to the default. */
  updateModuleSettings(id: string, values: Record<string, unknown>): Promise<ModuleSettingsForm> {
    return request('PUT', `/settings/modules/${encodeURIComponent(id)}`, values)
  },
  /** E04-13: after CMS_BASE_URL points at the new address. Needs a fresh step-up. */
  startDomainChange(from: string): Promise<DomainChange> {
    return request('POST', '/site/domain-change', { from })
  },
  async domainChanges(): Promise<DomainChange[]> {
    const r = await request<{ items: DomainChange[] }>('GET', '/site/domain-changes')
    return r.items ?? []
  },
  installInfo(): Promise<InstallInfo> {
    return request('GET', '/install')
  },
  installKey(code: string): Promise<InstallKey> {
    return request('POST', '/install/key', { code })
  },
  completeInstall(answers: InstallAnswers): Promise<InstallDone> {
    return request('POST', '/install', answers)
  },
  health(): Promise<HealthReport> {
    return request('GET', '/developer/health')
  },
  logs(filter: { module?: string; level?: string; q?: string }): Promise<{ items: LogEntry[]; modules: string[] }> {
    return request('GET', `/developer/logs${query(filter)}`)
  },
  jobs(filter: { status?: JobStatus | ''; module?: string }): Promise<{ items: JobEntry[]; counts: Partial<Record<JobStatus, number>> }> {
    return request('GET', `/developer/jobs${query(filter)}`)
  },
  retryJob(id: string): Promise<{ id: string; status: JobStatus }> {
    return request('POST', `/developer/jobs/${encodeURIComponent(id)}/retry`)
  },
  /** `.cms/registry.json` of the live release (E07-12 Contracts). */
  registry(): Promise<Registry> {
    return request('GET', '/registry')
  },
  /** The perf harness's latest report and the gate's recent budgets (E07-12). */
  perf(): Promise<PerfOverview> {
    return request('GET', '/developer/perf')
  },
}

export interface RegistryContract {
  kind: 'command' | 'query' | 'event' | 'interceptor' | 'filter'
  owner: string
  permission?: string
  subscribers?: { module: string; order?: number; types?: string[]; fail_closed?: boolean }[]
  minor?: number
  deprecated?: { since?: string; replacement?: string; removal?: string } | null
  exposure?: { rest?: string; mcp?: string }
}

export interface Registry {
  contracts: Record<string, RegistryContract>
  egress_allow_list?: string[]
}

export interface PerfScenario {
  key: string
  label: string
  rps: number | null
  p50_ms: number | null
  p95_ms: number | null
  p99_ms: number | null
  error_rate: number | null
  pass: boolean
}

export interface PerfOverview {
  harness: { at: string | null; scenarios: PerfScenario[]; rss_mb_max: number | null; targets_pass: boolean | null } | null
  gate: { change_request: string; sha: string; at: string; status: string; summary: string }[]
  report_path: string
}
