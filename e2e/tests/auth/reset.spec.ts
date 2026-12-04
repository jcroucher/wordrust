// DoD 1.6 (E02-07): the password reset email works. An admin invites a user,
// the user accepts, then forgets the password and resets it from the emailed
// link (capture SMTP). The link works once, and the old session is revoked.
import { expect, request, test } from '@playwright/test'
import { adminApi, linkIn, tokenIn, waitForEmail } from '../helpers/mailbox'

const user = 'reset-me@e2e.test'
const first = 'first passphrase for e2e'
const second = 'second passphrase for e2e'

test('reset a forgotten password from the emailed link', async ({ page }) => {
  const api = await adminApi()

  // Set up the account through the invitation flow.
  const invited = await api.post('/api/v1/users', { data: { email: user, display_name: 'Reset Me', role: 'author' } })
  expect(invited.status(), await invited.text()).toBe(201)
  const invite = await waitForEmail(api, user, 'core.user-invite')
  const accept = await api.post('/api/v1/auth/password-reset/confirm', {
    data: { token: tokenIn(invite), password: first },
  })
  expect(accept.ok()).toBe(true)

  // A session from before the reset, to check it gets revoked.
  const old = await request.newContext({ baseURL: process.env.CMS_URL })
  expect((await old.post('/api/v1/auth/login', { data: { email: user, password: first } })).ok()).toBe(true)
  expect((await old.get('/api/v1/auth/me')).ok()).toBe(true)

  // Forgot password, from the log-in page.
  const asked = new Date().toISOString()
  await page.goto('/admin/login')
  await page.getByRole('link', { name: 'Forgot your password?' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Reset your password' })).toBeVisible()
  await page.getByLabel('Email').fill(user)
  await page.getByRole('button', { name: 'Send the link' }).click()
  await expect(page.getByRole('status').filter({ hasText: 'If that address has an account' })).toBeVisible()

  const mail = await waitForEmail(api, user, 'core.password-reset', asked)
  expect(mail.subject).toContain('Reset your password')
  // The link is in the body only, never in the logged data.
  expect(mail.data.url).toBeUndefined()
  const link = linkIn(mail)

  await page.goto(link)
  await expect(page.getByRole('heading', { level: 1, name: 'Choose a new password' })).toBeVisible()
  await page.getByLabel('New password').fill(second)
  await page.getByLabel('Repeat the password').fill(second)
  await page.getByRole('button', { name: 'Set password' }).click()
  await expect(page.getByRole('status').filter({ hasText: 'Your password is set' })).toBeVisible()

  // The old session is gone, the old password fails, the new one works.
  expect((await old.get('/api/v1/auth/me')).status()).toBe(401)
  await old.dispose()
  await page.getByRole('link', { name: 'Log in' }).click()
  await page.getByLabel('Email').fill(user)
  await page.getByLabel('Password').fill(first)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('alert')).toContainText('Wrong email or password')
  await page.getByLabel('Password').fill(second)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()

  // The link works once.
  await page.goto(link)
  await page.getByLabel('New password').fill('a third passphrase here')
  await page.getByLabel('Repeat the password').fill('a third passphrase here')
  await page.getByRole('button', { name: 'Set password' }).click()
  await expect(page.getByRole('alert')).toContainText('invalid or has expired')
  await api.dispose()
})
