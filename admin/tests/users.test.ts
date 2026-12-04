// The users admin (E02-09) and the email screen (E09b-01, E09b-04).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import axe from 'axe-core'
import type { Component } from 'vue'
import UsersView from '../src/views/UsersView.vue'
import EmailView from '../src/views/EmailView.vue'
import { setCsrfToken, type EmailSettings, type User } from '../src/api'
import { store } from '../src/store'
import { mockFetch, testRouter } from './helpers'

beforeEach(() => {
  store.user = { id: 'u0', email: 'admin@example.com', display_name: 'Ada', role: 'admin' }
  store.checked = true
  setCsrfToken('csrf-1')
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

const steppedUp = () => ({ body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } })

function user(over: Partial<User>): User {
  return { id: 'u1', email: 'ed@example.com', display_name: 'Ed', role: 'editor', status: 'active', ...over }
}

async function mountAt(view: Component, path: string, routes: Parameters<typeof mockFetch>[0]) {
  const mock = mockFetch(routes)
  const router = testRouter()
  await router.push(path)
  const w = mount(view, { global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  return { w, ...mock }
}

async function serious(el: Element) {
  document.documentElement.lang = 'en'
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
  const res = await axe.run(el, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
  return res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)
}

describe('UsersView', () => {
  it('lists users with their status, and never offers to deactivate yourself', async () => {
    const { w } = await mountAt(UsersView, '/users', {
      'GET /users': {
        body: {
          items: [
            user({ id: 'u0', email: 'admin@example.com', role: 'admin' }),
            user({}),
            user({ id: 'u2', email: 'gone@example.com', status: 'deactivated' }),
            user({ id: 'u3', email: 'member@example.com', role: 'subscriber', status: 'unverified' }),
          ],
        },
      },
    })
    const rows = w.findAll('tbody tr')
    expect(rows).toHaveLength(4)
    expect(rows[0]!.find('button[aria-label^="Deactivate"]').exists()).toBe(false)
    expect(rows[1]!.find('button[aria-label="Deactivate ed@example.com"]').exists()).toBe(true)
    expect(rows[2]!.text()).toContain('Deactivated')
    expect(rows[2]!.find('button[aria-label="Reactivate gone@example.com"]').exists()).toBe(true)
    expect(rows[3]!.text()).toContain('Email not confirmed')
    expect(rows[3]!.findAll('option').map((o) => o.text())).toEqual(['subscriber', 'author', 'editor', 'admin'])
    expect(await serious(w.element.parentElement!)).toEqual([])
    w.unmount()
  })

  it('steps up before a role change and reports the last-admin rule', async () => {
    let role = 'editor'
    const { w, calls } = await mountAt(UsersView, '/users', {
      'GET /users': () => ({ body: { items: [user({ role: role as User['role'] })] } }),
      'POST /auth/step-up': (c) =>
        (c.body as { password: string }).password === 'pw' ? steppedUp() : { status: 401, body: { error: { code: 'invalid_credentials', message: 'no' } } },
      'PATCH /users/u1': (c) => {
        role = (c.body as { role: string }).role
        if (role === 'author') return { status: 409, body: { error: { code: 'last_admin', message: 'This is the only active admin.' } } }
        return { body: user({ role: role as User['role'] }) }
      },
    })
    await w.find('#role-u1').setValue('admin')
    await w.find('#users-password').setValue('bad')
    await w.find('button[aria-label="Save role for ed@example.com"]').trigger('click')
    await flushPromises()
    expect(w.find('[role="alert"]').text()).toContain('isn’t right')
    expect(calls.some((c) => c.method === 'PATCH')).toBe(false)

    await w.find('#role-u1').setValue('admin')
    await w.find('#users-password').setValue('pw')
    await w.find('button[aria-label="Save role for ed@example.com"]').trigger('click')
    await flushPromises()
    const patch = calls.find((c) => c.method === 'PATCH')!
    expect(patch.body).toEqual({ role: 'admin' })
    expect(patch.headers['X-CSRF-Token']).toBe('csrf-1')
    // Stepped up: the password field is gone for five minutes.
    expect(w.find('#users-password').exists()).toBe(false)

    await w.find('#role-u1').setValue('author')
    await w.find('button[aria-label="Save role for ed@example.com"]').trigger('click')
    await flushPromises()
    expect(w.find('[role="alert"]').text()).toContain('only active admin')
    w.unmount()
  })

  it('deactivates after a step-up, and asks again when the server says it lapsed', async () => {
    let lapsed = true
    const { w, calls } = await mountAt(UsersView, '/users', {
      'GET /users': { body: { items: [user({})] } },
      'POST /auth/step-up': steppedUp(),
      'POST /users/u1/deactivate': () => {
        if (lapsed) {
          lapsed = false
          return { status: 403, body: { error: { code: 'step_up_required', message: 'Confirm your password to continue.' } } }
        }
        return { body: user({ status: 'deactivated' }) }
      },
    })
    await w.find('#users-password').setValue('pw')
    await w.find('button[aria-label="Deactivate ed@example.com"]').trigger('click')
    await flushPromises()
    expect(w.find('[role="alert"]').text()).toContain('Confirm your password')
    expect(w.find('#users-password').exists()).toBe(true)
    await w.find('#users-password').setValue('pw')
    await w.find('button[aria-label="Deactivate ed@example.com"]').trigger('click')
    await flushPromises()
    expect(calls.filter((c) => c.url.endsWith('/deactivate'))).toHaveLength(2)
    w.unmount()
  })

  it('invites without step-up, except for admins', async () => {
    const { w, calls } = await mountAt(UsersView, '/users', {
      'GET /users': { body: { items: [] } },
      'POST /auth/step-up': steppedUp(),
      'POST /users': (c) => ({ status: 201, body: user({ email: (c.body as { email: string }).email }) }),
    })
    await w.find('#invite-email').setValue('new@example.com')
    await w.find('#invite-name').setValue('New')
    await w.find('section form').trigger('submit')
    await flushPromises()
    expect(calls.some((c) => c.url.endsWith('/auth/step-up'))).toBe(false)
    expect(calls.find((c) => c.method === 'POST' && c.url.endsWith('/users'))!.body).toEqual({
      email: 'new@example.com',
      display_name: 'New',
      role: 'author',
    })
    await w.find('#invite-email').setValue('boss@example.com')
    await w.find('#invite-role').setValue('admin')
    await w.find('#users-password').setValue('pw')
    await w.find('section form').trigger('submit')
    await flushPromises()
    expect(calls.some((c) => c.url.endsWith('/auth/step-up'))).toBe(true)
    w.unmount()
  })

  it('turns registration on', async () => {
    const { w, calls } = await mountAt(UsersView, '/users', {
      'GET /auth/options': { body: { registration: false } },
      'GET /users': { body: { items: [] } },
      'PUT /users/registration': (c) => ({ body: { registration: (c.body as { enabled: boolean }).enabled } }),
    })
    const button = w.find('section[aria-labelledby="registration-heading"] button')
    expect(button.text()).toBe('Turn registration on')
    await button.trigger('click')
    await flushPromises()
    expect(calls.find((c) => c.method === 'PUT')!.body).toEqual({ enabled: true })
    expect(button.text()).toBe('Turn registration off')
    w.unmount()
  })

  it('refuses non-admins without calling the API', async () => {
    store.user = { id: 'u1', email: 'ed@example.com', display_name: 'Ed', role: 'editor' }
    const { w, calls } = await mountAt(UsersView, '/users', { 'GET /users': { status: 403, body: { error: { code: 'forbidden', message: 'no' } } } })
    expect(w.text()).toContain('Only admins')
    expect(w.find('table').exists()).toBe(false)
    expect(calls).toHaveLength(0)
    w.unmount()
  })
})

const settings: EmailSettings = {
  transport: 'capture',
  selected: 'capture',
  configured: 'capture',
  capture_only: false,
  smtp: { host: 'smtp.example.com', port: 587, tls: 'starttls', username: 'site', password_set: true, from: '' },
}

describe('EmailView', () => {
  it('shows settings without the password, the masked log, and test-send errors', async () => {
    const { w, calls } = await mountAt(EmailView, '/email', {
      'GET /email/settings': { body: settings },
      'GET /emails': {
        body: {
          items: [
            { id: 'e1', module: null, template: 'core.test', to: 'j***@e***.com', status: 'dead', transport: 'smtp', attempts: 1, error: 'The SMTP server rejected the username or password (535).', subject: null, created_at: '2026-10-14T00:00:00Z', sent_at: null },
          ],
        },
      },
      'POST /email/test': { status: 502, body: { error: { code: 'send_failed', message: 'The SMTP server rejected the username or password (535).' } } },
    })
    expect(w.text()).toContain('password set')
    expect(w.text()).not.toContain('hunter2')
    expect(w.find('tbody tr').text()).toContain('j***@e***.com')
    await w.findAll('form')[1]!.trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.url.endsWith('/email/test'))!.body).toEqual({})
    expect(w.find('[role="alert"]').text()).toContain('rejected the username or password')
    expect(await serious(w.element.parentElement!)).toEqual([])
    w.unmount()
  })

  it('needs the password to switch to SMTP', async () => {
    const { w, calls } = await mountAt(EmailView, '/email', {
      'GET /email/settings': { body: settings },
      'GET /emails': { body: { items: [] } },
      'POST /auth/step-up': steppedUp(),
      'PATCH /email/settings': { body: { ...settings, transport: 'smtp', selected: 'smtp' } },
    })
    expect(w.find('#email-password').exists()).toBe(false)
    await w.find('#transport-smtp').setValue(true)
    expect(w.find('#email-password').exists()).toBe(true)
    await w.find('#email-password').setValue('pw')
    await w.findAll('form')[0]!.trigger('submit')
    await flushPromises()
    const order = calls.filter((c) => c.method !== 'GET').map((c) => `${c.method} ${c.url}`)
    expect(order).toEqual(['POST /api/v1/auth/step-up', 'PATCH /api/v1/email/settings'])
    expect(calls.find((c) => c.method === 'PATCH')!.body).toEqual({ transport: 'smtp' })
    w.unmount()
  })

  it('warns when the host only captures', async () => {
    const { w } = await mountAt(EmailView, '/email', {
      'GET /email/settings': { body: { ...settings, capture_only: true } },
      'GET /emails': { body: { items: [] } },
    })
    expect(w.text()).toContain('Nothing reaches real recipients')
    w.unmount()
  })
})
