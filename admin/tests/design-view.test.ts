// The visual editor view (E16a-05 to E16a-07): the layers tree selects by
// keyboard, settings and styles autosave as draft files, undo restores and
// saves the prior state, and axe finds no serious issues.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import axe from 'axe-core'
import DesignView from '../src/views/DesignView.vue'
import { setCsrfToken } from '../src/api'
import { store } from '../src/store'
import type { EditorView } from '../src/design/model'
import { mockFetch, testRouter, type Call } from './helpers'

const HOME = {
  sections: [
    { id: 'header', type: 'site-header' },
    { id: 'posts', type: 'post-list', settings: { heading: 'Latest posts', count: 10 } },
    { id: 'footer', type: 'site-footer', blocks: [{ id: 'a', type: 'footer-link', settings: { label: 'About' } }] },
  ],
}
const PAGE = { sections: [{ id: 'header', type: 'site-header' }, { id: 'body', type: 'richtext-body' }, { id: 'footer', type: 'site-footer' }] }
const TOKENS = { color: { light: { bg: '#ffffff', text: '#1f2328', accent: '#0b5cad' } }, space: { '4': '1.5rem', '5': '2.5rem' }, breakpoint: { md: '768px', lg: '1280px' } }

function view(): EditorView {
  return {
    theme: { id: 'default', name: 'Default', version: '1.0.0' },
    templates: { home: HOME, page: PAGE },
    cms_ids: ['part/header', 'home/posts', 'part/footer', 'part/footer/a', 'page/body'],
    types: {
      sections: [
        { type: 'site-header', name: 'Site header', region: 'header', pages: false, settings: [{ key: 'show_tagline', type: 'bool', label: 'Show the tagline', default: true }], blocks: { allowed: [], max: null } },
        { type: 'post-list', name: 'Post list', region: 'main', pages: false, settings: [{ key: 'heading', type: 'text', label: 'Heading', default: 'Posts', max: 80 }, { key: 'count', type: 'range', label: 'Posts per page', default: 10, min: 1, max: 50 }], blocks: { allowed: [], max: null } },
        { type: 'richtext-body', name: 'Body', region: 'main', pages: true, settings: [], blocks: { allowed: [], max: null } },
        { type: 'hero', name: 'Hero', region: 'main', pages: true, settings: [{ key: 'heading', type: 'text', label: 'Heading', default: 'Welcome', max: 120 }], blocks: { allowed: [], max: null } },
        { type: 'site-footer', name: 'Site footer', region: 'footer', pages: false, settings: [{ key: 'background', type: 'color-token', label: 'Background', default: 'bg' }], blocks: { allowed: ['footer-link'], max: 8 } },
      ],
      blocks: [{ type: 'footer-link', name: 'Footer link', settings: [{ key: 'label', type: 'text', label: 'Link text', default: 'Link', max: 80 }] }],
    },
    tokens: TOKENS,
    token_names: ['color-bg', 'color-text', 'color-accent', 'space-4', 'space-5', 'breakpoint-md', 'breakpoint-lg'],
    overrides: { format: 1, overrides: {} },
    orphans: [],
    breakpoints: [
      { name: 'md', width: '768px' },
      { name: 'lg', width: '1280px' },
    ],
    properties: ['padding-block', 'color', 'text-align', 'display'],
    stylesheet: '/_theme/theme.abc.css',
    live_files: {
      'templates/home.json': JSON.stringify(HOME),
      'templates/page.json': JSON.stringify(PAGE),
      'tokens.json': JSON.stringify(TOKENS),
    },
  }
}

let saves: Call[] = []
let revision = 0

