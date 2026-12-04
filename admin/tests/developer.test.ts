// E07-10: Developer → Health, Logs, Jobs.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import HealthView from '../src/views/HealthView.vue'
import LogsView from '../src/views/LogsView.vue'
import JobsView from '../src/views/JobsView.vue'
import ContractsView from '../src/views/ContractsView.vue'
import PerformanceView from '../src/views/PerformanceView.vue'
import { store } from '../src/store'
import { setCsrfToken } from '../src/api'
import type { HealthReport, JobEntry } from '../src/siteApi'
import { mockFetch, testRouter } from './helpers'

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'admin' }
  store.checked = true
  setCsrfToken('csrf-1')
  document.documentElement.lang = 'en'
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

async function at(component: object, path: string) {
  const router = testRouter()
  await router.push(path)
  const w = mount(component, { attachTo: document.body, global: { plugins: [router] } })
  await flushPromises()
  return w
}

const a11y = async (el: Element) =>
  (await axe.run(el, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })).violations
    .filter((v) => v.impact === 'serious' || v.impact === 'critical')
    .map((v) => v.id)

const HEALTH: HealthReport = {
  ok: false,
  warnings: ['1 job(s) gave up (dead letters). Retry them from Jobs.'],
  version: '0.1.0',
  database: { ok: true, round_trip_ms: 0.8, connections: 4, idle: 3 },
  jobs: { ready: 2, scheduled: 1, running: 0, dead: 1, done_last_day: 40, oldest_ready_seconds: 3 },
  release: { active: { id: 'r1', commit: 'abcdef1234567890', activated_at: null }, live_in_this_process: { id: 'r1', commit: 'abcdef1234567890' }, theme: 'ledger', modules: 2 },
  disk: { data_root: '/data', free_bytes: 5 * 1024 ** 3, total_bytes: 20 * 1024 ** 3 },
}

