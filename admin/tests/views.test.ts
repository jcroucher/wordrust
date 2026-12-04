import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import ListView from '../src/views/ListView.vue'
import EditView from '../src/views/EditView.vue'
import { DEFAULT_TYPES, store } from '../src/store'
import { setCsrfToken } from '../src/api'
import { flush, mockFetch, testRouter } from './helpers'

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'admin' }
  store.checked = true
  store.types = DEFAULT_TYPES
  setCsrfToken('csrf-1')
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('ListView', () => {
  it('lists items, filters by status and pages with the cursor', async () => {
    const { calls } = mockFetch({
      'GET /objects/core.page': (c) => {
        if (c.url.includes('cursor=c2')) return { body: { items: [{ id: 'p3', title: 'Third', status: 'draft', updated_at: '2026-10-01T00:00:00Z', url: null }], next_cursor: null } }
        return {
          body: {
            items: [
              { id: 'p1', title: 'About', status: 'published', updated_at: '2026-10-01T00:00:00Z', url: '/about' },
              { id: 'p2', title: '', status: 'draft', updated_at: '2026-10-02T00:00:00Z', url: null },
            ],
            next_cursor: 'c2',
          },
        }
      },
    })
    const router = testRouter()
    await router.push('/content/core.page')
    const w = mount(ListView, { props: { type: 'core.page' }, global: { plugins: [router] } })
    await flushPromises()

    expect(w.find('h1').text()).toBe('Pages')
    const rows = w.findAll('tbody tr')
    expect(rows).toHaveLength(2)
    expect(rows[0]!.text()).toContain('About')
    expect(rows[0]!.find('a').attributes('href')).toBe('/admin/content/core.page/p1')
    expect(rows[1]!.text()).toContain('(no title)')
    expect(rows[0]!.text()).toContain('View')

    await w.find('button.btn:not([type="submit"])').trigger('click') // Load more
    await flushPromises()
    expect(w.findAll('tbody tr')).toHaveLength(3)
    expect(calls.at(-1)!.url).toContain('cursor=c2')

    await w.find('#list-status').setValue('draft')
    await flushPromises()
    expect(calls.at(-1)!.url).toBe('/api/v1/objects/core.page?status=draft&limit=25')
  })
})

const pageRecord = {
  id: 'p1',
  version: 4,
  status: 'draft',
  url: '/about',
  updated_at: '2026-10-01T00:00:00Z',
  title: 'About us',
  slug: 'about',
  body: { type: 'doc', content: [{ type: 'paragraph', content: [{ type: 'text', text: 'Hello' }] }] },
  parent: null,
  menu_order: 0,
  template: '',
  featured_image: null,
  seo_title: '',
  seo_description: '',
}

function editMocks(patch: (c: { body: unknown }) => { status?: number; body?: unknown }) {
  return mockFetch({
    'GET /objects/core.page/p1': { body: pageRecord },
    'GET /objects/core.page': { body: { items: [{ id: 'p9', title: 'Parent page', status: 'published', updated_at: '', url: '/x' }], next_cursor: null } },
    'PATCH /objects/core.page/p1': patch,
  })
}

describe('EditView', () => {
  it('loads a page, edits it and publishes with the version and CSRF token', async () => {
    const { calls } = editMocks((c) => ({ body: { ...pageRecord, ...(c.body as object), version: 5, status: 'published' } }))
    const router = testRouter()
    await router.push('/content/core.page/p1')
    const w = mount(EditView, { props: { type: 'core.page', id: 'p1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    await flush()

    expect(w.find('h1').text()).toBe('Edit page')
    expect((w.find('#f-title').element as HTMLInputElement).value).toBe('About us')
    expect(w.find('.tiptap').text()).toContain('Hello')
    // Parent options exclude the page itself.
    expect(w.find('#f-parent').text()).toContain('Parent page')

    await w.find('#f-title').setValue('About our team')
    const publish = w.findAll('button').find((b) => b.text() === 'Publish')!
    await publish.trigger('click')
    await flushPromises()

    const patch = calls.find((c) => c.method === 'PATCH')!
    expect(patch.headers['X-CSRF-Token']).toBe('csrf-1')
    const body = patch.body as Record<string, unknown>
    expect(body.version).toBe(4)
    expect(body.status).toBe('published')
    expect(body.title).toBe('About our team')
    expect(body.body).toEqual(pageRecord.body)
    expect(w.text()).toContain('Published.')
    // A published page offers View.
    expect(w.find('a[href="/about"]').exists()).toBe(true)
    w.unmount()
  })

  it('shows the conflict message on 409 and keeps the edits', async () => {
    editMocks(() => ({ status: 409, body: { error: { code: 'version_conflict', message: 'stale version' } } }))
    const router = testRouter()
    await router.push('/content/core.page/p1')
    const w = mount(EditView, { props: { type: 'core.page', id: 'p1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    await w.find('#f-title').setValue('Mine')
    await w.find('form').trigger('submit')
    await flushPromises()
    const alert = w.find('[role="alert"]')
    expect(alert.text()).toContain('someone else changed this item')
    expect((w.find('#f-title').element as HTMLInputElement).value).toBe('Mine')
    w.unmount()
  })

  it('shows field errors from a 422', async () => {
    editMocks(() => ({ status: 422, body: { error: { code: 'validation_failed', message: 'Fix the errors below', fields: { title: 'Title is required' } } } }))
    const router = testRouter()
    await router.push('/content/core.page/p1')
    const w = mount(EditView, { props: { type: 'core.page', id: 'p1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(w.text()).toContain('Title is required')
    expect(w.find('#f-title').attributes('aria-invalid')).toBe('true')
    w.unmount()
  })

  it('creates a new item then navigates to its edit URL', async () => {
    const { calls } = mockFetch({
      'GET /objects/core.page': { body: { items: [], next_cursor: null } },
      'POST /objects/core.page': (c) => ({ status: 201, body: { ...pageRecord, ...(c.body as object), id: 'new1', version: 1 } }),
      'GET /objects/core.page/new1': { body: { ...pageRecord, id: 'new1', version: 1 } },
    })
    const router = testRouter()
    await router.push('/content/core.page/new')
    const w = mount(EditView, { props: { type: 'core.page', id: null }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(w.find('h1').text()).toBe('Add page')
    await w.find('#f-title').setValue('Contact')
    await w.find('form').trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.method === 'POST')!
    expect((post.body as Record<string, unknown>).title).toBe('Contact')
    expect((post.body as Record<string, unknown>).status).toBe('draft')
    expect(router.currentRoute.value.fullPath).toBe('/content/core.page/new1')
    w.unmount()
  })
})
