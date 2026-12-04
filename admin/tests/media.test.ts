import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import MediaView from '../src/views/MediaView.vue'
import RichTextEditor from '../src/editor/RichTextEditor.vue'
import { missingAlt, setCsrfToken, type Media } from '../src/api'
import { DEFAULT_TYPES, store } from '../src/store'
import { flush, mockFetch, testRouter } from './helpers'

const base: Media = {
  id: 'm1',
  sha256: 'ab'.repeat(32),
  filename: 'coast.jpg',
  mime: 'image/jpeg',
  bytes: 200_000,
  width: 1200,
  height: 800,
  alt: '',
  caption: null,
  title: null,
  created_at: '2026-10-14T00:00:00Z',
  private: false,
  focal: null,
  path: `/media/${'ab'.repeat(32)}/coast.jpg`,
}

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'admin' }
  store.checked = true
  store.types = DEFAULT_TYPES
  document.documentElement.lang = 'en'
  setCsrfToken('csrf-1')
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

async function mountLibrary(items: Media[], extra: Parameters<typeof mockFetch>[0] = {}) {
  const mock = mockFetch({ 'GET /media': { body: { items, next_cursor: null } }, ...extra })
  const router = testRouter()
  await router.push('/media')
  const w = mount(MediaView, { global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  return { w, ...mock }
}

describe('missingAlt', () => {
  it('flags images with empty or blank alt only', () => {
    expect(missingAlt({ alt: '', mime: 'image/png' })).toBe(true)
    expect(missingAlt({ alt: '   ', mime: 'image/png' })).toBe(true)
    expect(missingAlt({ alt: 'A cat', mime: 'image/png' })).toBe(false)
    expect(missingAlt({ alt: '', mime: 'application/pdf' })).toBe(false)
    expect(missingAlt(null)).toBe(false)
  })
})

describe('MediaView', () => {
  it('warns about missing alt text in the grid and the details', async () => {
    const { w } = await mountLibrary([base, { ...base, id: 'm2', alt: 'Waves', filename: 'b.jpg' }])
    const badges = w.findAll('.media-grid .badge--warning')
    expect(badges).toHaveLength(1)
    expect(badges[0]!.text()).toBe('No alt text')

    await w.findAll('.media-grid button')[0]!.trigger('click')
    const warning = w.find('[data-testid="alt-warning"]')
    expect(warning.exists()).toBe(true)
    expect(w.find('#media-alt').attributes('aria-describedby')).toContain('media-alt-warning')

    await w.find('#media-alt').setValue('Rocks at low tide')
    expect(w.find('[data-testid="alt-warning"]').exists()).toBe(false)
    w.unmount()
  })

  it('saves alt, focal point and the private flag', async () => {
    const { w, calls } = await mountLibrary([base], {
      'PATCH /media/m1': (c) => ({ body: { ...base, ...(c.body as object), path: '/api/v1/media/m1/file' } }),
    })
    await w.find('.media-grid button').trigger('click')
    await w.find('#media-alt').setValue('A coast')
    await w.find('#focal-x').setValue('25')
    await w.find('#focal-y').setValue('80')
    await w.find('#media-private').setValue(true)
    await w.find('form').trigger('submit')
    await flushPromises()
    const patch = calls.find((c) => c.method === 'PATCH')!
    expect(patch.body).toEqual({ alt: 'A coast', caption: '', private: true, focal: { x: 0.25, y: 0.8 } })
    expect(w.find('.media-grid .badge:not(.badge--warning)').text()).toBe('Private')
    w.unmount()
  })

  it('sets the focal point by clicking the preview, and clears it', async () => {
    const { w, calls } = await mountLibrary([{ ...base, alt: 'x', focal: { x: 0.1, y: 0.2 } }], {
      'PATCH /media/m1': (c) => ({ body: { ...base, ...(c.body as object) } }),
    })
    await w.find('.media-grid button').trigger('click')
    expect((w.find('#focal-x').element as HTMLInputElement).value).toBe('10')
    const frame = w.find('.focal__frame')
    frame.element.getBoundingClientRect = () => ({ left: 0, top: 0, width: 200, height: 100, right: 200, bottom: 100, x: 0, y: 0, toJSON: () => ({}) })
    await frame.trigger('click', { clientX: 150, clientY: 25 })
    expect((w.find('#focal-x').element as HTMLInputElement).value).toBe('75')
    expect((w.find('#focal-y').element as HTMLInputElement).value).toBe('25')
    expect(w.find('.focal__dot').attributes('style')).toContain('left: 75%')
    await w.findAll('button').find((b) => b.text() === 'Clear')!.trigger('click')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect((calls.find((c) => c.method === 'PATCH')!.body as { focal: unknown }).focal).toBeNull()
    w.unmount()
  })

  it('uploads as private and makes an expiring link', async () => {
    const priv = { ...base, id: 'm9', alt: 'Secret', private: true, path: '/api/v1/media/m9/file' }
    const { w, calls } = await mountLibrary([], {
      'POST /media': { status: 201, body: priv },
      'POST /media/m9/signed-url': { body: { url: 'http://x/media/private/m9?expires=1&sig=ab', path: '/media/private/m9?expires=1&sig=ab', expires_at: '' } },
    })
    await w.find('input[type="checkbox"]').setValue(true)
    const input = w.find('#media-upload')
    Object.defineProperty(input.element, 'files', { value: [new File(['x'], 'secret.jpg', { type: 'image/jpeg' })] })
    await input.trigger('change')
    await flushPromises()
    const post = calls.find((c) => c.method === 'POST')!
    expect((post.body as FormData).get('private')).toBe('true')

    await w.find('.media-grid button').trigger('click')
    expect(w.text()).not.toContain('URL:')
    await w.findAll('button').find((b) => b.text().includes('1-hour link'))!.trigger('click')
    await flush()
    expect(calls.at(-1)!.body).toEqual({ ttl_seconds: 3600 })
    expect(w.find('a[href^="http://x/media/private/m9"]').exists()).toBe(true)
    w.unmount()
  })

  it('warns that cached public copies survive making a file private', async () => {
    const { w } = await mountLibrary([base, { ...base, id: 'm2', private: true, filename: 'p.jpg', alt: 'x' }])
    await w.findAll('.media-grid button')[0]!.trigger('click')
    expect(w.find('[data-testid="private-warning"]').exists()).toBe(false)
    await w.find('#media-private').setValue(true)
    const warning = w.find('[data-testid="private-warning"]')
    expect(warning.exists()).toBe(true)
    expect(warning.text()).toContain('cached')
    expect(w.find('#media-private').attributes('aria-describedby')).toContain('media-private-warning')
    await w.find('#media-private').setValue(false)
    expect(w.find('[data-testid="private-warning"]').exists()).toBe(false)
    // Already private: nothing to warn about.
    await w.findAll('.media-grid button')[1]!.trigger('click')
    expect(w.find('[data-testid="private-warning"]').exists()).toBe(false)
    w.unmount()
  })

  it('says when a private upload matched a public file', async () => {
    const warning = 'This exact file is already in the library as a public file, so it is public, not private.'
    const { w } = await mountLibrary([base], {
      'POST /media': { status: 200, body: { ...base, already_public: true, warning } },
    })
    await w.find('input[type="checkbox"]').setValue(true)
    const input = w.find('#media-upload')
    Object.defineProperty(input.element, 'files', { value: [new File(['x'], 'again.jpg', { type: 'image/jpeg' })] })
    await input.trigger('change')
    await flushPromises()
    const shown = w.find('[data-testid="upload-warning"]')
    expect(shown.exists()).toBe(true)
    expect(shown.text()).toContain(`again.jpg: ${warning}`)
    expect(w.findAll('.media-grid li')).toHaveLength(1)
    w.unmount()
  })

  it('has no serious axe issues with the details panel open', async () => {
    const { w } = await mountLibrary([base])
    await w.find('.media-grid button').trigger('click')
    const res = await axe.run(w.element.parentElement!, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
    const serious = res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)
    expect(serious).toEqual([])
    w.unmount()
  })
})

describe('editor image node', () => {
  it('shows an a11y warning for an image inserted without alt', async () => {
    const doc = {
      type: 'doc',
      content: [
        { type: 'image', attrs: { src: '/media/aa/one.jpg', alt: null, title: null, width: null, height: null, mediaId: 'm1', caption: null } },
        { type: 'image', attrs: { src: '/media/bb/two.jpg', alt: 'Two', title: null, width: null, height: null, mediaId: 'm2', caption: null } },
      ],
    }
    const w = mount(RichTextEditor, { props: { modelValue: doc, label: 'Body' }, attachTo: document.body })
    await flush(10)
    const warnings = w.findAll('[data-testid="alt-warning"]')
    expect(warnings).toHaveLength(1)
    expect(warnings[0]!.text()).toContain('No alt text')
    w.unmount()
  })
})
