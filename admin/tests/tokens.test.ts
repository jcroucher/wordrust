import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import axe from 'axe-core'
import TokensView from '../src/views/TokensView.vue'
import { setCsrfToken, type AccessToken } from '../src/api'
import { store } from '../src/store'
import { mockFetch, testRouter } from './helpers'

beforeEach(() => {
  store.user = { id: 'u1', email: 'e@example.com', display_name: 'Ed', role: 'editor' }
  store.checked = true
  setCsrfToken('csrf-1')
})
afterEach(() => vi.unstubAllGlobals())

function token(over: Partial<AccessToken>): AccessToken {
  return {
    id: 't1',
    user_id: 'u1',
    name: 'Claude Code',
    hint: 'beef',
    role: 'editor',
    scopes: ['content:read', 'content:write'],
    created_at: '2026-10-13T10:00:00Z',
    expires_at: '2999-01-01T00:00:00Z',
    last_used_at: null,
    revoked_at: null,
    ...over,
  }
}

async function mountView(routes: Parameters<typeof mockFetch>[0]) {
  const mock = mockFetch({ 'GET /oauth/grants': { body: { items: [] } }, ...routes })
  const router = testRouter()
  await router.push('/tokens')
  const w = mount(TokensView, { global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  return { w, ...mock }
}

describe('TokensView', () => {
  it('lists tokens with their status and never asks admins-only endpoints as an editor', async () => {
    const { w, calls } = await mountView({
      'GET /tokens': { body: { items: [token({}), token({ id: 't2', name: 'Old', revoked_at: '2026-10-13T11:00:00Z' })] } },
    })
    const rows = w.findAll('tbody tr')
    expect(rows).toHaveLength(2)
    expect(rows[0]!.text()).toContain('Active')
    expect(rows[0]!.text()).toContain('…beef')
    expect(rows[1]!.text()).toContain('Revoked')
    expect(rows[1]!.find('button').exists()).toBe(false)
    expect(calls.some((c) => c.url.includes('/mcp/calls'))).toBe(false)
    // An editor can't pick a role above their own.
    const roles = w.findAll('#token-role option').map((o) => o.text())
    expect(roles).toEqual(['author', 'editor'])
    w.unmount()
  })

  it('steps up, creates a token, shows it once and reloads', async () => {
    let list: AccessToken[] = []
    const { w, calls } = await mountView({
      'GET /tokens': () => ({ body: { items: list } }),
      'POST /auth/step-up': (c) =>
        (c.body as { password: string }).password === 'pw'
          ? { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } }
          : { status: 401, body: { error: { code: 'invalid_credentials', message: 'nope' } } },
      'POST /tokens': (c) => {
        list = [token({ name: (c.body as { name: string }).name })]
        return { status: 201, body: { ...list[0], token: 'wrpat_' + 'a'.repeat(60) + 'beef' } }
      },
    })
    await w.find('#token-name').setValue('Claude Code')
    await w.find('#token-password').setValue('bad')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(w.find('.field__error').text()).toContain('isn’t right')
    expect(calls.some((c) => c.method === 'POST' && c.url.endsWith('/tokens'))).toBe(false)

    await w.find('#token-password').setValue('pw')
    await w.find('#scope-content\\:publish').setValue(true)
    await w.find('form').trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.method === 'POST' && c.url.endsWith('/tokens'))!
    expect(post.body).toEqual({
      name: 'Claude Code',
      role: 'editor',
      scopes: ['content:read', 'content:write', 'content:publish'],
      expires_in_days: 90,
    })
    expect(post.headers['X-CSRF-Token']).toBe('csrf-1')
    expect((w.find('#created-token').element as HTMLInputElement).value).toMatch(/^wrpat_/)
    expect(w.find('pre').text()).toContain('Authorization: Bearer wrpat_')
    expect(document.activeElement?.id).toBe('created-heading')
    expect(w.findAll('tbody tr')).toHaveLength(1)
    // Stepped up: no password field for the next five minutes.
    expect(w.find('#token-password').exists()).toBe(false)

    await w.findAll('button').find((b) => b.text() === 'Done')!.trigger('click')
    expect(w.find('#created-token').exists()).toBe(false)
    w.unmount()
  })

  it('revokes a token', async () => {
    let revoked = false
    const { w, calls } = await mountView({
      'GET /tokens': () => ({ body: { items: [token(revoked ? { revoked_at: '2026-10-14T00:00:00Z' } : {})] } }),
      'DELETE /tokens/t1': () => {
        revoked = true
        return { status: 204 }
      },
    })
    await w.find('button[aria-label="Revoke Claude Code"]').trigger('click')
    await flushPromises()
    expect(calls.some((c) => c.method === 'DELETE')).toBe(true)
    expect(w.find('tbody tr').text()).toContain('Revoked')
    w.unmount()
  })

  it('lists connected apps and disconnects one', async () => {
    let apps = [
      { client_id: 'https://claude.ai/oauth/mcp-oauth-client-metadata', client_name: 'Claude', scopes: ['content:read'], since: '2026-10-20T10:00:00Z' },
    ]
    const { w, calls } = await mountView({
      'GET /tokens': { body: { items: [] } },
      'GET /oauth/grants': () => ({ body: { items: apps } }),
      'POST /oauth/grants/revoke': () => {
        apps = []
        return { body: { revoked: 2 } }
      },
    })
    expect(w.text()).toContain('Claude')
    expect(w.text()).toContain('content:read')
    await w.find('button[aria-label="Disconnect Claude"]').trigger('click')
    await flushPromises()
    const post = calls.find((c) => c.method === 'POST')!
    expect(post.body).toEqual({ client_id: 'https://claude.ai/oauth/mcp-oauth-client-metadata' })
    expect(w.text()).toContain('No connected apps.')
    w.unmount()
  })

  it('offers admin-only scopes only to a token that acts as admin', async () => {
    store.user = { id: 'u0', email: 'a@example.com', display_name: 'Ada', role: 'admin' }
    const { w } = await mountView({ 'GET /tokens': { body: { items: [] } }, 'GET /mcp/calls': { body: { items: [] } } })
    const ids = () => w.findAll('input[type=checkbox]').map((i) => (i.element as HTMLInputElement).value)
    expect(ids()).toContain('modules:admin')
    await w.find('#scope-modules\\:admin').setValue(true)
    await w.find('#token-role').setValue('editor')
    expect(ids()).not.toContain('modules:admin')
    expect(ids()).not.toContain('diagnostics:read')
    // A scope ticked before the role changed doesn't ride along.
    await w.find('#token-role').setValue('admin')
    expect((w.find('#scope-modules\\:admin').element as HTMLInputElement).checked).toBe(false)
    w.unmount()
  })

  it('shows MCP activity to admins', async () => {
    store.user = { id: 'u0', email: 'a@example.com', display_name: 'Ada', role: 'admin' }
    const { w } = await mountView({
      'GET /tokens': { body: { items: [] } },
      'GET /mcp/calls': {
        body: {
          items: [
            { id: 1, at: '2026-10-14T00:00:00Z', user_id: 'u1', user_email: 'e@example.com', tool: 'core_article_publish', details: { outcome: 'ok', duration_ms: 12 } },
          ],
        },
      },
    })
    expect(w.text()).toContain('Recent MCP activity')
    expect(w.text()).toContain('core_article_publish')
    expect(w.findAll('#token-role option').map((o) => o.text())).toEqual(['author', 'editor', 'admin'])
    w.unmount()
  })

  it('has no serious accessibility violations, with a new token shown', async () => {
    document.documentElement.lang = 'en'
    HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
    const { w } = await mountView({
      'GET /tokens': { body: { items: [token({})] } },
      'POST /auth/step-up': { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } },
      'POST /tokens': { status: 201, body: { ...token({}), token: 'wrpat_x' } },
    })
    await w.find('#token-name').setValue('x')
    await w.find('#token-password').setValue('pw')
    await w.find('form').trigger('submit')
    await flushPromises()
    const res = await axe.run(w.element.parentElement!, {
      rules: { 'color-contrast': { enabled: false }, region: { enabled: false } },
    })
    const serious = res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)
    expect(serious).toEqual([])
    w.unmount()
  })
})
