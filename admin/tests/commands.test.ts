// E07-04: module commands as permissioned admin actions with generated forms.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import CommandActions from '../src/components/CommandActions.vue'
import { store } from '../src/store'
import type { CommandAction } from '../src/api'
import { mockFetch } from './helpers'

const RSVP: CommandAction = {
  name: 'events.rsvp@1',
  label: 'RSVP',
  owner: 'events',
  destructive: false,
  errors: ['event_full'],
  fields: [
    { name: 'event_id', type: 'ref', to: 'events.event', required: true, label: 'Event' },
    { name: 'guests', type: 'int', min: 0, max: 4, label: 'Guests' },
    { name: 'note', type: 'text', help: 'Shown to the organiser.' },
  ],
  targets: [{ type: 'events.event', field: 'event_id' }],
  target_field: 'event_id',
}

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'author' }
  document.documentElement.lang = 'en'
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
})
afterEach(() => {
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  document.body.innerHTML = ''
})

describe('command actions', () => {
  it('runs a command for the object on its edit screen, with an idempotency key', async () => {
    const { calls } = mockFetch({
      'GET /commands': { body: { items: [RSVP] } },
      'POST /commands/events.rsvp%401': { body: { id: 'r1' } },
    })
    const w = mount(CommandActions, { props: { type: 'events.event', objectId: 'e1' }, attachTo: document.body })
    await flushPromises()
    expect(calls[0]!.url).toBe('/api/v1/commands?type=events.event')
    const toggle = w.get('button[aria-expanded]')
    expect(toggle.text()).toBe('RSVP')
    await toggle.trigger('click')
    expect(toggle.attributes('aria-expanded')).toBe('true')
    // The target field is this event: no picker for it.
    expect(w.find('select').exists()).toBe(false)
    expect(w.text()).toContain('Event: this item.')
    await w.get('input[type=number]').setValue('2')
    await w.get('form').trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.method === 'POST')!
    expect(post.url).toBe('/api/v1/commands/events.rsvp%401')
    expect(post.body).toEqual({ event_id: 'e1', guests: 2 })
    expect(post.headers['Idempotency-Key']).toBeTruthy()
    expect(w.get('[role=status]').text()).toBe('RSVP: done.')
  })

  it('picks the target on a list screen and shows a module error', async () => {
    const { calls } = mockFetch({
      'GET /commands': { body: { items: [{ ...RSVP, target_field: 'event_id' }] } },
      'GET /objects/events.event': { body: { items: [{ id: 'e7', title: 'Jazz night', status: 'published', updated_at: '', url: null }], next_cursor: null } },
      'POST /commands/events.rsvp%401': { status: 422, body: { error: { code: 'event_full', message: 'That event is full.' } } },
    })
    const w = mount(CommandActions, { props: { type: 'events.event' }, attachTo: document.body })
    await flushPromises()
    await w.get('button[aria-expanded]').trigger('click')
    await flushPromises()
    // Required field left empty: no request.
    await w.get('form').trigger('submit')
    expect(calls.some((c) => c.method === 'POST')).toBe(false)
    expect(w.text()).toContain('Required.')
    await w.get('select').setValue('e7')
    await w.get('form').trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.method === 'POST')!.body).toEqual({ event_id: 'e7' })
    expect(w.get('[role=alert]').text()).toBe('RSVP failed: That event is full.')
  })

  it('shows nothing when the user may run no command', async () => {
    mockFetch({ 'GET /commands': { body: { items: [] } } })
    const w = mount(CommandActions, { props: { type: 'events.event', objectId: 'e1' } })
    await flushPromises()
    expect(w.find('section').exists()).toBe(false)
  })

  it('asks before a destructive command', async () => {
    const { calls } = mockFetch({
      'GET /commands': { body: { items: [{ ...RSVP, name: 'events.cancel@1', label: 'Cancel event', destructive: true, fields: [RSVP.fields[0]] }] } },
      'POST /commands/events.cancel%401': { body: {} },
    })
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false)
    const w = mount(CommandActions, { props: { type: 'events.event', objectId: 'e1' } })
    await flushPromises()
    await w.get('button[aria-expanded]').trigger('click')
    await w.get('form').trigger('submit')
    expect(confirm).toHaveBeenCalled()
    expect(calls.some((c) => c.method === 'POST')).toBe(false)
  })

  it('has no serious axe issues with a form open', async () => {
    mockFetch({
      'GET /commands': { body: { items: [RSVP] } },
      'GET /objects/events.event': { body: { items: [], next_cursor: null } },
    })
    const w = mount(CommandActions, { props: { type: 'events.event' }, attachTo: document.body })
    await flushPromises()
    await w.get('button[aria-expanded]').trigger('click')
    await flushPromises()
    const res = await axe.run(w.element, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
    expect(res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
  })
})
