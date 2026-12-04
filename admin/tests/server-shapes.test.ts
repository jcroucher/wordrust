// Behaviour that depends on the real server's response shapes (crates/cms-core API).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'
import { RouterView } from 'vue-router'
import { mount, flushPromises } from '@vue/test-utils'
import ListView from '../src/views/ListView.vue'
import EditView from '../src/views/EditView.vue'
import DashboardView from '../src/views/DashboardView.vue'
import { DEFAULT_TYPES, contentTypes, store } from '../src/store'
import { api, ApiError, mediaUrl, setCsrfToken, type TypeInfo } from '../src/api'
import { flush, mockFetch, testRouter } from './helpers'

const CATEGORY: TypeInfo = {
  id: 'core.category',
  label: { one: 'Category', many: 'Categories' },
  kind: 'taxonomy',
  hierarchical: true,
  route: null,
  admin: null,
  fields: [{ name: 'description', type: 'text', max: 2000 }],
}

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'admin' }
  store.checked = true
  store.types = [...DEFAULT_TYPES, CATEGORY]
  setCsrfToken('csrf-1')
})
afterEach(() => {
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  document.body.innerHTML = ''
})

const pageRecord = {
  id: 'p1',
  type: 'core.page',
  version: 4,
  status: 'draft',
  locale: 'en',
  url: 'http://127.0.0.1:8080/about',
  path: '/about',
  updated_at: '2026-10-01T00:00:00Z',
  published_at: null,
  title: 'About us',
  slug: 'about',
  body: { type: 'doc', content: [{ type: 'paragraph', content: [{ type: 'text', text: 'Hello' }] }] },
  parent: null,
  menu_order: 0,
  template: null,
  featured_image: 'm1',
  seo_title: null,
  seo_description: null,
}

const media = {
  id: 'm1',
  sha256: 'abc',
  filename: 'red.png',
  mime: 'image/png',
  bytes: 98,
  width: 40,
  height: 30,
  alt: 'A red square',
  caption: '',
  title: '',
  created_at: '2026-10-01T00:00:00Z',
  path: '/media/abc/red.png',
  url: 'http://127.0.0.1:8080/media/abc/red.png',
}

function editPageRoutes() {
  return {
    'GET /objects/core.page/p1': { body: pageRecord },
    'GET /objects/core.page': { body: { items: [{ id: 'p9', title: 'Parent page', status: 'published', updated_at: '', url: null }], next_cursor: null, total: 1 } },
    'GET /media/m1': { body: media },
    'GET /theme/templates': { body: ['default', 'full-width'] },
  }
}

function editPage(patch?: (c: { body: unknown }) => { status?: number; body?: unknown }) {
  return mockFetch({ ...editPageRoutes(), ...(patch ? { 'PATCH /objects/core.page/p1': patch } : {}) })
}

