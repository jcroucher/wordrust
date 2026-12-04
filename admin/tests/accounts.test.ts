// Public account screens (E02-07, E02-08): forgot/reset password, registration, email verification.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import axe from 'axe-core'
import type { Component } from 'vue'
import ForgotPasswordView from '../src/views/ForgotPasswordView.vue'
import ResetPasswordView from '../src/views/ResetPasswordView.vue'
import RegisterView from '../src/views/RegisterView.vue'
import VerifyEmailView from '../src/views/VerifyEmailView.vue'
import LoginView from '../src/views/LoginView.vue'
import { store } from '../src/store'
import { mockFetch, testRouter } from './helpers'

const TOKEN = 'a'.repeat(64)

beforeEach(() => {
  store.user = null
  store.checked = true
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

async function mountAt(view: Component, path: string, routes: Parameters<typeof mockFetch>[0]) {
  const mock = mockFetch(routes)
  const router = testRouter()
  await router.push(path)
  const w = mount(view, { global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  return { w, router, ...mock }
}

async function noSeriousViolations(el: Element) {
  document.documentElement.lang = 'en'
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
  const res = await axe.run(el, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
  return res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)
}

describe('ForgotPasswordView', () => {
  it('asks for a link and shows the server’s neutral answer', async () => {
    const { w, calls } = await mountAt(ForgotPasswordView, '/forgot-password', {
      'POST /auth/password-reset': { status: 202, body: { message: 'If that address has an account, we sent a link.' } },
    })
    await w.find('#forgot-email').setValue(' ada@example.com ')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.method === 'POST')!.body).toEqual({ email: 'ada@example.com' })
    expect(w.find('[role="status"]').text()).toContain('If that address has an account')
    expect(w.find('form').exists()).toBe(false)
    expect(await noSeriousViolations(w.element)).toEqual([])
    w.unmount()
  })

  it('shows rate limiting readably', async () => {
    const { w } = await mountAt(ForgotPasswordView, '/forgot-password', {
      'POST /auth/password-reset': { status: 429, body: { error: { code: 'too_many_attempts', message: 'Too many attempts. Try again in 15 minutes.' } } },
    })
    await w.find('#forgot-email').setValue('ada@example.com')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(w.find('[role="alert"]').text()).toContain('Too many attempts')
    w.unmount()
  })
})

describe('ResetPasswordView', () => {
  it('sets a new password with the token from the link', async () => {
    const { w, calls } = await mountAt(ResetPasswordView, `/reset-password?token=${TOKEN}`, {
      'POST /auth/password-reset/confirm': { body: { email: 'ada@example.com' } },
    })
    expect(w.find('h1').text()).toBe('Choose a new password')
    await w.find('#reset-password').setValue('short')
    await w.find('#reset-confirm').setValue('short')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(w.find('[role="alert"]').text()).toContain('at least 10')
    expect(calls).toHaveLength(0)

    await w.find('#reset-password').setValue('a long new passphrase')
    await w.find('#reset-confirm').setValue('a long new passphrase!')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(w.find('[role="alert"]').text()).toContain('don’t match')

    await w.find('#reset-confirm').setValue('a long new passphrase')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(calls[0]!.body).toEqual({ token: TOKEN, password: 'a long new passphrase' })
    expect(w.find('[role="status"]').text()).toContain('signed out everywhere')
    w.unmount()
  })

  it('titles invitations and reports a used or expired link', async () => {
    const { w } = await mountAt(ResetPasswordView, `/reset-password?token=${TOKEN}&invite=1`, {
      'POST /auth/password-reset/confirm': { status: 400, body: { error: { code: 'invalid_token', message: 'This link is invalid or has expired. Ask for a new one.' } } },
    })
    expect(w.find('h1').text()).toBe('Accept your invitation')
    await w.find('#reset-password').setValue('a long new passphrase')
    await w.find('#reset-confirm').setValue('a long new passphrase')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(w.find('[role="alert"]').text()).toContain('expired')
    expect(await noSeriousViolations(w.element)).toEqual([])
    w.unmount()
  })

  it('titles the confirm-and-choose link an unverified account gets', async () => {
    const { w } = await mountAt(ResetPasswordView, `/reset-password?token=${TOKEN}&verify=1`, {})
    expect(w.find('h1').text()).toBe('Confirm your email and choose a password')
    expect(w.find('form').exists()).toBe(true)
    w.unmount()
  })

  it('explains a link without a token', async () => {
    const { w } = await mountAt(ResetPasswordView, '/reset-password', {})
    expect(w.find('form').exists()).toBe(false)
    expect(w.text()).toContain('incomplete')
    w.unmount()
  })
})

describe('RegisterView', () => {
  it('says so when registration is off', async () => {
    const { w } = await mountAt(RegisterView, '/register', {
      'GET /auth/register': { status: 404, body: { error: { code: 'not_found', message: 'Not found.' } } },
    })
    expect(w.text()).toContain('doesn’t take new registrations')
    expect(w.find('form').exists()).toBe(false)
    w.unmount()
  })

  it('sends the time-trap token and an empty, hidden honeypot', async () => {
    const { w, calls } = await mountAt(RegisterView, '/register', {
      'GET /auth/register': { body: { form_token: '1700000000.abc' } },
      'POST /auth/register': { status: 202, body: { message: 'Check your inbox.' } },
    })
    const honeypot = w.find('#register-website')
    expect(honeypot.attributes('tabindex')).toBe('-1')
    expect(honeypot.element.closest('[aria-hidden="true"]')).not.toBeNull()
    await w.find('#register-name').setValue('New Person')
    await w.find('#register-email').setValue('new@example.com')
    await w.find('#register-password').setValue('a long passphrase')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.method === 'POST')!.body).toEqual({
      email: 'new@example.com',
      password: 'a long passphrase',
      display_name: 'New Person',
      form_token: '1700000000.abc',
      website: '',
    })
    expect(w.find('[role="status"]').text()).toContain('Check your inbox')
    w.unmount()
  })

  it('has no serious accessibility violations', async () => {
    const { w } = await mountAt(RegisterView, '/register', { 'GET /auth/register': { body: { form_token: 't' } } })
    expect(await noSeriousViolations(w.element)).toEqual([])
    w.unmount()
  })
})

