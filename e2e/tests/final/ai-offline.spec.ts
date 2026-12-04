// The final demonstration's step 14 (docs/definition-of-done.md, "Final"):
// with the AI disconnected, the AI panel shows an offline state and nothing
// else degrades. This server runs `cms` without a builder, so the agent is
// offline as it would be with the builder stopped; the other two ways it goes
// offline (no provider configured, the provider's host blocked) are recorded
// as the builder records them (`cms_core::agent::status`).
import { execFileSync } from 'node:child_process'
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!

function psql(sql: string): string {
  return execFileSync('psql', [process.env.E2E_DATABASE_URL!, '-Atc', sql], { encoding: 'utf8' }).trim()
}

/** Records `value` as the builder's report, timestamped now. */
function builderReports(value: Record<string, unknown>) {
  const json = JSON.stringify({ ...value, at: new Date().toISOString() }).replace(/'/g, "''")
  psql(`INSERT INTO settings (key, value) VALUES ('agent.status', '${json}'::jsonb)
        ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()`)
}

test.afterAll(() => {
  psql(`DELETE FROM settings WHERE key = 'agent.status'`)
})

async function login(page: Page) {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()
}

async function serious(page: Page) {
  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  return violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)
}

test('the AI panel says the agent is offline, for each reason', async ({ page }) => {
  psql(`DELETE FROM settings WHERE key = 'agent.status'`)
  await login(page)
  const nav = page.getByRole('navigation', { name: 'Admin' })
  const offline = page.getByRole('status').filter({ hasText: 'The AI agent is offline.' })

  // No builder at all.
  await nav.getByRole('link', { name: 'AI changes' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'AI changes' })).toBeVisible()
  await expect(offline).toContainText('The builder isn’t running.')
  await expect(offline).toContainText('Everything else works as usual')
  await expect(page.getByLabel('Ask for a change')).toBeDisabled()
  await expect(page.getByRole('button', { name: 'Send' })).toBeDisabled()
  expect(await serious(page)).toEqual([])

  // A builder with the provider config removed.
  builderReports({ provider: null, model: null })
  await page.getByRole('button', { name: 'Refresh' }).click()
  await expect(offline).toContainText('No AI provider is configured.')

  // A provider whose host is blocked: the last model call failed.
  builderReports({ provider: 'anthropic', model: 'claude-opus-5-5', error: 'transport: connection refused', error_at: new Date().toISOString() })
  await page.getByRole('button', { name: 'Refresh' }).click()
  await expect(offline).toContainText('The AI provider can’t be reached.')
  await expect(offline).toContainText('transport: connection refused')
  await expect(page.getByRole('button', { name: 'Send' })).toBeDisabled()

  // Back online once a call succeeds.
  builderReports({ provider: 'anthropic', model: 'claude-opus-5-5', ok_at: new Date().toISOString() })
  await page.getByRole('button', { name: 'Refresh' }).click()
  await expect(offline).toBeHidden()
  await expect(page.getByLabel('Ask for a change')).toBeEnabled()
})

test('with the AI offline, the rest of the admin and the site work', async ({ page, request }) => {
  builderReports({ provider: null, model: null })
  await login(page)
  // From here: the login page's own session check is a 401 by design.
  const errors: string[] = []
  page.on('pageerror', (e) => errors.push(e.message))
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text())
  })
  const nav = page.getByRole('navigation', { name: 'Admin' })
  for (const [link, heading] of [
    ['Posts', 'Posts'],
    ['Pages', 'Pages'],
    ['Media', 'Media'],
    ['Forms', 'Forms'],
    ['Orders', 'Orders'],
    ['Design', null],
    ['Releases', 'Releases'],
    ['Import', null],
  ] as const) {
    await nav.getByRole('link', { name: link, exact: true }).click()
    if (heading) await expect(page.getByRole('heading', { level: 1, name: heading })).toBeVisible()
    await expect(page.locator('#main .alert--error')).toHaveCount(0)
  }
  expect(errors).toEqual([])
  for (const path of ['/', '/sitemap.xml', '/feed']) {
    expect((await request.get(path)).status(), path).toBe(200)
  }
})
