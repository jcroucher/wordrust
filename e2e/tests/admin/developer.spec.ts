// E07-10: Developer → Health, Logs, Jobs. A dead-lettered job is retried
// from the UI; its error and the logs are redacted; logs name the module.
import AxeBuilder from '@axe-core/playwright'
import { expect, test } from '@playwright/test'
import { execFileSync } from 'node:child_process'
import { randomUUID } from 'node:crypto'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!

test('retry a dead job; health, logs and jobs are redacted and attributed', async ({ page }) => {
  // A module job that gave up, its error carrying a secret.
  const id = randomUUID()
  execFileSync('psql', [
    process.env.E2E_DATABASE_URL!,
    '-v', 'ON_ERROR_STOP=1', '-q', '-c',
    `INSERT INTO jobs (id, name, module, status, attempts, max_attempts, last_error, finished_at)
     VALUES ('${id}', 'events.send-reminder', 'events', 'dead', 5, 5,
             'smtp refused: password=hunter2-e2e', now())`,
  ])

  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()

  const nav = page.getByRole('navigation', { name: 'Admin' })
  await nav.getByRole('link', { name: 'Health' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Health' })).toBeVisible()
  await expect(page.getByRole('status').filter({ hasText: 'gave up' })).toBeVisible()
  await page.getByRole('link', { name: /dead$/ }).click()

  await expect(page.getByRole('heading', { level: 1, name: 'Jobs' })).toBeVisible()
  const row = page.getByRole('row', { name: /events\.send-reminder/ })
  await expect(row).toContainText('password=[redacted]')
  await expect(page.locator('body')).not.toContainText('hunter2-e2e')
  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  expect(violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
  await row.getByRole('button', { name: 'Retry events.send-reminder' }).click()
  await expect(page.getByRole('button', { name: 'Retry events.send-reminder' })).toHaveCount(0)

  // The retry is logged against the module.
  await nav.getByRole('link', { name: 'Logs' }).click()
  await page.getByLabel('Module').selectOption('events')
  await page.getByRole('button', { name: 'Filter' }).click()
  await expect(page.getByRole('row', { name: /queued again/ }).first()).toContainText('events')
  await expect(page.locator('body')).not.toContainText('hunter2-e2e')
})
