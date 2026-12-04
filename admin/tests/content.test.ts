// M1 content screens: taxonomies, menus, redirects, and history/preview/autosave in the editor.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import TaxonomyView from '../src/views/TaxonomyView.vue'
import MenusView from '../src/views/MenusView.vue'
import RedirectsView from '../src/views/RedirectsView.vue'
import EditView from '../src/views/EditView.vue'
import { DEFAULT_TYPES, store } from '../src/store'
import { setCsrfToken } from '../src/api'
import { flush, mockFetch, testRouter } from './helpers'

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'editor' }
  store.checked = true
  store.types = DEFAULT_TYPES
  setCsrfToken('csrf-1')
  document.documentElement.lang = 'en'
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
  vi.spyOn(window, 'confirm').mockReturnValue(true)
})
afterEach(() => {
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  document.body.innerHTML = ''
})

async function seriousViolations(el: Element) {
  const res = await axe.run(el, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
  return res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(' | ')}`)
}

const TERMS = [
  { id: 't1', taxonomy: 'core.category', slug: 'travel', name: 'Travel', description: '', parent_id: null, count: 2, path: '/category/travel' },
  { id: 't2', taxonomy: 'core.category', slug: 'italy', name: 'Italy', description: '', parent_id: 't1', count: 1, path: '/category/italy' },
  { id: 't3', taxonomy: 'core.category', slug: 'rome', name: 'Rome', description: '', parent_id: 't2', count: 0, path: '/category/rome' },
]

describe('TaxonomyView', () => {
  it('lists terms as a tree and adds a child term', async () => {
    const { calls } = mockFetch({
      'GET /terms/core.category': { body: TERMS },
      'POST /terms/core.category': (c) => ({ status: 201, body: { id: 't4', ...(c.body as object), slug: 'naples', parent_id: 't2' } }),
    })
    const router = testRouter()
    await router.push('/taxonomies/core.category')
    const w = mount(TaxonomyView, { props: { taxonomy: 'core.category' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(w.find('h1').text()).toBe('Categories')
    const rows = w.findAll('tbody tr')
    expect(rows.map((r) => r.find('td').text().replace(/\s+/g, ' '))).toEqual(['Travel', '— Italy (level 2)', '— Rome (level 3)'])
    expect(rows[0]!.text()).toContain('2')

    await w.find('#term-name').setValue('Naples')
    await w.find('#term-parent').setValue('t2')
    await w.find('form').trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.method === 'POST')!
    expect(post.body).toEqual({ name: 'Naples', slug: '', description: '', parent_id: 't2' })
    expect(post.headers['X-CSRF-Token']).toBe('csrf-1')
    w.unmount()
  })

  it('edits a term, hides its descendants as parents, and shows a cycle error', async () => {
    const { calls } = mockFetch({
      'GET /terms/core.category': { body: TERMS },
      'PATCH /terms/core.category/t1': { status: 422, body: { error: { code: 'validation_failed', message: 'Some fields are invalid.', fields: { parent_id: 'A term can’t be its own parent or ancestor.' } } } },
    })
    const router = testRouter()
    await router.push('/taxonomies/core.category')
    const w = mount(TaxonomyView, { props: { taxonomy: 'core.category' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    await w.findAll('button').find((b) => b.text().startsWith('Edit') && b.text().includes('Travel'))!.trigger('click')
    const options = w.findAll('#term-parent option').map((o) => o.text())
    expect(options).toEqual(['(none)'])
    await w.find('#term-name').setValue('Journeys')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.method === 'PATCH')!.body).toMatchObject({ name: 'Journeys', parent_id: null })
    expect(w.text()).toContain('can’t be its own parent')
    w.unmount()
  })

  it('tags are flat and terms can be deleted', async () => {
    const { calls } = mockFetch({
      'GET /terms/core.tag': { body: [{ id: 'g1', taxonomy: 'core.tag', slug: 'food', name: 'food', parent_id: null, count: 0 }] },
      'DELETE /terms/core.tag/g1': { status: 204 },
    })
    const router = testRouter()
    await router.push('/taxonomies/core.tag')
    const w = mount(TaxonomyView, { props: { taxonomy: 'core.tag' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(w.find('h1').text()).toBe('Tags')
    expect(w.find('#term-parent').exists()).toBe(false)
    await w.findAll('button').find((b) => b.text().startsWith('Delete'))!.trigger('click')
    await flushPromises()
    expect(calls.some((c) => c.method === 'DELETE' && c.url.endsWith('/terms/core.tag/g1'))).toBe(true)
    w.unmount()
  })
})

const MENU = {
  id: 'm1',
  name: 'Main',
  version: 3,
  created_at: '',
  updated_at: '',
  items: [{ kind: 'object', type: 'core.page', target: 'p1', label: '', children: [{ kind: 'url', label: 'Docs', url: 'https://x.org', children: [] }] }],
}

function menuMocks(patch?: (c: { body: unknown }) => { status?: number; body?: unknown }) {
  return mockFetch({
    'GET /menus': { body: { items: [MENU] } },
    'GET /menu-locations': { body: { items: [{ location: 'primary', label: 'Main navigation', menu_id: null }] } },
    'GET /objects/core.page': { body: { items: [{ id: 'p1', title: 'About', status: 'published', updated_at: '', url: '/about' }, { id: 'p2', title: 'Team', status: 'published', updated_at: '', url: '/team' }], next_cursor: null } },
    'GET /objects/core.article': { body: { items: [], next_cursor: null } },
    'GET /terms/core.category': { body: [] },
    'GET /terms/core.tag': { body: [] },
    'PATCH /menus/m1': patch ?? ((c) => ({ body: { ...MENU, ...(c.body as object), version: 4 } })),
    'PUT /menu-locations/primary': (c) => ({ body: { location: 'primary', ...(c.body as object) } }),
  })
}

describe('MenusView', () => {
  it('shows the nested items, adds and nests an item, and saves the tree with the version', async () => {
    const { calls } = menuMocks()
    const router = testRouter()
    await router.push('/menus')
    const w = mount(MenusView, { global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    await flush()
    const items = w.findAll('.menu-rows li')
    expect(items).toHaveLength(2)
    expect(items[0]!.text()).toContain('About')
    expect(items[1]!.attributes('style')).toContain('margin-left: 1.5rem')

    await w.find('#add-target').setValue('p2')
    await w.findAll('button').find((b) => b.text() === 'Add to menu')!.trigger('click')
    const rows = w.findAll('.menu-rows li')
    expect(rows).toHaveLength(3)
    // Indent the new item under the one above it, then move it up.
    await rows[2]!.findAll('button').find((b) => b.text().startsWith('Indent'))!.trigger('click')
    await w.findAll('button').find((b) => b.text() === 'Save menu')!.trigger('click')
    await flushPromises()
    const patch = calls.find((c) => c.method === 'PATCH')!
    expect(patch.body).toEqual({
      version: 3,
      name: 'Main',
      items: [
        {
          kind: 'object',
          type: 'core.page',
          target: 'p1',
          label: '',
          children: [
            { kind: 'url', label: 'Docs', url: 'https://x.org', children: [] },
            { kind: 'object', type: 'core.page', target: 'p2', label: '', children: [] },
          ],
        },
      ],
    })
    expect(w.text()).toContain('Menu saved.')
    w.unmount()
  })

  it('assigns a menu to a location and reports a conflict', async () => {
    const { calls } = menuMocks(() => ({ status: 409, body: { error: { code: 'version_conflict', message: 'stale' } } }))
    const router = testRouter()
    await router.push('/menus')
    const w = mount(MenusView, { global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    await w.find('#loc-primary').setValue('m1')
    await flushPromises()
    expect(calls.find((c) => c.method === 'PUT')!.body).toEqual({ menu_id: 'm1' })
    await w.findAll('button').find((b) => b.text() === 'Save menu')!.trigger('click')
    await flushPromises()
    expect(w.text()).toContain('someone else changed this menu')
    w.unmount()
  })
})

describe('RedirectsView', () => {
  it('lists rules, adds one and shows a loop error on the source field', async () => {
    let posted = 0
    const { calls } = mockFetch({
      'GET /redirects': { body: { items: [{ id: 'r1', source: '/blog', match: 'prefix', target: '/news', status_code: 302, note: '', created_at: '', updated_at: '' }] } },
      'POST /redirects': (c) => {
        posted++
        if (posted === 1) return { status: 201, body: { id: 'r2', ...(c.body as object), created_at: '', updated_at: '' } }
        return { status: 422, body: { error: { code: 'redirect_loop', message: 'This rule would make a redirect loop: /a leads back to itself.' } } }
      },
    })
    const router = testRouter()
    await router.push('/redirects')
    const w = mount(RedirectsView, { global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(w.find('tbody').text()).toContain('/blog')
    expect(w.find('tbody').text()).toContain('and below')
    expect(w.find('tbody').text()).toContain('Temporary (302)')

    await w.find('#rd-source').setValue('/old')
    await w.find('#rd-target').setValue('/new')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.method === 'POST')!.body).toEqual({ source: '/old', match: 'exact', target: '/new', status_code: 301, note: '' })

    await w.find('#rd-source').setValue('/a')
    await w.find('#rd-target').setValue('/a')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(w.find('#rd-source-err').text()).toContain('redirect loop')
    expect(w.find('#rd-source').attributes('aria-invalid')).toBe('true')
    w.unmount()
  })
})

const post = {
  id: 'a1',
  type: 'core.article',
  version: 5,
  status: 'draft',
  url: null,
  updated_at: '2026-10-01T00:00:00Z',
  title: 'Now',
  slug: 'now',
  body: { type: 'doc', content: [{ type: 'paragraph', content: [{ type: 'text', text: 'Hello' }] }] },
  sticky: false,
  noindex: false,
  og_image: null,
}

function editMocks(extra: Record<string, unknown> = {}) {
  return mockFetch({
    'GET /objects/core.article/a1': { body: post },
    'GET /terms/core.category': { body: [] },
    'GET /terms/core.tag': { body: [] },
    'GET /objects/core.article/a1/revisions': {
      body: {
        items: [
          { rev: 2, author_id: 'u1', author_name: 'A', created_at: '2026-10-01T00:00:00Z', status: 'draft', version: 5, title: 'Now', restored_from: null },
          { rev: 1, author_id: 'u1', author_name: 'A', created_at: '2026-09-01T00:00:00Z', status: 'draft', version: 1, title: 'Then', restored_from: null },
        ],
      },
    },
    'GET /objects/core.article/a1/autosave': { status: 204 },
    ...(extra as Record<string, { status?: number; body?: unknown }>),
  })
}

describe('EditView history, preview and autosave', () => {
  it('restores a revision with the current version', async () => {
    const { calls } = editMocks({
      'POST /objects/core.article/a1/revisions/1/restore': { body: { ...post, version: 6, title: 'Then' } },
    })
    const router = testRouter()
    await router.push('/content/core.article/a1')
    const w = mount(EditView, { props: { type: 'core.article', id: 'a1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    await flush()
    const panel = w.find('section[aria-labelledby="revisions-title"]')
    expect(panel.text()).toContain('Revision 2')
    expect(panel.text()).toContain('(current)')
    await panel.findAll('button').find((b) => b.text().startsWith('Restore'))!.trigger('click')
    await flushPromises()
    const restore = calls.find((c) => c.url.endsWith('/revisions/1/restore'))!
    expect(restore.body).toEqual({ version: 5 })
    expect((w.find('#f-title').element as HTMLInputElement).value).toBe('Then')
    expect(w.text()).toContain('Restored.')
    w.unmount()
  })

  it('opens a signed preview link', async () => {
    const opened: { location: { href: string }; opener: unknown; close: () => void } = { location: { href: '' }, opener: {}, close: () => undefined }
    vi.spyOn(window, 'open').mockReturnValue(opened as unknown as Window)
    const { calls } = editMocks({
      'POST /objects/core.article/a1/preview': { body: { url: 'http://site/_preview/core.article/a1?exp=1&sig=x', path: '/_preview/core.article/a1?exp=1&sig=x', expires_at: '' } },
    })
    const router = testRouter()
    await router.push('/content/core.article/a1')
    const w = mount(EditView, { props: { type: 'core.article', id: 'a1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    await w.find('.page-head').findAll('button').find((b) => b.text().startsWith('Preview'))!.trigger('click')
    await flushPromises()
    expect(calls.some((c) => c.method === 'POST' && c.url.endsWith('/a1/preview'))).toBe(true)
    expect(opened.location.href).toContain('/_preview/core.article/a1')
    expect(opened.opener).toBeNull()
    w.unmount()
  })

  it('offers a newer autosave and applies it without saving', async () => {
    const { calls } = editMocks({
      'GET /objects/core.article/a1/autosave': { body: { data: { title: 'Unsaved title' }, base_version: 5, updated_at: '2026-10-02T00:00:00Z' } },
    })
    const router = testRouter()
    await router.push('/content/core.article/a1')
    const w = mount(EditView, { props: { type: 'core.article', id: 'a1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    await flush()
    expect(w.text()).toContain('You have autosaved changes')
    await w.findAll('button').find((b) => b.text() === 'Restore autosave')!.trigger('click')
    expect((w.find('#f-title').element as HTMLInputElement).value).toBe('Unsaved title')
    expect(calls.some((c) => c.method === 'PATCH')).toBe(false)
    w.unmount()
  })

  it('shows sticky, noindex and the share image for posts', async () => {
    editMocks()
    const router = testRouter()
    await router.push('/content/core.article/a1')
    const w = mount(EditView, { props: { type: 'core.article', id: 'a1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(w.find('#f-sticky').attributes('type')).toBe('checkbox')
    expect(w.find('#f-noindex').attributes('type')).toBe('checkbox')
    expect(w.text()).toContain('Share image')
    w.unmount()
  })
})

describe('accessibility of the content screens (axe, serious and critical)', () => {
  it('taxonomies', async () => {
    mockFetch({ 'GET /terms/core.category': { body: TERMS } })
    const router = testRouter()
    await router.push('/taxonomies/core.category')
    const w = mount(TaxonomyView, { props: { taxonomy: 'core.category' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(await seriousViolations(w.element.parentElement!)).toEqual([])
    w.unmount()
  })

  it('menus', async () => {
    menuMocks()
    const router = testRouter()
    await router.push('/menus')
    const w = mount(MenusView, { global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(await seriousViolations(w.element.parentElement!)).toEqual([])
    w.unmount()
  })

  it('redirects', async () => {
    mockFetch({ 'GET /redirects': { body: { items: [{ id: 'r1', source: '/a', match: 'exact', target: '/b', status_code: 301, note: 'n', created_at: '', updated_at: '' }] } } })
    const router = testRouter()
    await router.push('/redirects')
    const w = mount(RedirectsView, { global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(await seriousViolations(w.element.parentElement!)).toEqual([])
    w.unmount()
  })

  it('edit post with history', async () => {
    editMocks()
    const router = testRouter()
    await router.push('/content/core.article/a1')
    const w = mount(EditView, { props: { type: 'core.article', id: 'a1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    await flush()
    expect(await seriousViolations(w.element.parentElement!)).toEqual([])
    w.unmount()
  })
})
