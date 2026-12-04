// The test mailbox: `cms serve` uses the capture transport in e2e, so sent
// email is read back through the admin-only `/api/v1/dev/emails`.
import { expect, request, type APIRequestContext } from '@playwright/test'

export interface CapturedEmail {
  id: string
  template: string
  to_addr: string
  status: string
  data: Record<string, unknown>
  subject: string | null
  body_text: string | null
  created_at: string
}

/** An API client logged in as the e2e admin (cookie + CSRF header). */
export async function adminApi(): Promise<APIRequestContext> {
  const ctx = await request.newContext({ baseURL: process.env.CMS_URL })
  const res = await ctx.post('/api/v1/auth/login', { data: { email: process.env.E2E_EMAIL, password: process.env.E2E_PASSWORD } })
  expect(res.ok()).toBe(true)
  const { csrf_token } = await res.json()
  await ctx.dispose()
  return request.newContext({
    baseURL: process.env.CMS_URL,
    storageState: undefined,
    extraHTTPHeaders: { 'X-CSRF-Token': csrf_token, Cookie: cookieFrom(res.headers()['set-cookie'] ?? '') },
  })
}

function cookieFrom(setCookie: string): string {
  return setCookie.split(';')[0] ?? ''
}

/** Waits until the worker has captured a `template` email to `to` newer than `after`. */
export async function waitForEmail(api: APIRequestContext, to: string, template: string, after = ''): Promise<CapturedEmail> {
  let found: CapturedEmail | undefined
  await expect
    .poll(
      async () => {
        const res = await api.get('/api/v1/dev/emails')
        expect(res.ok()).toBe(true)
        const items: CapturedEmail[] = (await res.json()).items
        found = items.find((e) => e.to_addr === to && e.template === template && e.status === 'captured' && e.created_at > after)
        return !!found
      },
      { timeout: 15_000 },
    )
    .toBe(true)
  return found!
}

/**
 * The single-use link in a captured email. Links with live tokens are never in
 * `data` (they're secret values, redacted after delivery); the dev mailbox
 * shows the captured body while capture is the transport, so read it there.
 */
export function urlIn(email: CapturedEmail): URL {
  const match = /https?:\/\/\S*[?&]token=[0-9a-f]{64}\S*/.exec(email.body_text ?? '')
  expect(match, 'a link with a token in the captured body').not.toBeNull()
  return new URL(match![0])
}

/** The token of the link in a captured email. */
export function tokenIn(email: CapturedEmail): string {
  return urlIn(email).searchParams.get('token') ?? ''
}

/** The link in a captured email, as a path the test browser can open. */
export function linkIn(email: CapturedEmail): string {
  const url = urlIn(email)
  return url.pathname + url.search
}
