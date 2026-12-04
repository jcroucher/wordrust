import { afterEach, describe, expect, it, vi } from 'vitest'
import { api, ApiError, getCsrfToken, setCsrfToken } from '../src/api'
import { mockFetch } from './helpers'

const user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'admin' }

afterEach(() => {
  vi.unstubAllGlobals()
  setCsrfToken(null)
})

describe('api client', () => {
  it('stores the CSRF token on login and sends it on mutating requests only', async () => {
    const { calls } = mockFetch({
      'POST /auth/login': { body: { user, csrf_token: 'tok123' } },
      'GET /objects/core.page': { body: { items: [], next_cursor: null } },
      'PATCH /objects/core.page/p1': { body: { id: 'p1', version: 3, status: 'published', url: '/about' } },
    })
    await api.login('a@example.com', 'pw')
    expect(getCsrfToken()).toBe('tok123')
    expect(calls[0]!.headers['X-CSRF-Token']).toBeUndefined()

    await api.listObjects('core.page', { status: 'draft', q: 'hi', cursor: null })
    expect(calls[1]!.url).toBe('/api/v1/objects/core.page?status=draft&q=hi')
    expect(calls[1]!.headers['X-CSRF-Token']).toBeUndefined()

    await api.updateObject('core.page', 'p1', 2, { title: 'About' })
    expect(calls[2]!.headers['X-CSRF-Token']).toBe('tok123')
    expect(calls[2]!.body).toEqual({ title: 'About', version: 2 })
  })

  it('me() refreshes the CSRF token', async () => {
    mockFetch({ 'GET /auth/me': { body: { user, csrf_token: 'fresh' } } })
    const s = await api.me()
    expect(s.user.email).toBe('a@example.com')
    expect(getCsrfToken()).toBe('fresh')
  })

  it('maps the error shape to ApiError', async () => {
    mockFetch({
      'POST /objects/core.page': { status: 422, body: { error: { code: 'validation_failed', message: 'Title is required', fields: { title: 'required' } } } },
    })
    const err = await api.createObject('core.page', {}).catch((e) => e)
    expect(err).toBeInstanceOf(ApiError)
    expect(err.status).toBe(422)
    expect(err.code).toBe('validation_failed')
    expect(err.message).toBe('Title is required')
    expect(err.fields).toEqual({ title: 'required' })
    expect(err.isConflict).toBe(false)
  })

  it('flags 409 version conflicts', async () => {
    setCsrfToken('t')
    mockFetch({ 'PATCH /objects/core.page/p1': { status: 409, body: { error: { code: 'version_conflict', message: 'stale' } } } })
    const err = await api.updateObject('core.page', 'p1', 1, {}).catch((e) => e)
    expect(err.isConflict).toBe(true)
  })

  it('falls back to a generic error when the body is not JSON', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response('<html>oops</html>', { status: 502, statusText: 'Bad Gateway' })))
    const err = await api.getObject('core.page', 'x').catch((e) => e)
    expect(err.code).toBe('http_502')
    expect(err.message).toBe('Bad Gateway')
  })

  it('handles 204 and clears the token on logout', async () => {
    setCsrfToken('t')
    const { calls } = mockFetch({ 'POST /auth/logout': { status: 204 } })
    await api.logout()
    expect(calls[0]!.headers['X-CSRF-Token']).toBe('t')
    expect(getCsrfToken()).toBeNull()
  })

  it('sends the WXR import as multipart with the documented fields', async () => {
    setCsrfToken('t')
    const { calls } = mockFetch({ 'POST /imports/wxr': { body: { run_id: 'r1' } } })
    const wxr = new File(['<rss/>'], 'site.xml', { type: 'text/xml' })
    const zip = new File(['PK'], 'uploads.zip', { type: 'application/zip' })
    const res = await api.startWxrImport({ wxr, uploads: zip, fetchMedia: true, overwrite: false })
    expect(res.run_id).toBe('r1')
    const fd = calls[0]!.body as FormData
    expect(fd).toBeInstanceOf(FormData)
    expect((fd.get('wxr') as File).name).toBe('site.xml')
    expect((fd.get('uploads') as File).name).toBe('uploads.zip')
    expect(fd.get('fetch_media')).toBe('true')
    expect(fd.get('overwrite')).toBe('false')
    expect(calls[0]!.headers['Content-Type']).toBeUndefined()
  })

  it('accepts list responses as arrays or wrapped objects', async () => {
    mockFetch({
      'GET /types': { body: { types: [{ id: 'core.page', label: { one: 'Page', many: 'Pages' }, fields: [] }] } },
      'GET /terms/core.tag': { body: [{ id: 't1', slug: 'x', name: 'X', parent: null }] },
      'GET /media': { body: [{ id: 'm1', sha256: 'ab', filename: 'a b.png' }] },
    })
    expect((await api.types())[0]!.id).toBe('core.page')
    expect((await api.terms('core.tag'))[0]!.name).toBe('X')
    expect((await api.listMedia()).items).toHaveLength(1)
  })
})
