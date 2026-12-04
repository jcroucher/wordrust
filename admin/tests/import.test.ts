import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import ImportView from '../src/views/ImportView.vue'
import { setCsrfToken } from '../src/api'
import { store } from '../src/store'
import { mockFetch, testRouter } from './helpers'

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'admin' }
  store.checked = true
  setCsrfToken('csrf-1')
})
afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

const report = {
  counts: { posts: 12, pages: 6, attachments: 4, categories: 3, tags: 5, authors: 2 },
  items: [
    { wp_id: 10, wp_type: 'post', title: 'Hello world', target_type: 'core.article', target_id: 'a1', warnings: [] },
    {
      wp_id: 11,
      wp_type: 'page',
      title: 'Services',
      target_type: 'core.page',
      target_id: 'p2',
      warnings: [{ kind: 'unsupported_block', name: 'acme/slider', message: 'Kept as HTML' }],
    },
  ],
  skipped: [{ wp_id: 99, title: 'Menu item', reason: 'nav_menu_item is not imported yet' }],
  media_failures: [{ url: 'https://old.example.com/wp-content/uploads/x.jpg', reason: 'not found in uploads zip' }],
  redirects: [{ from: '/?page_id=11', to: '/services' }],
  users_created: [{ email: 'editor@old.example.com', display_name: 'Ed', needs_reset: true }],
}

describe('ImportView', () => {
  it('uploads the WXR with options and navigates to the run', async () => {
    const { calls } = mockFetch({
      'GET /imports': { body: { items: [] } },
      'POST /imports/wxr': { body: { run_id: 'run1' } },
    })
    const router = testRouter()
    await router.push('/import')
    const w = mount(ImportView, { global: { plugins: [router] } })
    await flushPromises()

    const submit = w.find('button[type="submit"]')
    expect(submit.attributes('disabled')).toBeDefined()

    const file = new File(['<rss/>'], 'site.xml', { type: 'text/xml' })
    const input = w.find('#imp-wxr').element as HTMLInputElement
    Object.defineProperty(input, 'files', { value: [file] })
    await w.find('#imp-wxr').trigger('change')
    await w.findAll('input[type="checkbox"]')[0]!.setValue(true)
    await w.find('form').trigger('submit')
    await flushPromises()

    const post = calls.find((c) => c.method === 'POST')!
    const fd = post.body as FormData
    expect((fd.get('wxr') as File).name).toBe('site.xml')
    expect(fd.get('uploads')).toBeNull()
    expect(fd.get('fetch_media')).toBe('true')
    expect(fd.get('overwrite')).toBe('false')
    expect(router.currentRoute.value.fullPath).toBe('/import/run1')
  })

  it('polls until done and then shows the report', async () => {
    vi.useFakeTimers()
    let n = 0
    const { calls } = mockFetch({
      'GET /imports/run1': () => {
        n++
        if (n === 1) return { body: { id: 'run1', status: 'queued', progress: null, report: null } }
        if (n === 2) return { body: { id: 'run1', status: 'running', progress: { done: 5, total: 20, phase: 'Posts' }, report: null } }
        return { body: { id: 'run1', status: 'done', progress: { done: 20, total: 20 }, report } }
      },
    })
    const router = testRouter()
    await router.push('/import/run1')
    const w = mount(ImportView, { props: { runId: 'run1' }, global: { plugins: [router] } })
    await flushPromises()
    expect(w.text()).toContain('Waiting to start')

    await vi.advanceTimersByTimeAsync(1000)
    await flushPromises()
    expect(w.text()).toContain('Importing')
    expect(w.text()).toContain('5 of 20')
    expect(w.find('progress').attributes('value')).toBe('25')

    await vi.advanceTimersByTimeAsync(1000)
    await flushPromises()
    expect(w.text()).toContain('Import finished')
    expect(w.text()).toContain('posts')
    expect(w.find('dl.counts').text()).toContain('12')
    // Only items with warnings are listed, linked to their edit screen.
    const review = w.findAll('tbody tr')
    expect(review[0]!.text()).toContain('Services')
    expect(review[0]!.text()).toContain('acme/slider')
    expect(review[0]!.find('a').attributes('href')).toBe('/admin/content/core.page/p2')
    expect(w.text()).not.toContain('Hello world')
    expect(w.text()).toContain('nav_menu_item is not imported yet')
    expect(w.text()).toContain('not found in uploads zip')
    expect(w.text()).toContain('editor@old.example.com')
    expect(w.text()).toContain('/?page_id=11')

    // Polling stops once the run is finished.
    const before = calls.length
    await vi.advanceTimersByTimeAsync(5000)
    expect(calls.length).toBe(before)
    w.unmount()
  })

  it('shows a failed run', async () => {
    mockFetch({ 'GET /imports/run2': { body: { id: 'run2', status: 'failed', error: 'XML is not well-formed at line 3.', report: null } } })
    const router = testRouter()
    await router.push('/import/run2')
    const w = mount(ImportView, { props: { runId: 'run2' }, global: { plugins: [router] } })
    await flushPromises()
    expect(w.find('[role="alert"]').text()).toContain('XML is not well-formed')
  })
})
