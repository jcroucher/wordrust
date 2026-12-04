import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import LoginView from '../src/views/LoginView.vue'
import ImportView from '../src/views/ImportView.vue'
import EditView from '../src/views/EditView.vue'
import MediaView from '../src/views/MediaView.vue'
import { DEFAULT_TYPES, store } from '../src/store'
import { mockFetch, testRouter } from './helpers'

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'admin' }
  store.checked = true
  store.types = DEFAULT_TYPES
  document.documentElement.lang = 'en'
  // jsdom has no canvas; axe's icon-ligature heuristic tolerates a null context.
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

async function seriousViolations(el: Element) {
  // jsdom has no layout, so colour contrast is checked by hand in the design tokens.
  const res = await axe.run(el, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
  return res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(' | ')}`)
}

describe('accessibility (axe, serious and critical)', () => {
  it('login', async () => {
    const router = testRouter()
    await router.push('/login')
    const w = mount(LoginView, { global: { plugins: [router] }, attachTo: document.body })
    expect(await seriousViolations(w.element)).toEqual([])
    w.unmount()
  })

  it('import form', async () => {
    mockFetch({ 'GET /imports': { body: [] } })
    const router = testRouter()
    await router.push('/import')
    const w = mount(ImportView, { global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(await seriousViolations(w.element.parentElement!)).toEqual([])
    w.unmount()
  })

  it('edit page', async () => {
    mockFetch({
      'GET /objects/core.page/p1': {
        body: { id: 'p1', version: 1, status: 'draft', url: '/a', title: 'A', slug: 'a', body: { type: 'doc', content: [{ type: 'paragraph' }] } },
      },
      'GET /objects/core.page': { body: { items: [], next_cursor: null } },
    })
    const router = testRouter()
    await router.push('/content/core.page/p1')
    const w = mount(EditView, { props: { type: 'core.page', id: 'p1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(await seriousViolations(w.element.parentElement!)).toEqual([])
    w.unmount()
  })

  it('media library', async () => {
    mockFetch({
      'GET /media': {
        body: { items: [{ id: 'm1', sha256: 'ab', filename: 'a.png', mime: 'image/png', bytes: 2000, width: 10, height: 10, alt: 'An A', caption: null, title: null, created_at: '' }], next_cursor: null },
      },
    })
    const router = testRouter()
    await router.push('/media')
    const w = mount(MediaView, { global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(await seriousViolations(w.element.parentElement!)).toEqual([])
    w.unmount()
  })
})
