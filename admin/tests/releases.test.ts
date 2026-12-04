import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import axe from 'axe-core'
import ReleasesView from '../src/views/ReleasesView.vue'
import { setCsrfToken, type Release } from '../src/api'
import { store } from '../src/store'
import { mockFetch, testRouter } from './helpers'

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'Ada', role: 'admin' }
  store.checked = true
  setCsrfToken('csrf-1')
})
afterEach(() => vi.unstubAllGlobals())

function release(over: Partial<Release>): Release {
  return {
    id: 'r1',
    commit_sha: '0123456789abcdef0123456789abcdef01234567',
    artifact_hash: 'ab'.repeat(32),
    status: 'superseded',
    previous_id: null,
    modules: [{ id: 'events', version: '1.4.0' }],
    failure: null,
    rollback_reason: null,
    rolled_back_automatically: false,
    rolled_back_by: null,
    created_at: '2026-10-13T10:00:00Z',
    activated_at: '2026-10-13T10:00:05Z',
    deactivated_at: null,
    change_request: { id: 'cr_1', title: 'Add events' },
    approved_by: 'Ada',
    ...over,
  }
}

const timeline = {
  items: [
    release({ id: 'r3', status: 'active', previous_id: 'r1', change_request: { id: 'cr_3', title: 'Bigger buttons' } }),
    release({
      id: 'r2',
      status: 'rolled_back',
      previous_id: 'r1',
      rolled_back_automatically: true,
      rollback_reason: 'Automatic rollback: module trap rate 100.0% over 20 calls (previous release 0.0%).',
      change_request: { id: 'cr_2', title: 'Broken change' },
    }),
    release({ id: 'r4', status: 'failed', failure: 'site.note v2 → v3 is destructive', activated_at: null }),
    release({ id: 'r1' }),
  ],
  active_id: 'r3',
}

