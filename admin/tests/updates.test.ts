// E07-11: the dashboard's core update notice (notify only).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import UpdateNotice from '../src/components/UpdateNotice.vue'
import { store } from '../src/store'
import type { UpdateStatus } from '../src/api'
import { mockFetch } from './helpers'

const AVAILABLE: UpdateStatus = {
  enabled: true,
  current: '0.1.0',
  update_available: true,
  latest: { version: '0.3.0', name: 'wordrust 0.3', notes: 'Faster pages.\n<script>alert(1)</script>', url: 'https://example.org/r/0.3.0', published_at: '2026-10-01T00:00:00Z' },
  newer: [
    { version: '0.3.0', name: 'wordrust 0.3', notes: 'Faster pages.\n<script>alert(1)</script>', url: 'https://example.org/r/0.3.0', published_at: '2026-10-01T00:00:00Z' },
    { version: '0.2.0', name: null, notes: '', url: null, published_at: null },
  ],
  instructions: 'To move to 0.3.0, back up the site, then run `cms upgrade` on the server.',
  docs: 'docs/ops/releases.md#8-core-upgrades',
  error: null,
}

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'admin' }
  document.documentElement.lang = 'en'
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('update notice', () => {
  it('shows the newer version, instructions and plain-text notes', async () => {
    mockFetch({ 'GET /updates': { body: AVAILABLE } })
    const w = mount(UpdateNotice, { attachTo: document.body })
    await flushPromises()
    expect(w.get('h2').text()).toBe('wordrust 0.3.0 is available')
    expect(w.text()).toContain("You're running 0.1.0.")
    expect(w.text()).toContain('cms upgrade')
    const toggle = w.get('button')
    await toggle.trigger('click')
    expect(toggle.attributes('aria-expanded')).toBe('true')
    expect(w.findAll('article')).toHaveLength(2)
    // External notes never become markup.
    expect(w.find('script').exists()).toBe(false)
    expect(w.get('pre').text()).toContain('<script>alert(1)</script>')
    const res = await axe.run(w.element, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
    expect(res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
  })

  it('stays quiet when up to date or disabled', async () => {
    for (const body of [
      { ...AVAILABLE, update_available: false, latest: null, newer: [] },
      { ...AVAILABLE, enabled: false, update_available: false, latest: null, newer: [], instructions: '' },
    ]) {
      mockFetch({ 'GET /updates': { body } })
      const w = mount(UpdateNotice)
      await flushPromises()
      expect(w.text()).toBe('')
      w.unmount()
    }
  })

  it('is not requested for non-admins', async () => {
    store.user = { id: 'u2', email: 'e@example.com', display_name: 'E', role: 'editor' }
    const { calls } = mockFetch({ 'GET /updates': { body: AVAILABLE } })
    mount(UpdateNotice)
    await flushPromises()
    expect(calls).toHaveLength(0)
  })
})
