// The section-list body editor (E04-04): add, reorder, remove, settings
// forms from the theme's schemas, keyboard focus and axe.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import SectionsEditor from '../src/components/SectionsEditor.vue'
import EditView from '../src/views/EditView.vue'
import { DEFAULT_TYPES, store } from '../src/store'
import { setCsrfToken } from '../src/api'
import type { PageSection } from '../src/generated/types'
import { mockFetch, testRouter } from './helpers'

const SECTION_TYPES = {
  items: [
    { type: 'richtext-body', name: 'Body', description: 'The item’s rich-text body.', settings: [
      { key: 'show_terms', type: 'bool', label: 'Show categories and tags', default: true },
      { key: 'width', type: 'select', label: 'Width', default: 'normal', options: ['normal', 'wide'] },
    ] },
    { type: 'hero', name: 'Hero', description: 'A large heading.', settings: [
      { key: 'heading', type: 'text', label: 'Heading', default: 'Welcome', max: 120 },
      { key: 'text', type: 'text', label: 'Introduction', default: '', max: 400 },
      { key: 'button_link', type: 'url', label: 'Button link', default: '/' },
      { key: 'style', type: 'select', label: 'Background', default: 'tinted', options: ['tinted', 'plain'] },
    ] },
    { type: 'text', name: 'Text', description: 'Rich text.', settings: [
      { key: 'heading', type: 'text', label: 'Heading (optional)', default: '', max: 120 },
      { key: 'body', type: 'richtext', label: 'Text' },
      { key: 'count', type: 'range', label: 'Count', default: 3, min: 1, max: 9 },
    ] },
  ],
  colors: ['bg', 'surface', 'accent'],
}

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

/** Mounts the editor as a controlled component: emitted values flow back in. */
async function editor(initial: PageSection[]) {
  mockFetch({ 'GET /appearance/sections': { body: SECTION_TYPES } })
  const w = mount(SectionsEditor, {
    props: {
      id: 'f-sections',
      label: 'Sections',
      help: 'Build the page from sections.',
      modelValue: initial,
      'onUpdate:modelValue': (v: PageSection[]) => w.setProps({ modelValue: v }),
    },
    attachTo: document.body,
  })
  await flushPromises()
  return w
}

const current = (w: Awaited<ReturnType<typeof editor>>) => w.props('modelValue') as PageSection[]
const titles = (w: Awaited<ReturnType<typeof editor>>) => w.findAll('.sections-item__title').map((h) => h.text().replace(/\s+/g, ' '))

