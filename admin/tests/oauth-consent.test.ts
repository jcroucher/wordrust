import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import axe from 'axe-core'
import OAuthConsentView from '../src/views/OAuthConsentView.vue'
import { setCsrfToken, type OAuthConsent } from '../src/api'
import { store } from '../src/store'
import { mockFetch, testRouter } from './helpers'

const QUERY = 'response_type=code&client_id=claude&scope=content%3Aread+content%3Awrite&resource=a&resource=b'

const consent: OAuthConsent = {
  client_id: 'claude',
  client_name: 'Claude',
  redirect_uri: 'https://client.example/callback',
  scopes: ['content:read', 'content:write'],
  resource: ['http://site.test/mcp'],
}

beforeEach(() => {
  store.user = { id: 'u1', email: 'e@example.com', display_name: 'Ed', role: 'editor' }
  store.checked = true
  setCsrfToken('csrf-1')
  window.history.replaceState(null, '', `/admin/oauth/consent?${QUERY}`)
})
afterEach(() => vi.unstubAllGlobals())

async function mountView(routes: Parameters<typeof mockFetch>[0]) {
  const mock = mockFetch(routes)
  const navigate = vi.fn()
  const router = testRouter()
  await router.push(`/oauth/consent?${QUERY}`)
  const w = mount(OAuthConsentView, { props: { navigate }, global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  return { w, navigate, ...mock }
}

describe('OAuthConsentView', () => {
  it('shows the client and its scopes, and sends the raw query back untouched', async () => {
    const { w, calls } = await mountView({ 'GET /oauth/consent': { body: { consent } } })
    expect(calls[0]!.url).toBe(`/api/v1/oauth/consent?${QUERY}`)
    expect(w.text()).toContain('Claude')
    expect(w.text()).toContain('e@example.com')
    expect(w.text()).toContain('client.example')
    const boxes = w.findAll('input[type=checkbox]')
    expect(boxes.map((b) => (b.element as HTMLInputElement).checked)).toEqual([true, true])
    w.unmount()
  })

  it('approves only the scopes left ticked, then follows the redirect', async () => {
    const { w, calls, navigate } = await mountView({
      'GET /oauth/consent': { body: { consent } },
      'POST /oauth/consent': { body: { redirect: 'https://client.example/callback?code=c&state=s&iss=x' } },
    })
    await w.find('#consent-content\\:write').setValue(false)
    await w.find('form').trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.method === 'POST')!
    expect(post.body).toEqual({ query: QUERY, scopes: ['content:read'] })
    expect(post.headers['X-CSRF-Token']).toBe('csrf-1')
    expect(navigate).toHaveBeenCalledWith('https://client.example/callback?code=c&state=s&iss=x')
    w.unmount()
  })

  it('refuses to allow nothing', async () => {
    const { w } = await mountView({ 'GET /oauth/consent': { body: { consent } } })
    for (const b of w.findAll('input[type=checkbox]')) await b.setValue(false)
    expect(w.find('button[type=submit]').attributes('disabled')).toBeDefined()
    w.unmount()
  })

  it('denies', async () => {
    const { w, calls, navigate } = await mountView({
      'GET /oauth/consent': { body: { consent } },
      'POST /oauth/deny': { body: { redirect: 'https://client.example/callback?error=access_denied' } },
    })
    await w.findAll('button').find((b) => b.text() === 'Deny')!.trigger('click')
    await flushPromises()
    expect(calls.find((c) => c.method === 'POST')!.body).toEqual({ query: QUERY })
    expect(navigate).toHaveBeenCalledWith('https://client.example/callback?error=access_denied')
    w.unmount()
  })

  it('follows an error redirect straight away and shows a refused request without one', async () => {
    const r = await mountView({ 'GET /oauth/consent': { body: { redirect: 'https://client.example/callback?error=invalid_scope' } } })
    expect(r.navigate).toHaveBeenCalledWith('https://client.example/callback?error=invalid_scope')
    expect(r.w.find('form').exists()).toBe(false)
    r.w.unmount()

    const refused = await mountView({
      'GET /oauth/consent': { status: 400, body: { error: { code: 'oauth_request_refused', message: 'Unknown client.' } } },
    })
    expect(refused.navigate).not.toHaveBeenCalled()
    expect(refused.w.find('[role=alert]').text()).toContain('Unknown client.')
    refused.w.unmount()

    const sub = await mountView({ 'GET /oauth/consent': { status: 403, body: { error: { code: 'forbidden', message: 'x' } } } })
    expect(sub.w.find('[role=alert]').text()).toContain('Only staff')
    sub.w.unmount()
  })

  it('has no serious accessibility violations', async () => {
    const { w } = await mountView({ 'GET /oauth/consent': { body: { consent } } })
    const res = await axe.run(w.element.parentElement!, {
      rules: { 'color-contrast': { enabled: false }, region: { enabled: false } },
    })
    const serious = res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)
    expect(serious).toEqual([])
    w.unmount()
  })
})
