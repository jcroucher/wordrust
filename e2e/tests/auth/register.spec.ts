// E02-08: optional registration with email verification. Off by default (404);
// an admin turns it on; a visitor registers, can't log in until they confirm
// the emailed link, then signs in as a subscriber.
import { expect, request, test } from '@playwright/test'
import { adminApi, linkIn, waitForEmail } from '../helpers/mailbox'

const member = 'member@e2e.test'
const password = 'member passphrase for e2e'

test('register, verify the email address, then log in', async ({ page }) => {
  const api = await adminApi()
  const anon = await request.newContext({ baseURL: process.env.CMS_URL })
  expect((await anon.get('/api/v1/auth/register')).status()).toBe(404)
  expect((await api.put('/api/v1/users/registration', { data: { enabled: true } })).ok()).toBe(true)

  await page.goto('/admin/login')
  await page.getByRole('link', { name: 'Create an account' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Create an account' })).toBeVisible()
  await page.getByLabel('Name').fill('E2E Member')
  await page.getByLabel('Email').fill(member)
  await page.getByLabel('Password').fill(password)
  // The time trap refuses forms posted within three seconds of loading.
  await page.waitForTimeout(3_500)
  await page.getByRole('button', { name: 'Create account' }).click()
  await expect(page.getByRole('status').filter({ hasText: 'Check your inbox' })).toBeVisible()

  // Not before verification.
  const early = await anon.post('/api/v1/auth/login', { data: { email: member, password } })
  expect(early.status()).toBe(403)
  expect((await early.json()).error.code).toBe('email_unverified')

  const mail = await waitForEmail(api, member, 'core.verify-email')
  await page.goto(linkIn(mail))
  await page.getByRole('button', { name: 'Confirm my email address' }).click()
  await expect(page.getByRole('status').filter({ hasText: 'confirmed' })).toBeVisible()

  const login = await anon.post('/api/v1/auth/login', { data: { email: member, password } })
  expect(login.ok()).toBe(true)
  expect((await login.json()).user.role).toBe('subscriber')
  // A subscriber gets nothing from the admin API.
  expect((await anon.get('/api/v1/objects/core.article')).status()).toBe(403)

  expect((await api.put('/api/v1/users/registration', { data: { enabled: false } })).ok()).toBe(true)
  await anon.dispose()
  await api.dispose()
})