describe('SectionsEditor', () => {
  it('lists sections with their names and offers the theme’s section types', async () => {
    const w = await editor([
      { id: 'intro', type: 'hero', settings: { heading: 'Art by the water' } },
      { id: 'rest', type: 'richtext-body' },
    ])
    expect(titles(w)).toEqual(['Section 1. Hero: Art by the water', 'Section 2. Body'])
    const options = w.findAll('#f-sections-add option').map((o) => o.text())
    expect(options).toEqual(['Body', 'Hero', 'Text'])
    expect(w.find('#f-sections-add-desc').text()).toBe('The item’s rich-text body.')
    expect(await seriousViolations(w.element)).toEqual([])
  })

  it('adds a section with a fresh id and focuses it', async () => {
    const w = await editor([{ id: 'hero-1', type: 'hero' }])
    await w.find('#f-sections-add').setValue('hero')
    await w.findAll('button').find((b) => b.text() === 'Add section')!.trigger('click')
    await flushPromises()
    expect(current(w)).toEqual([
      { id: 'hero-1', type: 'hero' },
      { id: 'hero-2', type: 'hero', settings: {} },
    ])
    expect(document.activeElement?.id).toBe('f-sections-hero-2-h')
    // A new section's settings are open.
    expect(w.find('#f-sections-hero-2-settings').isVisible()).toBe(true)
    expect(store.announcement === '' || store.announcement.startsWith('Added Hero')).toBe(true)
  })

  it('reorders with buttons and keeps focus on the moved section', async () => {
    const w = await editor([
      { id: 'a', type: 'hero' },
      { id: 'b', type: 'text' },
      { id: 'c', type: 'richtext-body' },
    ])
    expect(w.find('#f-sections-a-up').attributes('disabled')).toBeDefined()
    expect(w.find('#f-sections-c-down').attributes('disabled')).toBeDefined()
    // Every action names its section for screen readers.
    expect(w.find('#f-sections-b-up').attributes('aria-describedby')).toBe('f-sections-b-h')

    await w.find('#f-sections-c-up').trigger('click')
    await flushPromises()
    expect(current(w).map((s) => s.id)).toEqual(['a', 'c', 'b'])
    expect(document.activeElement?.id).toBe('f-sections-c-up')

    // At the top, focus moves to the other button (the pressed one is disabled now).
    await w.find('#f-sections-c-up').trigger('click')
    await flushPromises()
    expect(current(w).map((s) => s.id)).toEqual(['c', 'a', 'b'])
    expect(document.activeElement?.id).toBe('f-sections-c-down')

    await w.find('#f-sections-a-down').trigger('click')
    await flushPromises()
    expect(current(w).map((s) => s.id)).toEqual(['c', 'b', 'a'])
    expect(document.activeElement?.id).toBe('f-sections-a-up')
  })

  it('removes a section and moves focus to its neighbour', async () => {
    const w = await editor([
      { id: 'a', type: 'hero' },
      { id: 'b', type: 'text' },
    ])
    await w.find('#f-sections-a-remove').trigger('click')
    await flushPromises()
    expect(current(w).map((s) => s.id)).toEqual(['b'])
    expect(document.activeElement?.id).toBe('f-sections-b-h')
    await w.find('#f-sections-b-remove').trigger('click')
    await flushPromises()
    expect(current(w)).toEqual([])
    expect(document.activeElement?.id).toBe('f-sections-add')
    expect(w.text()).toContain('No sections: the page shows its rich-text body.')
  })

  it('generates settings forms from the schema and writes typed values', async () => {
    const w = await editor([
      { id: 'a', type: 'hero', settings: { heading: 'Hi' } },
      { id: 'b', type: 'text' },
    ])
    const toggle = w.find('#f-sections-a-toggle')
    expect(toggle.attributes('aria-expanded')).toBe('false')
    expect(toggle.attributes('aria-controls')).toBe('f-sections-a-settings')
    await toggle.trigger('click')
    expect(toggle.attributes('aria-expanded')).toBe('true')
    // Labelled controls of the right kind, showing values or defaults.
    expect((w.find('#f-sections-a-heading').element as HTMLInputElement).value).toBe('Hi')
    expect(w.find('label[for="f-sections-a-heading"]').text()).toBe('Heading')
    expect(w.find('#f-sections-a-text').element.tagName).toBe('TEXTAREA')
    expect((w.find('#f-sections-a-style').element as HTMLSelectElement).value).toBe('tinted')
    expect(w.find('#f-sections-a-button_link').attributes('aria-describedby')).toBe('f-sections-a-button_link-hint')

    await w.find('#f-sections-a-heading').setValue('Hello')
    await w.find('#f-sections-a-style').setValue('plain')
    expect(current(w)[0]!.settings).toEqual({ heading: 'Hello', style: 'plain' })

    await w.find('#f-sections-b-toggle').trigger('click')
    const count = w.find('#f-sections-b-count')
    expect(count.attributes('type')).toBe('number')
    expect(count.attributes('min')).toBe('1')
    expect(count.attributes('max')).toBe('9')
    await count.setValue('5')
    expect(current(w)[1]!.settings).toEqual({ count: 5 })
    // Rich-text settings use the editor, labelled by the setting.
    expect(w.find('#f-sections-b-body-label').text()).toBe('Text')
    expect(await seriousViolations(w.element)).toEqual([])
  })

  it('warns about a section the active theme doesn’t have', async () => {
    const w = await editor([{ id: 'old', type: 'carousel' }])
    await w.find('#f-sections-old-toggle').trigger('click')
    expect(titles(w)).toEqual(['Section 1. carousel'])
    expect(w.find('#f-sections-old-settings').text()).toContain('The active theme has no “carousel” section')
  })

  it('shows the server’s error for the field', async () => {
    mockFetch({ 'GET /appearance/sections': { body: SECTION_TYPES } })
    const w = mount(SectionsEditor, {
      props: { id: 'f-sections', label: 'Sections', modelValue: [], error: 'Section 1: this theme has no "x" section' },
      attachTo: document.body,
    })
    await flushPromises()
    expect(w.find('#f-sections-err').text()).toContain('no "x" section')
    expect(w.find('fieldset').attributes('aria-describedby')).toBe('f-sections-err')
  })
})

describe('EditView with a section-list body', () => {
  it('saves pages with their sections (an empty list for none)', async () => {
    const { calls } = mockFetch({
      'GET /appearance/sections': { body: SECTION_TYPES },
      'GET /theme/templates': { body: { templates: ['default', 'full-width'] } },
      'GET /objects/core.page': { body: { items: [], next_cursor: null } },
      'POST /objects/core.page': (c) => ({ status: 201, body: { id: 'p1', type: 'core.page', version: 1, status: 'draft', ...(c.body as object) } }),
    })
    const router = testRouter()
    await router.push('/content/core.page/new')
    const w = mount(EditView, { props: { type: 'core.page', id: null }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(w.find('fieldset.sections-editor legend').text()).toBe('Sections')
    await w.find('#f-title').setValue('About')
    await w.find('form').trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.method === 'POST')!
    expect((post.body as Record<string, unknown>).sections).toEqual([])

    await w.find('#f-sections-add').setValue('hero')
    await w.findAll('button').find((b) => b.text() === 'Add section')!.trigger('click')
    await flushPromises()
    expect(w.find('#f-sections-hero-1-h').exists()).toBe(true)
  })
})