describe('VerifyEmailView', () => {
  it('confirms only on a click (link scanners can’t use the token up)', async () => {
    const { w, calls } = await mountAt(VerifyEmailView, `/verify-email?token=${TOKEN}`, {
      'POST /auth/verify-email': { body: { email: 'new@example.com' } },
    })
    expect(calls).toHaveLength(0)
    await w.find('button').trigger('click')
    await flushPromises()
    expect(calls[0]!.body).toEqual({ token: TOKEN })
    expect(w.find('[role="status"]').text()).toContain('confirmed')
    w.unmount()
  })
})

describe('LoginView links', () => {
  it('always offers a reset link, and registration only when it’s on', async () => {
    let { w } = await mountAt(LoginView, '/login', { 'GET /auth/options': { body: { registration: false } } })
    const links = () => w.findAll('a').map((a) => a.text())
    expect(links()).toEqual(['Forgot your password?'])
    w.unmount()
    ;({ w } = await mountAt(LoginView, '/login', { 'GET /auth/options': { body: { registration: true } } }))
    expect(links()).toEqual(['Forgot your password?', 'Create an account'])
    w.unmount()
  })

  it('shows the server’s message for an unverified account', async () => {
    const { w } = await mountAt(LoginView, '/login', {
      'GET /auth/options': { body: { registration: true } },
      'POST /auth/login': { status: 403, body: { error: { code: 'email_unverified', message: 'Confirm your email address first: use the link we sent you.' } } },
    })
    await w.find('#login-email').setValue('new@example.com')
    await w.find('#login-password').setValue('a long passphrase')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(w.find('[role="alert"]').text()).toContain('Confirm your email address first')
    w.unmount()
  })
})
