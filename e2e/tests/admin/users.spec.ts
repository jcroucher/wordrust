// E02-09: the users admin. Invite someone, promote them to admin (refused
// until the password is re-entered), then deactivate them, which signs them
// out and revokes their access.
import AxeBuilder from '@axe-core/playwright'
import { expect, request, test } from '@playwright/test'
import { adminApi, tokenIn, waitForEmail } from '../helpers/mailbox'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!
const colleague = 'colleague@e2e.test'
const colleaguePassword = 'colleague passphrase e2e'

test('invite, promote with step-up, and deactivate a user', async ({ page }) => {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()

  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Users' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Users' })).toBeVisible()
  const invite = page.locator('section', { has: page.getByRole('heading', { name: 'Invite someone' }) })
  await invite.getByLabel('Email').fill(colleague)
  await invite.getByLabel('Name').fill('Colleague')
  await invite.getByRole('button', { name: 'Send invitation' }).click()
  const row = page.getByRole('row', { name: new RegExp(colleague) })
  await expect(row).toBeVisible()

  // They accept, and get a session of their own.
  const api = await adminApi()
  const mail = await waitForEmail(api, colleague, 'core.user-invite')
  const token = tokenIn(mail)
  expect((await api.post('/api/v1/auth/password-reset/confirm', { data: { token, password: colleaguePassword } })).ok()).toBe(true)
  const theirs = await request.newContext({ baseURL: process.env.CMS_URL })
  expect((await theirs.post('/api/v1/auth/login', { data: { email: colleague, password: colleaguePassword } })).ok()).toBe(true)

  // Promoting to admin without the password fails; with it, it works.
  await row.getByLabel(`Role for ${colleague}`, { exact: true }).selectOption('admin')
  await row.getByRole('button', { name: `Save role for ${colleague}` }).click()
  await expect(page.getByRole('alert').first()).toContainText(/password/i)
  await expect(row.getByLabel(`Role for ${colleague}`, { exact: true })).toHaveValue('author')
  await page.getByLabel('Your password').fill(password)
  await row.getByLabel(`Role for ${colleague}`, { exact: true }).selectOption('admin')
  await row.getByRole('button', { name: `Save role for ${colleague}` }).click()
  await expect(row.getByLabel(`Role for ${colleague}`, { exact: true })).toHaveValue('admin')
  await expect(row.getByRole('button', { name: `Save role for ${colleague}` })).toHaveCount(0)

  // Deactivating signs them out.
  await row.getByRole('button', { name: `Deactivate ${colleague}` }).click()
  await expect(row).toContainText('Deactivated')
  expect((await theirs.get('/api/v1/auth/me')).status()).toBe(401)
  const again = await theirs.post('/api/v1/auth/login', { data: { email: colleague, password: colleaguePassword } })
  expect(again.status()).toBe(401)

  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  expect(violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
  await theirs.dispose()
  await api.dispose()
})
