// E07-08: the settings screen (site, address/domain change, permalinks, module forms).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import SettingsView from '../src/views/SettingsView.vue'
import { store } from '../src/store'
import { setCsrfToken } from '../src/api'
import type { SettingsDoc } from '../src/siteApi'
import { mockFetch } from './helpers'

function doc(): SettingsDoc {
  return {
    site: { title: 'My Site', tagline: '', url: 'https://new.example', timezone: 'UTC', locale: 'en', registration: false, previous_hosts: [] },
    permalinks: [
      { type: 'core.article', label: 'Posts', pattern: '/{yyyy}/{mm}/{slug}', default: '/{yyyy}/{mm}/{slug}', editable: true },
      { type: 'core.page', label: 'Pages', pattern: '/{path}', default: '/{path}', editable: false },
    ],
    permalink_presets: [
      { pattern: '/{yyyy}/{mm}/{slug}', label: 'Month and name' },
      { pattern: '/{slug}', label: 'Post name' },
    ],
    modules: [
      {
        id: 'events',
        description: 'Events with RSVPs.',
        fields: [
          { key: 'reminder_hours', type: 'int', label: 'Reminder (hours before)', help: null, min: 1, max: 168, options: null, supported: true, value: 24, default: 24 },
          { key: 'api_token', type: 'secret', label: 'Map API token', help: null, min: null, max: null, options: null, supported: true, set: true },
        ],
      },
    ],
  }
}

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

async function mountView() {
  const w = mount(SettingsView, { attachTo: document.body })
  await flushPromises()
  return w
}