async function mountView(routes: Parameters<typeof mockFetch>[0]) {
  const mock = mockFetch(routes)
  const router = testRouter()
  await router.push('/releases')
  const w = mount(ReleasesView, { global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  return { w, ...mock }
}

describe('ReleasesView', () => {
  it('shows each release’s migrations with backfill progress (E10-08)', async () => {
    const run = {
      type_id: 'site.note',
      class: 'backfill' as const,
      status: 'running' as const,
      from_version: 2,
      to_version: 3,
      error: null,
      rows: 1200,
      step: 0,
      steps: 2,
      started_at: '2026-10-17T10:00:00Z',
      finished_at: null,
    }
    const body = {
      items: [
        release({ id: 'r5', status: 'migrating', activated_at: null, migrations: [run] }),
        release({
          id: 'r1',
          migrations: [{ ...run, type_id: 'site.event', class: 'create' as const, status: 'done' as const, from_version: null, to_version: 1, rows: 0, steps: 0 }],
        }),
      ],
      active_id: 'r1',
    }
    const { w } = await mountView({ 'GET /releases': { body } })
    const entries = w.findAll('li.timeline__item')
    expect(entries[0]!.text()).toContain('Migrating')
    expect(entries[0]!.text()).toContain('site.note v2 → v3, backfill: 1,200 rows copied (step 1 of 2), in progress')
    expect(entries[1]!.text()).toContain('site.event created at v1, done')
    w.unmount()
  })

  it('shows the timeline, the data banner and why releases failed or rolled back', async () => {
    const { w } = await mountView({ 'GET /releases': { body: timeline } })
    expect(w.find('[role="note"]').text()).toContain('Content, uploads and other data written since stay')
    const entries = w.findAll('li.timeline__item')
    expect(entries).toHaveLength(4)
    expect(entries[0]!.text()).toContain('Live')
    expect(entries[0]!.text()).toContain('Bigger buttons')
    expect(entries[0]!.attributes('aria-current')).toBe('true')
    expect(entries[1]!.text()).toContain('Rolled back automatically')
    expect(entries[1]!.text()).toContain('module trap rate 100.0%')
    expect(entries[2]!.text()).toContain('Failed: site.note v2 → v3 is destructive')
    expect(entries[3]!.text()).toContain('012345678')
    // Only the live release can be rolled back.
    const buttons = w.findAll('button').filter((b) => b.text() === 'Roll back release')
    expect(buttons).toHaveLength(1)
    w.unmount()
  })

  it('steps up with the password, then rolls back and reloads', async () => {
    let rolledBack = false
    const { w, calls } = await mountView({
      'GET /releases': () => ({
        body: rolledBack
          ? { items: [release({ id: 'r3', status: 'rolled_back', rollback_reason: 'wrong colours' }), release({ id: 'r1', status: 'active' })], active_id: 'r1' }
          : timeline,
      }),
      'POST /auth/step-up': (c) =>
        (c.body as { password: string }).password === 'pw'
          ? { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } }
          : { status: 401, body: { error: { code: 'invalid_credentials', message: 'nope' } } },
      'POST /releases/r3/rollback': () => {
        rolledBack = true
        return { body: { active_id: 'r1' } }
      },
    })
    await w.findAll('button').find((b) => b.text() === 'Roll back release')!.trigger('click')
    await flushPromises()
    expect(document.activeElement?.id).toBe('rollback-heading')

    // A wrong password is reported and nothing is rolled back.
    await w.find('#rollback-password').setValue('bad')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(w.find('.field__error').text()).toContain('isn’t right')
    expect(calls.some((c) => c.url.endsWith('/rollback'))).toBe(false)

    await w.find('#rollback-password').setValue('pw')
    await w.find('#rollback-reason').setValue('wrong colours')
    await w.find('form').trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.url.endsWith('/releases/r3/rollback'))!
    expect(post.method).toBe('POST')
    expect(post.body).toEqual({ reason: 'wrong colours' })
    expect(post.headers['X-CSRF-Token']).toBe('csrf-1')
    expect(w.find('#rollback-heading').exists()).toBe(false)
    expect(w.findAll('li.timeline__item')[0]!.text()).toContain('wrong colours')
    expect(store.announcement === '' || store.announcement.includes('Rolled back')).toBe(true)
    w.unmount()
  })

  it('rolls back to any release in the window, and greys out the ones outside it (E10-06)', async () => {
    let done = false
    const windowed = {
      items: [
        release({ id: 'r9', status: 'active', in_window: true, change_request: { id: 'cr_9', title: 'Newest' } }),
        release({ id: 'r8', status: 'superseded', in_window: true, change_request: { id: 'cr_8', title: 'Three back' } }),
        release({ id: 'r0', status: 'superseded', in_window: false, change_request: { id: 'cr_0', title: 'Ancient' } }),
      ],
      active_id: 'r9',
      rollback_window: 10,
    }
    const { w, calls } = await mountView({
      'GET /releases': () => ({ body: done ? { ...windowed, active_id: 'r8' } : windowed }),
      'POST /auth/step-up': { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } },
      'POST /releases/r8/reactivate': () => {
        done = true
        return { body: { active_id: 'r8', replaced_id: 'r9' } }
      },
    })
    const items = w.findAll('li.timeline__item')
    const outside = items[2]!.find('button')
    expect(outside.attributes('disabled')).toBeDefined()
    expect(items[2]!.text()).toContain('Outside the rollback window (the last 10 live releases)')
    const back = items[1]!.find('button')
    expect(back.attributes('aria-label')).toBe('Roll back to release 0123456789ab')
    await back.trigger('click')
    await flushPromises()
    expect(w.find('#rollback-heading').text()).toContain('live again')
    await w.find('#rollback-password').setValue('pw')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(calls.some((c) => c.url.endsWith('/releases/r8/reactivate') && c.method === 'POST')).toBe(true)
    expect(calls.some((c) => c.url.endsWith('/rollback'))).toBe(false)
    w.unmount()
  })

  it('hides the rollback button from non-admins', async () => {
    store.user = { id: 'u2', email: 'e@example.com', display_name: 'Ed', role: 'editor' }
    const { w } = await mountView({ 'GET /releases': { body: timeline } })
    expect(w.findAll('button').some((b) => b.text() === 'Roll back release')).toBe(false)
    w.unmount()
  })

  it('reports a load error', async () => {
    const { w } = await mountView({
      'GET /releases': { status: 403, body: { error: { code: 'forbidden', message: 'Only admins can manage releases.' } } },
    })
    expect(w.find('[role="alert"]').text()).toContain('Only admins')
    w.unmount()
  })

  it('has no serious accessibility violations, with the rollback form open', async () => {
    document.documentElement.lang = 'en'
    HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
    const { w } = await mountView({ 'GET /releases': { body: timeline } })
    await w.findAll('button').find((b) => b.text() === 'Roll back release')!.trigger('click')
    await flushPromises()
    const res = await axe.run(w.element.parentElement!, {
      rules: { 'color-contrast': { enabled: false }, region: { enabled: false } },
    })
    const serious = res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)
    expect(serious).toEqual([])
    w.unmount()
  })
})
