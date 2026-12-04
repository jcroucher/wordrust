// E16c-06: the Forms screen lists forms and shows submissions as text.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import FormsView from '../src/views/FormsView.vue'
import { store } from '../src/store'
import type { FormDef, FormSubmission } from '../src/api'
import { mockFetch } from './helpers'

const FORM: FormDef = {
  id: 'f1',
  slug: 'contact',
  title: 'Contact',
  fields: [
    { name: 'your_name', type: 'text', label: 'Your name', required: true },
    { name: 'extras', type: 'checkbox', label: 'Extras', options: ['Parking', 'Dinner'] },
  ],
  submit_label: 'Send',
  mail: [],
  messages: { sent: 'Thanks', invalid: 'Check' },
  retention_days: 365,
  origin: 'cf7:12',
  submissions: 1,
  created_at: '2026-10-01T00:00:00Z',
  updated_at: '2026-10-01T00:00:00Z',
}

const SUB: FormSubmission = {
  id: 's1',
  form_id: 'f1',
  form_title: 'Contact',
  data: { extras: ['Parking', 'Dinner'], your_name: '<img src=x onerror=alert(1)>' },
  files: { proof: { name: 'ticket.pdf', bytes: 1200 } },
  remote_ip: '192.0.2.1',
  origin: null,
  created_at: '2026-10-02T10:00:00Z',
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

describe('forms', () => {
  it('lists forms and shows a submission as text, in field order', async () => {
    const { calls } = mockFetch({
      'GET /forms': { body: { items: [FORM], unfiled_submissions: 2 } },
      'GET /form-submissions': { body: { items: [SUB], total: 1 } },
    })
    const w = mount(FormsView, { attachTo: document.body })
    await flushPromises()
    expect(w.text()).toContain('Imported (cf7:12)')
    expect(w.text()).toContain('Imported messages')
    await w.findAll('button').find((b) => b.text().startsWith('Submissions'))!.trigger('click')
    await flushPromises()
    expect(calls.at(-1)!.url).toContain('form=f1')
    const dts = w.findAll('dt').map((d) => d.text())
    expect(dts).toEqual(['Your name', 'Extras', 'proof'])
    expect(w.get('dd a[download]').attributes('href')).toBe('/api/v1/form-submissions/s1/files/proof')
    expect(w.findAll('dd')[1]!.text()).toBe('Parking, Dinner')
    // Visitor text never becomes markup.
    expect(w.find('dd img').exists()).toBe(false)
    const res = await axe.run(w.element.parentElement!, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
    expect(res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
  })

  it('creates a form from the editor and reports a taken slug on the field', async () => {
    const { calls } = mockFetch({
      'GET /forms': { body: { items: [], unfiled_submissions: 0 } },
      'POST /forms': { status: 409, body: { error: { code: 'slug_taken', message: 'Another form has the slug “contact”.' } } },
    })
    const w = mount(FormsView, { attachTo: document.body })
    await flushPromises()
    await w.get('button.btn--primary').trigger('click')
    await w.get('#fm-title').setValue('Contact')
    await w.get('#fm-slug').setValue('contact')
    await w.get('#fm-fields').setValue('not json')
    await w.get('form').trigger('submit')
    await flushPromises()
    expect(w.text()).toContain('This must be a JSON list.')
    expect(calls.filter((c) => c.method === 'POST')).toHaveLength(0)
    await w.get('#fm-fields').setValue('[]')
    await w.get('form').trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.method === 'POST')!
    expect(post.body).toMatchObject({ title: 'Contact', slug: 'contact', fields: [], retention_days: 365 })
    expect(w.get('#fm-slug-err').text()).toContain('contact')
  })
})
