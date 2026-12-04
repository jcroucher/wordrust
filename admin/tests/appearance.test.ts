// E06-10: the Appearance screen switches themes through a release.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import AppearanceView from '../src/views/AppearanceView.vue'
import { store } from '../src/store'
import { setCsrfToken } from '../src/api'
import type { ThemeList } from '../src/siteApi'
import { mockFetch, testRouter } from './helpers'

const LIST: ThemeList = {
  active: 'default',
  release: null,
  items: [
    { id: 'default', name: 'Default', version: '1.0.0', description: 'Calm.', source: 'bundled', active: true },
    { id: 'ledger', name: 'Ledger', version: '1.0.0', description: 'Bold.', source: 'bundled', active: false },
  ],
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
  const router = testRouter()
  await router.push('/appearance')
  const w = mount(AppearanceView, { attachTo: document.body, global: { plugins: [router] } })
  await flushPromises()
  return w
}

describe('Appearance', () => {
  it('lists themes with the active one chosen and the button disabled', async () => {
    mockFetch({ 'GET /appearance/themes': { body: LIST } })
    const w = await mountView()
    expect(w.get('h1').text()).toBe('Appearance')
    expect((w.get('#theme-default').element as HTMLInputElement).checked).toBe(true)
    expect(w.text()).toContain('Active')
    expect(w.get('button[type="submit"]').attributes('disabled')).toBeDefined()
    const res = await axe.run(w.element.parentElement!, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
    expect(res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
  })

  it('steps up, then switches and reports the release', async () => {
    let switched = false
    const { calls } = mockFetch({
      'GET /appearance/themes': () => ({
        body: switched
          ? { ...LIST, active: 'ledger', items: LIST.items.map((t) => ({ ...t, active: t.id === 'ledger' })) }
          : LIST,
      }),
      'POST /auth/step-up': { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } },
      'POST /appearance/theme': () => {
        switched = true
        return { body: { theme: 'ledger', release_id: '0192abcd-0000-7000-8000-000000000000', change_request_id: 'cr_1', commit_sha: 'abc' } }
      },
    })
    const w = await mountView()
    await w.get('#theme-ledger').setValue(true)
    expect(w.get('button[type="submit"]').text()).toBe('Switch to Ledger')
    await w.get('#appearance-password').setValue('pw')
    await w.get('form').trigger('submit')
    await flushPromises()
    expect(calls.map((c) => `${c.method} ${c.url}`)).toContain('POST /api/v1/auth/step-up')
    const post = calls.find((c) => c.url.endsWith('/appearance/theme'))!
    expect(post.body).toEqual({ theme: 'ledger' })
    expect(post.headers['X-CSRF-Token']).toBe('csrf-1')
    expect(w.get('[role="status"]').text()).toContain('0192abcd')
    expect((w.get('#theme-ledger').element as HTMLInputElement).checked).toBe(true)
  })

  it('uploads a WordPress theme as a change request (E16b-06)', async () => {
    const { calls } = mockFetch({
      'GET /appearance/themes': { body: LIST },
      'POST /appearance/import': { status: 201, body: { change_request: 'cr_tt5' } },
    })
    const w = await mountView()
    const file = new File([new Uint8Array([0x50, 0x4b, 3, 4])], 'twentytwentyfive.zip', { type: 'application/zip' })
    const input = w.get('#import-file')
    Object.defineProperty(input.element, 'files', { value: [file] })
    await input.trigger('change')
    await w.findAll('form')[1].trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.url.endsWith('/appearance/import'))!
    expect(post.body).toBeInstanceOf(FormData)
    expect(((post.body as FormData).get('theme') as File).name).toBe('twentytwentyfive.zip')
    expect(w.get('.import-theme [role="status"]').text()).toContain('its change request')
    expect(w.get('.import-theme a').attributes('href')).toContain('/changes/cr_tt5')
    const res = await axe.run(w.element.parentElement!, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
    expect(res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
  })

  it('shows why a switch failed', async () => {
    mockFetch({
      'GET /appearance/themes': { body: LIST },
      'POST /auth/step-up': { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } },
      'POST /appearance/theme': { status: 422, body: { error: { code: 'release_failed', message: 'loading the release’s theme: missing templates/home.json' } } },
    })
    const w = await mountView()
    await w.get('#theme-ledger').setValue(true)
    await w.get('#appearance-password').setValue('pw')
    await w.get('form').trigger('submit')
    await flushPromises()
    expect(w.get('[role="alert"]').text()).toContain('missing templates/home.json')
  })
})
