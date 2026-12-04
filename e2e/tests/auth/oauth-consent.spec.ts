// E13-10: the OAuth consent screen in the admin, against the real server from
// global-setup.ts (client `e2e-client`, registered with `cms oauth client-add`).
// - Logged out, /oauth/authorize goes through the admin login and comes back
//   to the consent screen; the scopes left ticked are the token's scopes.
// - Denying sends the client `access_denied` (with `iss` and `state`).
// The client's redirect URI is intercepted, so nothing leaves the machine.
import { createHash, randomBytes } from 'node:crypto'
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!
const clientId = process.env.E2E_OAUTH_CLIENT!
const redirectUri = process.env.E2E_OAUTH_REDIRECT!

function pkce() {
  const verifier = randomBytes(32).toString('base64url')
  return { verifier, challenge: createHash('sha256').update(verifier).digest('base64url') }
}

function authorizeUrl(baseURL: string, challenge: string, state: string): string {
  const q = new URLSearchParams({
    response_type: 'code',
    client_id: clientId,
    redirect_uri: redirectUri,
    scope: 'content:read content:write',
    state,
    code_challenge: challenge,
    code_challenge_method: 'S256',
    resource: `${baseURL}/mcp`,
  })
  return `/oauth/authorize?${q}`
}

/** Answers the client's redirect URI locally and returns the URL it was sent to. */
async function catchRedirect(page: Page): Promise<() => Promise<URL>> {
  let hit: (u: URL) => void
  const landed = new Promise<URL>((r) => (hit = r))
  await page.route(`${new URL(redirectUri).origin}/**`, (route) => {
    hit(new URL(route.request().url()))
    return route.fulfill({ status: 200, contentType: 'text/html', body: '<!doctype html><title>Client</title><p>Back at the client.</p>' })
  })
  return () => landed
}

test('oauth/consent: log in, grant a subset, and the token carries only that subset', async ({ page, request, baseURL }) => {
  const { verifier, challenge } = pkce()
  const landed = await catchRedirect(page)

  await page.goto(authorizeUrl(baseURL!, challenge, 'st-1'))
  await expect(page).toHaveURL(/\/admin\/login/)
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()

  await expect(page.getByRole('heading', { level: 1, name: 'Allow access?' })).toBeVisible()
  await expect(page.getByText('E2E Client', { exact: true })).toBeVisible()
  await expect(page.getByText('client.example')).toBeVisible()
  const a11y = await new AxeBuilder({ page }).analyze()
  expect(a11y.violations.map((v) => v.id)).toEqual([])

  await page.getByLabel(/Create and edit drafts/).uncheck()
  await page.getByRole('button', { name: 'Allow' }).click()

  const back = await landed()
  expect(back.origin + back.pathname).toBe(redirectUri)
  expect(back.searchParams.get('state')).toBe('st-1')
  expect(back.searchParams.get('iss')).toBe(baseURL)
  const code = back.searchParams.get('code')
  expect(code).toBeTruthy()

  const res = await request.post('/oauth/token', {
    form: { grant_type: 'authorization_code', code: code!, redirect_uri: redirectUri, client_id: clientId, code_verifier: verifier, resource: `${baseURL}/mcp` },
  })
  expect(res.status(), await res.text()).toBe(200)
  const token = await res.json()
  expect(token.scope).toBe('content:read')
  expect(token.token_type).toMatch(/^bearer$/i)
})

test('oauth/consent: denying returns access_denied to the client', async ({ page, baseURL }) => {
  const { challenge } = pkce()
  const landed = await catchRedirect(page)
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()

  await page.goto(authorizeUrl(baseURL!, challenge, 'st-2'))
  await expect(page.getByRole('heading', { level: 1, name: 'Allow access?' })).toBeVisible()
  await page.getByRole('button', { name: 'Deny' }).click()

  const back = await landed()
  expect(back.searchParams.get('error')).toBe('access_denied')
  expect(back.searchParams.get('state')).toBe('st-2')
  expect(back.searchParams.get('iss')).toBe(baseURL)
  expect(back.searchParams.get('code')).toBeNull()
})