function server() {
  saves = []
  revision = 0
  return mockFetch({
    'GET /editor': { body: { view: view(), draft: null, draft_problem: null, release: 'boot' } },
    'PUT /editor/draft': (call) => {
      saves.push(call)
      const files = (call.body as { files: Record<string, string> }).files
      const empty = Object.keys(files).length === 0
      revision = empty ? 0 : revision + 1
      return {
        body: {
          draft: empty ? null : { theme: 'default', base_release: 'boot', files, revision, updated_at: '2026-10-26T10:42:00Z', stale: false },
          view: { ...view(), stylesheet: '/_cms/editor/asset/theme.def.css' },
        },
      }
    },
  })
}

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true })
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'admin' }
  store.checked = true
  setCsrfToken('csrf-1')
  document.documentElement.lang = 'en'
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
  // jsdom has no CSS.escape.
  globalThis.CSS ??= { escape: (s: string) => s.replace(/["\\]/g, '\\$&') } as unknown as typeof CSS
})
afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

async function mountView() {
  const router = testRouter()
  await router.push('/design')
  const w = mount(DesignView, { global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  return w
}

async function settle() {
  await vi.advanceTimersByTimeAsync(500)
  await flushPromises()
}

describe('the design view', () => {
  it('selects from the layers tree by keyboard and focuses the inspector', async () => {
    server()
    const w = await mountView()
    const tree = w.get('[role="tree"]')
    const items = tree.findAll('[role="treeitem"]')
    expect(items.map((i) => i.text())).toEqual(['Site headerpart', 'Post list: Latest posts', '▸Site footerpart'])
    // Roving tabindex: one tab stop.
    expect(items.filter((i) => i.attributes('tabindex') === '0')).toHaveLength(1)
    await items[0].trigger('keydown', { key: 'ArrowDown' })
    expect(document.activeElement?.getAttribute('data-layer')).toBe('home/posts')
    await items[1].trigger('keydown', { key: 'Enter' })
    await flushPromises()
    expect(w.get('#inspector-h').text()).toBe('Post list')
    expect(document.activeElement?.id).toBe('inspector-h')
    // Opening the footer shows its block.
    await items[2].trigger('keydown', { key: 'ArrowRight' })
    expect(w.findAll('[role="treeitem"]').map((i) => i.attributes('data-layer'))).toContain('part/footer/a')
    w.unmount()
  })

  it('autosaves settings and styles as draft files, and undo saves the prior state', async () => {
    server()
    const w = await mountView()
    await w.get('[data-layer="home/posts"]').trigger('click')
    await flushPromises()
    const heading = w.get('#setting-heading')
    await heading.setValue('Fresh posts')
    await heading.trigger('change')
    await settle()
    expect(saves).toHaveLength(1)
    const first = saves[0].body as { files: Record<string, string>; revision: number }
    expect(first.revision).toBe(0)
    expect(Object.keys(first.files)).toEqual(['templates/home.json'])
    expect(JSON.parse(first.files['templates/home.json']).sections[1].settings.heading).toBe('Fresh posts')
    expect(w.text()).toContain('Draft saved')

    // A style at the tablet breakpoint.
    await w.get('input[value="md"]').setValue(true)
    await w.get('#tab-style').trigger('click')
    const align = w.get('#style-text-align')
    await align.setValue('center')
    await settle()
    const second = saves[1].body as { files: Record<string, string>; revision: number }
    expect(second.revision).toBe(1)
    expect(JSON.parse(second.files['overrides.json'])).toEqual({ format: 1, overrides: { 'home/posts': { md: { 'text-align': 'center' } } } })

    // Undo twice: back to the live theme, so the draft is emptied.
    const undo = w.findAll('button').find((b) => b.text() === 'Undo')!
    await undo.trigger('click')
    await settle()
    expect(Object.keys((saves[2].body as { files: object }).files)).toEqual(['templates/home.json'])
    await undo.trigger('click')
    await settle()
    expect((saves[3].body as { files: object }).files).toEqual({})
    expect(undo.attributes('disabled')).toBeDefined()
    const redo = w.findAll('button').find((b) => b.text() === 'Redo')!
    await redo.trigger('click')
    await settle()
    expect(Object.keys((saves[4].body as { files: object }).files)).toEqual(['templates/home.json'])
    w.unmount()
  })

  it('a part setting changes every template that has it', async () => {
    server()
    const w = await mountView()
    await w.get('[data-layer="part/header"]').trigger('click')
    await flushPromises()
    expect(w.text()).toContain('used on 2 template(s)')
    await w.get('#setting-show_tagline').setValue(false)
    await settle()
    const files = (saves[0].body as { files: Record<string, string> }).files
    expect(Object.keys(files).sort()).toEqual(['templates/home.json', 'templates/page.json'])
    w.unmount()
  })

  it('asks the AI about the selection with its scope', async () => {
    const { calls } = server()
    const w = await mountView()
    // server() has no change-request mock; add one.
    const fetchMock = globalThis.fetch as unknown as { getMockImplementation(): (i: RequestInfo, init?: RequestInit) => Promise<Response> }
    const inner = fetchMock.getMockImplementation()
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        if (String(input).endsWith('/change-requests') && init?.method === 'POST') {
          calls.push({ method: 'POST', url: String(input), headers: {}, body: JSON.parse(String(init.body)) })
          return new Response(JSON.stringify({ id: 'cr_1', title: 'Post list: Show three posts' }), { status: 201 })
        }
        return inner(input as RequestInfo, init)
      }),
    )
    await w.get('[data-layer="home/posts"]').trigger('click')
    await flushPromises()
    await w.findAll('button').find((b) => b.text() === 'Ask AI about this')!.trigger('click')
    await w.get('#design-ask-text').setValue('Show three posts')
    await w.get('#design-ask').trigger('submit')
    await flushPromises()
    const ask = calls.find((c) => c.method === 'POST' && c.url.endsWith('/change-requests'))!
    expect(ask.body).toEqual({ message: 'Show three posts', scope: { template: 'home', cms_id: 'home/posts' } })
    expect(w.text()).toContain('Post list: Show three posts')
    w.unmount()
  })

  it('has no serious axe violations', async () => {
    server()
    const w = await mountView()
    await w.get('[data-layer="home/posts"]').trigger('click')
    await flushPromises()
    const res = await axe.run(w.element.parentElement!, { iframes: false, rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
    const serious = res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(' | ')}`)
    expect(serious).toEqual([])
    w.unmount()
  })
})