/** Route guards only register inside a RouterView, so the guard tests mount the app's outlet. */
async function mountRouted(path: string) {
  const router = testRouter()
  await router.push(path)
  await router.isReady()
  const Outlet = defineComponent({ render: () => h(RouterView) })
  const w = mount(Outlet, { global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  await flush()
  return { w, router }
}

async function mountEdit(type = 'core.page', id: string | null = 'p1') {
  const router = testRouter()
  await router.push(id ? `/content/${type}/${id}` : `/content/${type}/new`)
  const w = mount(EditView, { props: { type, id }, global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  await flush()
  return { w, router }
}

describe('server shapes: api client', () => {
  it('treats slug_taken and path_taken as slug errors, not version conflicts', async () => {
    mockFetch({
      'PATCH /objects/core.page/p1': { status: 409, body: { error: { code: 'slug_taken', message: 'The slug is already used.' } } },
      'POST /objects/core.page': { status: 409, body: { error: { code: 'path_taken', message: 'That URL is taken.' } } },
    })
    const a = (await api.updateObject('core.page', 'p1', 1, {}).catch((e) => e)) as ApiError
    expect(a.isSlugConflict).toBe(true)
    expect(a.isConflict).toBe(false)
    const b = (await api.createObject('core.page', {}).catch((e) => e)) as ApiError
    expect(b.isSlugConflict).toBe(true)
  })

  it('calls the media, term and template endpoints', async () => {
    const { calls } = mockFetch({
      'GET /media/m1': { body: media },
      'POST /terms/core.category': (c) => ({ status: 201, body: { id: 't1', taxonomy: 'core.category', slug: 'news', name: (c.body as { name: string }).name, description: '', parent_id: null, parent: null } }),
      'GET /theme/templates': { body: ['default', 'full-width'] },
    })
    expect((await api.getMedia('m1')).id).toBe('m1')
    expect((await api.createTerm('core.category', { name: 'News' })).name).toBe('News')
    expect(calls.at(-1)!.headers['X-CSRF-Token']).toBe('csrf-1')
    expect(await api.templates('core.page')).toEqual(['default', 'full-width'])
    expect(calls.at(-1)!.url).toBe('/api/v1/theme/templates?type=core.page')
  })

  it('prefers the same-origin media path over the absolute url', () => {
    expect(mediaUrl(media)).toBe('/media/abc/red.png')
  })

  it('keeps taxonomies out of the content types', () => {
    // commerce.category is a taxonomy too; products and variants are content.
    expect(contentTypes.value.map((t) => t.id)).toEqual(['commerce.product', 'commerce.variant', 'core.article', 'core.page'])
  })
})

describe('server shapes: dashboard and list', () => {
  it('counts with the list total', async () => {
    const { calls } = mockFetch({
      'GET /objects/core.article': (c) => ({ body: { items: [], next_cursor: 'x', total: c.url.includes('published') ? 212 : 3 } }),
      'GET /objects/core.page': (c) => ({ body: { items: [], next_cursor: null, total: c.url.includes('published') ? 51 : 0 } }),
    })
    const router = testRouter()
    await router.push('/')
    const w = mount(DashboardView, { global: { plugins: [router] } })
    await flushPromises()
    expect(w.text()).toContain('212')
    expect(w.text()).toContain('3 drafts')
    expect(w.text()).toContain('51')
    expect(calls.filter((c) => c.url.includes('/objects/')).every((c) => c.url.includes('limit=1'))).toBe(true)
    expect(calls.some((c) => c.url.includes('core.category'))).toBe(false)
  })

  it('renders the schema list columns, resolves parent titles and shows the total', async () => {
    mockFetch({
      'GET /objects/core.page': (c) =>
        c.url.includes('limit=100')
          ? { body: { items: [{ id: 'p9', title: 'Company', status: 'published', updated_at: '', url: null }], next_cursor: null, total: 1 } }
          : {
              body: {
                items: [{ id: 'p1', title: 'Team', status: 'draft', parent: 'p9', updated_at: '2026-10-01T00:00:00Z', url: null, path: '/company/team' }],
                next_cursor: null,
                total: 7,
              },
            },
    })
    const router = testRouter()
    await router.push('/content/core.page')
    const w = mount(ListView, { props: { type: 'core.page' }, global: { plugins: [router] } })
    await flushPromises()
    const heads = w.findAll('thead th').map((t) => t.text())
    expect(heads.slice(0, 4)).toEqual(['Title', 'Status', 'Parent', 'Updated'])
    expect(w.find('tbody tr').text()).toContain('Company')
    expect(w.text()).toContain('Showing 1 of 7')
  })
})

describe('server shapes: edit screen', () => {
  it('shows slug_taken on the slug field', async () => {
    editPage(() => ({ status: 409, body: { error: { code: 'slug_taken', message: 'The slug “about” is already used (/about).' } } }))
    const { w } = await mountEdit()
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(w.find('#f-slug').attributes('aria-invalid')).toBe('true')
    expect(w.find('#f-slug-err').text()).toContain('already used')
    expect(w.text()).not.toContain('someone else changed this item')
    w.unmount()
  })

  it('previews the featured image with GET /media/{id}', async () => {
    const { calls } = editPage()
    const { w } = await mountEdit()
    expect(calls.some((c) => c.url === '/api/v1/media/m1')).toBe(true)
    const img = w.find('aside img')
    expect(img.attributes('src')).toBe('/media/abc/red.png')
    expect(img.attributes('alt')).toBe('A red square')
    w.unmount()
  })

  it('offers the theme templates and sends null for the default', async () => {
    const { calls } = editPage((c) => ({ body: { ...pageRecord, ...(c.body as object), version: 5 } }))
    const { w } = await mountEdit()
    const select = w.find('select#f-template')
    expect(select.exists()).toBe(true)
    expect(select.findAll('option').map((o) => o.text())).toEqual(['Default', 'full-width'])
    await w.find('form').trigger('submit')
    await flushPromises()
    expect((calls.find((c) => c.method === 'PATCH')!.body as Record<string, unknown>).template).toBeNull()
    await select.setValue('full-width')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect((calls.filter((c) => c.method === 'PATCH').at(-1)!.body as Record<string, unknown>).template).toBe('full-width')
    w.unmount()
  })

  it('creates a category inline and ticks it', async () => {
    const { calls } = mockFetch({
      'GET /terms/core.category': { body: [] },
      'GET /terms/core.tag': { body: [] },
      'POST /terms/core.category': { status: 201, body: { id: 't1', taxonomy: 'core.category', slug: 'news', name: 'News', description: '', parent_id: null, parent: null } },
    })
    const { w } = await mountEdit('core.article', null)
    await w.find('#f-categories-new').setValue('News')
    const add = w.findAll('button').find((b) => b.text() === 'Add' && b.element.closest('fieldset')?.querySelector('#f-categories-new'))!
    await add.trigger('click')
    await flushPromises()
    expect(calls.find((c) => c.method === 'POST')!.body).toEqual({ name: 'News' })
    const box = w.findAll('input[type="checkbox"]').find((i) => i.element.closest('label')?.textContent?.includes('News'))!
    expect((box.element as HTMLInputElement).checked).toBe(true)
    w.unmount()
  })

  it('hides inline term creation from authors', async () => {
    store.user = { id: 'u2', email: 'b@example.com', display_name: 'B', role: 'author' }
    mockFetch({ 'GET /terms/core.category': { body: [] }, 'GET /terms/core.tag': { body: [] } })
    const { w } = await mountEdit('core.article', null)
    expect(w.find('#f-categories-new').exists()).toBe(false)
    w.unmount()
  })

  it('asks before leaving with unsaved changes', async () => {
    mockFetch({ ...editPageRoutes(), 'GET /objects/core.page': { body: { items: [], next_cursor: null, total: 0 } } })
    const { w, router } = await mountRouted('/content/core.page/p1')
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false)

    await w.find('#f-title').setValue('Changed')
    await router.push('/content/core.page')
    expect(confirm).toHaveBeenCalledTimes(1)
    expect(router.currentRoute.value.fullPath).toBe('/content/core.page/p1')

    confirm.mockReturnValue(true)
    await router.push('/content/core.page')
    expect(router.currentRoute.value.fullPath).toBe('/content/core.page')
    w.unmount()
  })

  it('does not ask when nothing changed', async () => {
    editPage()
    const { w, router } = await mountRouted('/content/core.page/p1')
    expect(w.find('#f-title').exists()).toBe(true)
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false)
    await router.push('/content/core.page')
    expect(confirm).not.toHaveBeenCalled()
    expect(router.currentRoute.value.fullPath).toBe('/content/core.page')
    w.unmount()
  })
})