describe('developer screens', () => {
  it('Health shows each area and the warnings', async () => {
    mockFetch({ 'GET /developer/health': { body: HEALTH } })
    const w = await at(HealthView, '/developer/health')
    expect(w.get('[role="status"]').text()).toContain('gave up')
    expect(w.text()).toContain('0.8 ms round trip')
    expect(w.text()).toContain('5.0 GB free of 20.0 GB')
    expect(w.text()).toContain('abcdef123456')
    expect(w.get('a[href="/admin/developer/jobs?status=dead"]').text()).toBe('1 dead')
    expect(await a11y(w.element.parentElement!)).toEqual([])
  })

  it('Logs filter by module and show what the server sent (already redacted)', async () => {
    const { calls } = mockFetch({
      'GET /developer/logs': () => ({
        body: {
          items: [{ seq: 2, at: '2026-10-16T00:00:00Z', level: 'WARN', target: 'module', module: 'events', message: 'reminder failed api_key=[redacted]', fields: '' }],
          modules: ['events'],
        },
      }),
    })
    const w = await at(LogsView, '/developer/logs')
    expect(w.text()).toContain('reminder failed api_key=[redacted]')
    expect(w.get('tbody').text()).toContain('events')
    await w.get('#log-module').setValue('events')
    await w.get('#log-level').setValue('warn')
    await w.get('form').trigger('submit')
    await flushPromises()
    expect(calls.at(-1)!.url).toBe('/api/v1/developer/logs?module=events&level=warn')
    expect(await a11y(w.element.parentElement!)).toEqual([])
  })

  it('Jobs retries a dead-lettered job', async () => {
    let dead = true
    const job = (status: JobEntry['status']): JobEntry => ({
      id: 'j1', name: 'events.send-reminder', module: 'events', status, attempts: status === 'dead' ? 5 : 0, max_attempts: 5,
      last_error: 'smtp refused: password=[redacted]', run_at: '2026-10-16T00:00:00Z', created_at: '2026-10-16T00:00:00Z', finished_at: null, release_id: null,
    })
    const { calls } = mockFetch({
      'GET /developer/jobs': () => ({ body: { items: [job(dead ? 'dead' : 'queued')], counts: dead ? { dead: 1 } : { queued: 1 } } }),
      'POST /developer/jobs/j1/retry': () => {
        dead = false
        return { body: { id: 'j1', status: 'queued' } }
      },
    })
    const w = await at(JobsView, '/developer/jobs?status=dead')
    expect(calls[0]!.url).toBe('/api/v1/developer/jobs?status=dead')
    expect(w.text()).toContain('password=[redacted]')
    await w.get('button[aria-label="Retry events.send-reminder"]').trigger('click')
    await flushPromises()
    const post = calls.find((c) => c.method === 'POST')!
    expect(post.headers['X-CSRF-Token']).toBe('csrf-1')
    expect(w.find('button[aria-label="Retry events.send-reminder"]').exists()).toBe(false)
    expect(w.text()).toContain('1 queued')
    expect(await a11y(w.element.parentElement!)).toEqual([])
  })

  it('Contracts lists every registry contract with its providers and subscribers', async () => {
    mockFetch({
      'GET /registry': () => ({
        body: {
          contracts: {
            'events.rsvp@1': { kind: 'command', owner: 'events', permission: 'authenticated', minor: 1 },
            'events.attendees@1': { kind: 'query', owner: 'events', permission: 'events.manage' },
            'user.deleted@1': { kind: 'event', owner: 'core', subscribers: [{ module: 'events' }] },
            'navigation.items.transform@1': { kind: 'filter', owner: 'core', subscribers: [{ module: 'shaper', order: 0, fail_closed: true }] },
            'events.cancel@1': { kind: 'command', owner: 'events', permission: 'authenticated', deprecated: { replacement: 'events.cancel@2' } },
          },
          egress_allow_list: ['api.example.com'],
        },
      }),
    })
    const w = await at(ContractsView, '/developer/contracts')
    const rows = w.findAll('tbody tr')
    expect(rows).toHaveLength(5)
    const text = w.text()
    for (const name of ['events.rsvp@1', 'events.attendees@1', 'user.deleted@1', 'navigation.items.transform@1']) {
      expect(text).toContain(name)
    }
    const rsvp = rows.find((r) => r.text().includes('events.rsvp@1'))!
    expect(rsvp.text()).toContain('events')
    expect(rsvp.text()).toContain('@1.1')
    expect(rows.find((r) => r.text().includes('user.deleted@1'))!.text()).toContain('core')
    expect(text).toContain('fails closed')
    expect(text).toContain('Deprecated: use events.cancel@2')
    expect(text).toContain('api.example.com')
    await w.get('#contracts-kind').setValue('query')
    expect(w.findAll('tbody tr')).toHaveLength(1)
    expect(await a11y(w.element.parentElement!)).toEqual([])
  })

  it('Performance shows the latest p95 per scenario and recent change requests', async () => {
    mockFetch({
      'GET /developer/perf': () => ({
        body: {
          harness: {
            at: '2026-10-19T00:00:00Z',
            rss_mb_max: 151,
            targets_pass: false,
            scenarios: [
              { key: 'cached_anonymous', label: 'P1 Cached anonymous page', rps: 30312, p50_ms: 1.57, p95_ms: 5.24, p99_ms: 11.9, error_rate: 0, pass: false },
              { key: 'uncached_article', label: 'P2 Uncached article page', rps: 2418, p50_ms: 26.1, p95_ms: 45.1, p99_ms: 59, error_rate: 0, pass: false },
            ],
          },
          gate: [{ change_request: 'cr_1', sha: 'abcdef1234567890', at: '2026-10-19T01:00:00Z', status: 'failed', summary: 'Failed: 10 pages are slower than main.' }],
          report_path: '/data/perf/report.json',
        },
      }),
    })
    const w = await at(PerformanceView, '/developer/performance')
    const rows = w.findAll('tbody tr')
    expect(rows[0].text()).toContain('P1 Cached anonymous page')
    expect(rows[0].find('strong').text()).toBe('5.24 ms')
    expect(rows[1].find('strong').text()).toBe('45.1 ms')
    expect(w.text()).toContain('Failed: 10 pages are slower than main.')
    expect(w.get('a[href="/admin/changes/cr_1"]').text()).toBe('cr_1')
    expect(await a11y(w.element.parentElement!)).toEqual([])
  })

  it('Performance says how to get a report when there is none', async () => {
    mockFetch({ 'GET /developer/perf': () => ({ body: { harness: null, gate: [], report_path: '/data/perf/report.json' } }) })
    const w = await at(PerformanceView, '/developer/performance')
    expect(w.text()).toContain('No benchmark report yet')
    expect(w.text()).toContain('/data/perf/report.json')
  })
})
