// E16c-08: the licensing gate's screen explains what the server enforces.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import PluginsView from '../src/views/PluginsView.vue'
import { store } from '../src/store'
import type { PluginConversion } from '../src/api'
import { mockFetch, testRouter } from './helpers'

function plugin(over: Partial<PluginConversion['licence']> = {}): PluginConversion {
  return {
    id: 'p1',
    filename: 'pro-widgets.zip',
    name: 'Pro Widgets',
    version: '3.1.0',
    header: { name: 'Pro Widgets', author: null, update_uri: 'https://updates.example', requires_plugins: [] },
    licence: {
      class: 'proprietary',
      spdx: 'LicenseRef-Proprietary',
      conflict: true,
      output: null,
      evidence: [
        { source: 'header License', text: 'GPLv2', spdx: 'GPL-2.0-or-later', class: 'gpl' },
        { source: 'license.txt', text: 'END USER LICENSE AGREEMENT', spdx: 'LicenseRef-Proprietary', class: 'proprietary' },
      ],
      ...over,
    },
    inventory: {
      php_files: 2,
      php_lines: 40,
      hooks: [
        { name: 'init', kind: 'action', priority: '10', at: 'p.php:3', class: { class: 'mapped', native: 'module start lifecycle', fidelity: 'good' } },
        { name: 'posts_where', kind: 'filter', priority: '10', at: 'p.php:4', class: { class: 'gap', reason: 'mutates raw SQL' } },
      ],
      shortcodes: [],
      blocks: [],
      tables: [],
      rest_routes: [],
      cron: [],
      mail: [],
      remote: [{ name: 'licensing.example', at: 'p.php:9' }],
      admin_pages: [],
      licence_code: [{ name: 'plugins_api', at: 'u.php:5' }],
      unmappable: [],
    },
    tier: { tier: 'T2', reasons: ['remote services (1)'], importer: null },
    decision: null,
    attested_at: null,
    origin: null,
    created_at: '2026-10-27T00:00:00Z',
    change_request: null,
    change_request_status: null,
    goldens: {},
  }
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

describe('plugins', () => {
  it('a proprietary plugin can only go spec-only, after the attestation', async () => {
    const { calls } = mockFetch({
      'GET /plugin-conversions': { body: { items: [plugin()], attestation: 'I obtained this copy legitimately.', spec_only_licences: ['Apache-2.0', 'MIT'] } },
      'POST /plugin-conversions/p1/decision': (c) =>
        (c.body as { attest: boolean }).attest
          ? { body: { ...plugin(), decision: 'spec-only', origin: { licence: 'Apache-2.0' } } }
          : { status: 422, body: { error: { code: 'validation', message: 'Confirm first.', fields: { attest: 'Confirm you may modify this plugin before converting it.' } } } },
    })
    const w = mount(PluginsView, { global: { plugins: [testRouter()] }, attachTo: document.body })
    await flushPromises()
    await w.get('button.btn--quiet').trigger('click')
    expect(w.text()).toContain('licence evidence conflicts')
    expect(w.text()).toContain('plugins_api')
    expect(w.find('details').text()).toContain('posts_where')
    const source = w.get('input[value="source-informed"]')
    expect(source.attributes('disabled')).toBeDefined()
    expect(w.get('#pl-source-hint').text()).toContain('Not open to this plugin')
    // Spec-only without the attestation: the server's message on the field.
    await w.get('form[aria-labelledby="pl-gate"]').trigger('submit')
    await flushPromises()
    expect(w.get('#pl-attest-err').text()).toContain('Confirm')
    await w.get('input[type="checkbox"]').setValue(true)
    await w.get('form[aria-labelledby="pl-gate"]').trigger('submit')
    await flushPromises()
    const sent = calls.filter((c) => c.method === 'POST').map((c) => c.body)
    expect(sent.at(-1)).toEqual({ mode: 'spec-only', attest: true, licence: 'Apache-2.0' })
    const res = await axe.run(w.element.parentElement!, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
    expect(res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
  })

  it('a GPL plugin may convert from its source', async () => {
    mockFetch({
      'GET /plugin-conversions': {
        body: { items: [plugin({ class: 'gpl', conflict: false, spdx: 'GPL-2.0-or-later', output: 'GPL-2.0-or-later', evidence: [] })], attestation: 'x', spec_only_licences: ['Apache-2.0'] },
      },
    })
    const w = mount(PluginsView, { global: { plugins: [testRouter()] }, attachTo: document.body })
    await flushPromises()
    await w.get('button.btn--quiet').trigger('click')
    expect(w.get('input[value="source-informed"]').attributes('disabled')).toBeUndefined()
    expect((w.get('input[value="source-informed"]').element as HTMLInputElement).checked).toBe(true)
  })
})

describe('uploading', () => {
  it('says why the server refused the zip', async () => {
    mockFetch({
      'GET /plugin-conversions': () => ({ body: { items: [], attestation: 'x', spec_only_licences: [] } }),
      'POST /plugin-conversions': () => ({
        status: 422,
        body: { error: { code: 'validation_failed', message: 'Some fields are invalid.', fields: { plugin: 'The file is larger than 20 MB.' } } },
      }),
    })
    const w = mount(PluginsView, { global: { plugins: [testRouter()] }, attachTo: document.body })
    await flushPromises()
    const input = w.get('#pl-file').element as HTMLInputElement
    Object.defineProperty(input, 'files', { value: [new File(['PK'], 'big.zip', { type: 'application/zip' })] })
    await w.get('#pl-file').trigger('change')
    await w.get('form').trigger('submit')
    await flushPromises()
    expect(w.get('#pl-file-err').text()).toBe('The file is larger than 20 MB.')
    expect(w.get('#pl-file').attributes('aria-describedby')).toBe('pl-file-err')
    expect(w.text()).not.toContain('Some fields are invalid.')
  })
})

describe('starting a conversion', () => {
  it('attaches goldens and opens the change request', async () => {
    const decided = { ...plugin({ class: 'gpl', conflict: false, spdx: 'GPL-2.0-or-later', output: 'GPL-2.0-or-later', evidence: [] }), decision: 'source-informed' as const }
    let started = false
    const { calls } = mockFetch({
      'GET /plugin-conversions': () => ({ body: { items: [{ ...decided, change_request: started ? 'cr-9' : null }], attestation: 'x', spec_only_licences: ['Apache-2.0'] } }),
      'POST /plugin-conversions/p1/convert': () => {
        started = true
        return { status: 202, body: { change_request: 'cr-9' } }
      },
    })
    const w = mount(PluginsView, { global: { plugins: [testRouter()] }, attachTo: document.body })
    await flushPromises()
    await w.get('button.btn--quiet').trigger('click')
    expect(w.get('#pl-goldens-hint').text()).toContain('0 attached')
    await w.findAll('button').find((b) => b.text() === 'Start the conversion')!.trigger('click')
    await flushPromises()
    expect(calls.some((c) => c.method === 'POST' && c.url.endsWith('/convert'))).toBe(true)
    expect(w.get('[aria-labelledby="pl-convert"] a').attributes('href')).toContain('/changes/cr-9')
  })

  it('starts again once the last change request was discarded', async () => {
    const decided = { ...plugin({ class: 'gpl', conflict: false, spdx: 'GPL-2.0-or-later', output: 'GPL-2.0-or-later', evidence: [] }), decision: 'source-informed' as const }
    let started = false
    const { calls } = mockFetch({
      'GET /plugin-conversions': () => ({
        body: {
          items: [{ ...decided, change_request: started ? 'cr-10' : 'cr-9', change_request_status: started ? 'intake' : 'discarded' }],
          attestation: 'x',
          spec_only_licences: ['Apache-2.0'],
        },
      }),
      'POST /plugin-conversions/p1/convert': () => {
        started = true
        return { status: 202, body: { change_request: 'cr-10' } }
      },
    })
    const w = mount(PluginsView, { global: { plugins: [testRouter()] }, attachTo: document.body })
    await flushPromises()
    await w.get('button.btn--quiet').trigger('click')
    const section = () => w.get('[aria-labelledby="pl-convert"]')
    expect(section().text()).toContain('cr-9, was discarded')
    await w.findAll('button').find((b) => b.text() === 'Start the conversion again')!.trigger('click')
    await flushPromises()
    expect(calls.some((c) => c.method === 'POST' && c.url.endsWith('/convert'))).toBe(true)
    expect(section().get('a').attributes('href')).toContain('/changes/cr-10')
    expect(w.findAll('button').some((b) => b.text().startsWith('Start the conversion'))).toBe(false)
  })
})