describe('Settings', () => {
  it('saves site settings and shows field errors', async () => {
    let fail = true
    const { calls } = mockFetch({
      'GET /settings': { body: doc() },
      'GET /site/domain-changes': { body: { items: [] } },
      'PATCH /settings': (c) => {
        if (fail) {
          fail = false
          return { status: 422, body: { error: { code: 'invalid', message: 'Check the time zone.', fields: { timezone: 'Choose a time zone like Europe/London or UTC.' } } } }
        }
        const d = doc()
        Object.assign(d.site, (c.body as { site: object }).site)
        return { body: d }
      },
    })
    const w = await mountView()
    expect((w.get('#site-title').element as HTMLInputElement).value).toBe('My Site')
    await w.get('#site-title').setValue('Harbour Arts')
    await w.get('#site-timezone').setValue('nowhere')
    await w.get('#site-registration').setValue(true)
    await w.get('form').trigger('submit')
    await flushPromises()
    expect(w.text()).toContain('Choose a time zone like Europe/London or UTC.')
    expect(w.get('#site-timezone').attributes('aria-invalid')).toBe('true')
    await w.get('#site-timezone').setValue('Europe/London')
    await w.get('form').trigger('submit')
    await flushPromises()
    const body = calls.filter((c) => c.method === 'PATCH').at(-1)!.body
    expect(body).toEqual({ site: { title: 'Harbour Arts', tagline: '', timezone: 'Europe/London', locale: 'en', registration: true } })
    expect(w.text()).not.toContain('Choose a time zone like')
  })

  it('chooses a front page and a posts page', async () => {
    const { calls } = mockFetch({
      'GET /settings': { body: doc() },
      'GET /site/domain-changes': { body: { items: [] } },
      'GET /objects/core.page': {
        body: {
          items: [
            { id: 'p-home', title: 'Home', status: 'published', updated_at: '2026-10-01T00:00:00Z' },
            { id: 'p-blog', title: 'Blog', status: 'published', updated_at: '2026-10-01T00:00:00Z' },
          ],
          next_cursor: null,
        },
      },
      'PATCH /settings': (c) => {
        const d = doc()
        Object.assign(d.site, (c.body as { site: object }).site)
        return { body: d }
      },
    })
    const w = await mountView()
    expect(calls.find((c) => c.url.includes('/objects/core.page'))!.url).toContain('status=published')
    // The posts page only matters with a front page.
    expect(w.find('#reading-posts').exists()).toBe(false)
    await w.get('#reading-front').setValue('p-home')
    const posts = w.get('#reading-posts')
    expect(posts.findAll('option').map((o) => o.text())).toEqual(['None', 'Blog'])
    await posts.setValue('p-blog')
    await w.get('#reading-heading').element.closest('section')!.querySelector('form')!.dispatchEvent(new Event('submit'))
    await flushPromises()
    expect(calls.filter((c) => c.method === 'PATCH').at(-1)!.body).toEqual({ site: { front_page: 'p-home', posts_page: 'p-blog' } })
    expect((w.get('#reading-front').element as HTMLSelectElement).value).toBe('p-home')
    // Back to the latest posts: both are cleared.
    await w.get('#reading-front').setValue('')
    await w.get('#reading-heading').element.closest('section')!.querySelector('form')!.dispatchEvent(new Event('submit'))
    await flushPromises()
    expect(calls.filter((c) => c.method === 'PATCH').at(-1)!.body).toEqual({ site: { front_page: null, posts_page: null } })
    expect((await axe.run(w.element)).violations).toEqual([])
  })

    it('changes a permalink pattern and reports moved items', async () => {
    const { calls } = mockFetch({
      'GET /settings': { body: doc() },
      'GET /site/domain-changes': { body: { items: [] } },
      'PATCH /settings': () => {
        const d = doc()
        d.permalinks[0]!.pattern = '/{slug}'
        return { body: { ...d, rerouted: 3 } }
      },
    })
    const w = await mountView()
    expect(w.text()).toContain('Pages use their place in the page tree')
    await w.get('#pl-core\\.article-\\/\\{slug\\}').setValue(true)
    await w.findAll('form')[2]!.trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.method === 'PATCH')!.body).toEqual({ permalinks: { 'core.article': '/{slug}' } })
    expect(w.text()).toContain('3 items moved')
    // Custom patterns go through as typed.
    await w.get('#pl-core\\.article-custom').setValue(true)
    await w.get('#pl-core\\.article-pattern').setValue('/blog/{slug}')
    await w.findAll('form')[2]!.trigger('submit')
    await flushPromises()
    expect(calls.filter((c) => c.method === 'PATCH').at(-1)!.body).toEqual({ permalinks: { 'core.article': '/blog/{slug}' } })
  })

  it('module secrets are write-only', async () => {
    const { calls } = mockFetch({
      'GET /settings': { body: doc() },
      'GET /site/domain-changes': { body: { items: [] } },
      'PUT /settings/modules/events': (c) => {
        const d = doc().modules[0]!
        const b = c.body as Record<string, unknown>
        d.fields[1]!.set = b.api_token !== null
        return { body: d }
      },
    })
    const w = await mountView()
    const secret = w.get('#module-events-api_token')
    expect((secret.element as HTMLInputElement).value).toBe('')
    expect(secret.attributes('type')).toBe('password')
    expect(w.text()).toContain('A value is saved. It can’t be shown again.')
    // Saving without typing leaves the secret alone.
    await w.get('#module-events-reminder_hours').setValue('48')
    await w.findAll('form').at(-1)!.trigger('submit')
    await flushPromises()
    expect(calls.at(-1)!.body).toEqual({ reminder_hours: 48 })
    await w.get('#module-events-api_token').setValue('tok-123')
    await w.findAll('form').at(-1)!.trigger('submit')
    await flushPromises()
    expect(calls.at(-1)!.body).toEqual({ reminder_hours: 24, api_token: 'tok-123' })
    expect((w.get('#module-events-api_token').element as HTMLInputElement).value).toBe('')
    await w.get('button.btn--quiet').trigger('click')
    await flushPromises()
    expect(calls.at(-1)!.body).toEqual({ api_token: null })
    expect(w.text()).toContain('No value saved.')
  })

  it('starts a domain change with step-up and lists progress; axe clean', async () => {
    let started = false
    const { calls } = mockFetch({
      'GET /settings': { body: doc() },
      'GET /site/domain-changes': () => ({
        body: {
          items: started
            ? [{ id: 'd1', old_host: 'old.example', new_base: 'https://new.example', status: 'running', items_scanned: 50, items_rewritten: 10, links_rewritten: 12, created_at: '2026-10-16T00:00:00Z', finished_at: null }]
            : [],
        },
      }),
      'POST /auth/step-up': { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } },
      'POST /site/domain-change': () => {
        started = true
        return { status: 202, body: {} }
      },
    })
    const w = await mountView()
    expect(w.text()).toContain('https://new.example')
    await w.get('#domain-old').setValue('https://old.example')
    await w.get('#domain-password').setValue('pw')
    await w.findAll('form')[1]!.trigger('submit')
    await flushPromises()
    expect(calls.map((c) => c.url)).toContain('/api/v1/auth/step-up')
    expect(calls.find((c) => c.url.endsWith('/site/domain-change'))!.body).toEqual({ from: 'https://old.example' })
    expect(w.get('table').text()).toContain('old.example')
    const res = await axe.run(w.element.parentElement!, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
    expect(res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
  })

  it('tells non-admins it is for admins', async () => {
    store.user = { id: 'u2', email: 'e@example.com', display_name: 'E', role: 'editor' }
    const { calls } = mockFetch({})
    const w = await mountView()
    expect(w.text()).toContain('Only admins')
    expect(calls).toHaveLength(0)
  })
})
