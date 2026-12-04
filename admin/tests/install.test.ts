// E07-09: the install wizard screen.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import InstallView from '../src/views/InstallView.vue'
import { store } from '../src/store'
import type { InstallInfo } from '../src/siteApi'
import { mockFetch, testRouter } from './helpers'

const FRESH: InstallInfo = {
  status: 'fresh',
  site: { url: 'https://example.org', title: 'My Site', timezone: 'UTC', locale: 'en' },
  themes: [
    { id: 'default', name: 'Default', description: 'Calm.', active: true },
    { id: 'ledger', name: 'Ledger', description: 'Bold.', active: false },
  ],
  ai_providers: ['anthropic', 'openai', 'openai-compatible'],
}

beforeEach(() => {
  store.user = null
  store.checked = true
  document.documentElement.lang = 'en'
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

async function mountView() {
  const router = testRouter()
  await router.push('/install')
  const w = mount(InstallView, { attachTo: document.body, global: { plugins: [router] } })
  await flushPromises()
  return w
}

const a11y = async (el: Element) => {
  const res = await axe.run(el, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
  return res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)
}

describe('install wizard', () => {
  it('walks Site → Admin → Theme → AI → Key backup → Done', async () => {
    const { calls } = mockFetch({
      'GET /install': { body: FRESH },
      'POST /install/key': { body: { key: 'wrk1-abc', fingerprint: 'aaaa-bbbb-cccc-dddd', file: 'data/secrets/master.key' } },
      'POST /install': { body: { user: { id: 'u1', email: 'owner@example.com', display_name: 'Owner', role: 'admin' }, csrf_token: 'c1', theme_release: 'r1', warning: null } },
      'GET /types': { body: [] },
    })
    const w = await mountView()
    expect(w.get('h1').text()).toBe('Set up your site')
    expect(w.get('[aria-current="step"]').text()).toBe('Site')
    expect(w.text()).toContain('https://example.org')
    expect(await a11y(w.element.parentElement!)).toEqual([])

    // Required fields are checked before moving on.
    await w.get('form').trigger('submit')
    expect(w.text()).toContain('Enter the setup code.')
    await w.get('#wiz-code').setValue('ABCD-EFGH-JKMN')
    await w.get('#wiz-title').setValue('Harbour Arts')
    await w.get('form').trigger('submit')
    await flushPromises()
    expect(w.get('#wizard-step-heading').text()).toContain('Admin')

    await w.get('#wiz-email').setValue('owner@example.com')
    await w.get('#wiz-name').setValue('Owner')
    await w.get('#wiz-password').setValue('a long enough passphrase')
    await w.get('#wiz-confirm').setValue('a different one entirely')
    await w.get('form').trigger('submit')
    expect(w.text()).toContain('The passwords don’t match.')
    await w.get('#wiz-confirm').setValue('a long enough passphrase')
    await w.get('form').trigger('submit')
    await flushPromises()

    expect((w.get('#wiz-theme-default').element as HTMLInputElement).checked).toBe(true)
    await w.get('#wiz-theme-ledger').setValue(true)
    await w.get('form').trigger('submit')
    await flushPromises()

    await w.get('#wiz-ai-anthropic').setValue(true)
    expect(w.text()).toContain('CMS_LLM_PROVIDER=anthropic')
    await w.get('form').trigger('submit')
    await flushPromises()

    // The key step: Finish stays disabled until the key is shown and saved.
    const finish = () => w.get('button[type="submit"]')
    expect(finish().attributes('disabled')).toBeDefined()
    await w.findAll('button').find((b) => b.text() === 'Show the master key')!.trigger('click')
    await flushPromises()
    expect((w.get('#wiz-key').element as HTMLTextAreaElement).value).toBe('wrk1-abc')
    expect(calls.find((c) => c.url.endsWith('/install/key'))!.body).toEqual({ code: 'ABCD-EFGH-JKMN' })
    expect(finish().attributes('disabled')).toBeDefined()
    await w.get('#wiz-saved').setValue(true)
    expect(finish().attributes('disabled')).toBeUndefined()
    expect(await a11y(w.element.parentElement!)).toEqual([])
    await w.get('form').trigger('submit')
    await flushPromises()

    const sent = calls.find((c) => c.method === 'POST' && c.url.endsWith('/install'))!.body as Record<string, unknown>
    expect(sent).toEqual({
      code: 'ABCD-EFGH-JKMN',
      site: { title: 'Harbour Arts', tagline: '', timezone: 'UTC', locale: 'en' },
      admin: { email: 'owner@example.com', name: 'Owner', password: 'a long enough passphrase' },
      theme: 'ledger',
      ai: { provider: 'anthropic' },
      key_backup: { acknowledged: true, fingerprint: 'aaaa-bbbb-cccc-dddd' },
    })
    expect(w.get('[role="status"]').text()).toContain('Your site is ready')
    expect(store.user?.email).toBe('owner@example.com')
    // The key and password don't linger on screen.
    expect(w.text()).not.toContain('wrk1-abc')
  })

  it('sends the visitor back to the step a server error belongs to', async () => {
    mockFetch({
      'GET /install': { body: FRESH },
      'POST /install/key': { status: 422, body: { error: { code: 'invalid', message: 'Check the code.', fields: { code: 'That setup code isn’t right.' } } } },
    })
    const w = await mountView()
    await w.get('#wiz-code').setValue('WRONG')
    await w.get('form').trigger('submit')
    for (const id of ['#wiz-email', '#wiz-password', '#wiz-confirm']) await w.get(id).setValue(id === '#wiz-email' ? 'a@b.co' : 'passphrase-123')
    await w.get('form').trigger('submit')
    await flushPromises()
    await w.get('form').trigger('submit') // theme
    await flushPromises()
    await w.get('form').trigger('submit') // AI
    await flushPromises()
    await w.findAll('button').find((b) => b.text() === 'Show the master key')!.trigger('click')
    await flushPromises()
    expect(w.get('#wizard-step-heading').text()).toContain('Site')
    expect(w.get('[role="alert"]').text()).toContain('That setup code isn’t right.')
    expect(w.get('#wiz-code').attributes('aria-invalid')).toBe('true')
  })

  it('explains why it refuses on populated data', async () => {
    mockFetch({ 'GET /install': { body: { status: 'populated', message: 'This site already has data (1 account(s), 0 address(es), 0 media file(s)), so the install wizard won’t run.' } } })
    const w = await mountView()
    expect(w.get('h1').text()).toBe('The install wizard can’t run here')
    expect(w.get('[role="alert"]').text()).toContain('already has data')
    expect(w.find('form').exists()).toBe(false)
    expect(w.get('a').attributes('href')).toBe('/admin/login')
  })
})
