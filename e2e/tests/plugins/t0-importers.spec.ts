// M8 T0 importers (E16c-03 to E16c-07; DoD 8.1): the plugin fixture's export
// and database dump import through the admin. Redirection's rules answer on
// the public site, a Contact Form 7 form shows on its page and takes a
// submission whose mail is captured, and Flamingo's messages are in Forms.
// Other specs share this database: everything imported here is removed after.
import { execFileSync } from 'node:child_process'
import { join } from 'node:path'
import AxeBuilder from '@axe-core/playwright'
import { expect, request, test, type Page } from '@playwright/test'
import { adminApi, waitForEmail } from '../helpers/mailbox'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!
const fixture = process.env.E2E_WP_PLUGINS!
const SOURCE = 'https://fixture.example.test'

function psql(sql: string): string {
  return execFileSync('psql', [process.env.E2E_DATABASE_URL!, '-Atc', sql], { encoding: 'utf8' }).trim()
}

test.afterAll(async () => {
  // The imported items go to the trash (never routed again); the rest goes.
  const api = await adminApi()
  for (const row of psql(`SELECT target_type || ' ' || target_id FROM import_id_map WHERE source = '${SOURCE}' AND target_type NOT IN ('user', 'media', 'term')`).split('\n').filter(Boolean)) {
    const [type, id] = row.split(' ')
    if (type?.includes('.')) await api.delete(`/api/v1/objects/${type}/${id}`)
  }
  await api.dispose()
  psql(`DELETE FROM form_submissions; DELETE FROM forms; DELETE FROM redirect_rules WHERE note LIKE 'From Redirection%';
        DELETE FROM settings WHERE key = 'seo.templates';
        DELETE FROM users WHERE email IN ('admin@example.test', 'wapuu@wordpress.example');
        DELETE FROM import_id_map WHERE source = '${SOURCE}'`)
})

async function serious(page: Page) {
  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  return violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(' ')).join(', ')}`)
}

/** The number shown for `key` in the import summary. */
async function count(page: Page, key: string): Promise<number> {
  const row = page.locator('dl.counts > div').filter({ has: page.getByRole('term').filter({ hasText: new RegExp(`^${key.replace(/_/g, ' ')}$`) }) })
  if ((await row.count()) === 0) return 0
  return Number(await row.getByRole('definition').innerText())
}

test('a WordPress site with popular plugins imports with them', async ({ page }) => {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()

  // 1. Import the export with its database dump.
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: /Import/ }).click()
  await page.getByLabel('WordPress export file (.xml)').setInputFiles(join(fixture, 'site.xml'))
  await page.getByLabel('Users with their passwords (optional)').setInputFiles(join(fixture, 'site.sql'))
  await page.getByRole('button', { name: 'Run import' }).click()
  await expect(page.locator('#main').getByText('Import finished.')).toBeVisible({ timeout: 90_000 })
  expect(await count(page, 'forms')).toBe(2)
  expect(await count(page, 'form_submissions')).toBe(3)
  expect(await count(page, 'redirect_rules')).toBe(3)

  // 2. Redirection's rules answer on the public site: exact, and a prefix.
  const anon = await request.newContext({ baseURL: process.env.CMS_URL })
  let res = await anon.get('/old-about', { maxRedirects: 0 })
  expect(res.status()).toBe(301)
  expect(new URL(res.headers().location!, process.env.CMS_URL).pathname).toBe('/about/')
  res = await anon.get('/blog/some/post', { maxRedirects: 0 })
  expect(res.status()).toBe(301)
  expect(new URL(res.headers().location!, process.env.CMS_URL).pathname).toBe('/news/some/post')
  await anon.dispose()

  // 3. The booking form shows where the shortcode was, and takes a submission
  //    (sent as a person would: a few seconds after the page loaded).
  await page.goto('/book')
  const form = page.locator('form.form')
  await expect(form).toBeVisible()
  expect(await serious(page)).toEqual([])
  await page.getByLabel('Your name').fill('Ann Visitor')
  await page.getByLabel('Your email').fill('ann.visitor@example.org')
  await page.getByLabel('Seats').fill('2')
  await page.getByLabel('I agree to the terms.').check()
  await page.waitForTimeout(3_200)
  await form.getByRole('button', { name: 'Book' }).click()
  await expect(page.locator('.form__note--sent')).toBeVisible()
  expect(new URL(page.url()).hash).toMatch(/^#form-.*-sent$/)
  const api = await adminApi()
  const mail = await waitForEmail(api, 'bookings@example.org', 'core.form-mail')
  expect(mail.subject).toContain('booking: Ann Visitor')
  await api.dispose()

  // 4. Forms in the admin: Flamingo's messages under their form, and the new one.
  await page.goto('/admin/forms')
  await expect(page.getByRole('heading', { level: 1, name: 'Forms' })).toBeVisible()
  const contact = page.getByRole('row', { name: /Contact form 1/ })
  await expect(contact.getByRole('cell').nth(2)).toHaveText('3')
  const booking = page.getByRole('row', { name: /Event booking/ })
  await expect(booking.getByRole('cell').nth(2)).toHaveText('1')
  await booking.getByRole('button', { name: /Submissions/ }).click()
  await expect(page.getByText('Ann Visitor')).toBeVisible()
  expect(await serious(page)).toEqual([])
})
