import { vi } from 'vitest'
import { createMemoryHistory, createRouter, type Router } from 'vue-router'
import { routes } from '../src/router'

export interface Call {
  method: string
  url: string
  headers: Record<string, string>
  body: unknown
}

type Handler = (call: Call) => { status?: number; body?: unknown } | undefined

/** Install a fetch mock. Handlers are matched by "METHOD /path" (query string ignored) or a function. */
export function mockFetch(routesMap: Record<string, Handler | { status?: number; body?: unknown }>) {
  const calls: Call[] = []
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input)
    const method = (init?.method ?? 'GET').toUpperCase()
    const headers = (init?.headers ?? {}) as Record<string, string>
    let body: unknown = init?.body
    if (typeof body === 'string') body = JSON.parse(body)
    const call = { method, url, headers, body }
    calls.push(call)
    const path = url.split('?')[0]!.replace(/^\/api\/v1/, '')
    const entry = routesMap[`${method} ${path}`] ?? routesMap[`${method} *`]
    const res = typeof entry === 'function' ? entry(call) : entry
    if (!res) return new Response(JSON.stringify({ error: { code: 'not_found', message: `No mock for ${method} ${path}` } }), { status: 404 })
    const status = res.status ?? 200
    return new Response(res.body === undefined ? null : JSON.stringify(res.body), { status, headers: { 'Content-Type': 'application/json' } })
  })
  vi.stubGlobal('fetch', fn)
  return { fn, calls }
}

export function testRouter(): Router {
  return createRouter({ history: createMemoryHistory('/admin/'), routes })
}

export async function flush(times = 5) {
  for (let i = 0; i < times; i++) await new Promise((r) => setTimeout(r, 0))
}
