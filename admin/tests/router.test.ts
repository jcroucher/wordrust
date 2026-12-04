import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createMemoryHistory } from 'vue-router'
import { makeRouter } from '../src/router'
import { store } from '../src/store'
import { getCsrfToken, setCsrfToken } from '../src/api'
import { mockFetch } from './helpers'

beforeEach(() => {
  store.user = null
  store.checked = false
  setCsrfToken(null)
})
afterEach(() => vi.unstubAllGlobals())

describe('router guard', () => {
  it('sends anonymous users to login with a return path', async () => {
    mockFetch({ 'GET /auth/me': { status: 401, body: { error: { code: 'unauthenticated', message: 'Log in' } } } })
    const router = makeRouter(createMemoryHistory('/admin/'))
    await router.push('/content/core.page')
    expect(router.currentRoute.value.name).toBe('login')
    expect(router.currentRoute.value.query.next).toBe('/content/core.page')
  })

  it('restores the session and loads types from the server', async () => {
    mockFetch({
      'GET /auth/me': { body: { user: { id: 'u', email: 'e@x', display_name: 'E', role: 'editor' }, csrf_token: 'c9' } },
      'GET /types': { body: [{ id: 'core.page', label: { one: 'Page', many: 'Pages' }, fields: [{ name: 'title', type: 'text' }] }] },
    })
    const router = makeRouter(createMemoryHistory('/admin/'))
    await router.push('/media')
    expect(router.currentRoute.value.name).toBe('media')
    expect(getCsrfToken()).toBe('c9')
    expect(store.types.map((t) => t.id)).toEqual(['core.page'])
  })
})
